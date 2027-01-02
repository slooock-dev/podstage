//! One podstage takes over the devices of another, between two real services
//! that talk over TLS on loopback. `old` has the devices, `new` wants them.

#[path = "handover/ends.rs"]
mod ends;
#[path = "handover/flow.rs"]
mod flow;
#[path = "handover/guards.rs"]
mod guards;
#[path = "handover/search.rs"]
mod search;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use podstage_proto::api::DeviceRight;
use podstage_service::routes::Handler;
use podstage_service::{Running, ServeOpts};
use podstage_testkit::World;
use serde_json::{Value, json};

use crate::common::tls::tls;
use crate::common::{Answer, Request, local, opts, post, sample, send, signed_in, start_with};

const HANDOVER: &str = "/api/v1/auth/handover";
const HOSTS: &str = "/api/v1/auth/handover/hosts";
const TAKE: &str = "/api/v1/auth/handover/take";
const INVITES: &str = "/api/v1/auth/handover/invites";
const CODES: &str = "/api/v1/auth/handover/codes";
const DONE: &str = "/api/v1/auth/handover/done";
const STATE: &str = "/api/v1/state";
const DEVICES: &str = "/api/v1/auth/devices";
const REQUESTS: &str = "/api/v1/auth/requests";

/// One podstage: its world and its running service.
struct Host {
    world: World,
    svc: Running,
}

impl Host {
    /// A host of the name `name` with the sandboxes `stream-a` and
    /// `stream-b`.
    fn new(name: &str) -> Host {
        Host::with(name, Vec::new())
    }

    fn with(name: &str, stand_ins: Vec<(&'static str, Handler)>) -> Host {
        let world = World::new();
        world.config(&format!(
            "schema = 1\n\n[host]\nname = {name:?}\n\n[web]\nlan = true\n\n\
             [[sandbox]]\nname = \"stream-a\"\nsteam = false\nport_base = 52000\n\n\
             [[sandbox]]\nname = \"stream-b\"\nsteam = false\nport_base = 53000\n"
        ));
        let svc = serve(&world, stand_ins);
        Host { world, svc }
    }

    fn addr(&self) -> SocketAddr {
        self.svc.tcp_addr().unwrap()
    }

    fn address(&self) -> String {
        self.addr().to_string()
    }

    /// The service stopped and started again, on another port.
    fn restarted(self) -> Host {
        self.svc.stop().unwrap();
        let svc = serve(&self.world, Vec::new());
        Host {
            world: self.world,
            svc,
        }
    }

    fn device(&self, name: &str, right: DeviceRight) -> String {
        signed_in(&self.world, name, right)
    }

    fn local(&self, req: &Request) -> Answer {
        local(&self.svc, req)
    }

    /// A file of the auth store.
    fn has(&self, file: &str) -> bool {
        self.world
            .paths()
            .state_dir()
            .join("web")
            .join(file)
            .exists()
    }

    /// What `token` reads as its offers over TLS.
    fn offers(&self, token: &str) -> Value {
        let answer = tls(self.addr(), &Request::get(STATE).bearer(token));
        sample(&answer, "State")["offers"].clone()
    }

    /// The devices of this host as `(name, right, sandboxes)`.
    fn devices(&self) -> Vec<(String, String, Value)> {
        let list = sample(&self.local(&Request::get(DEVICES)), "DeviceList");
        list["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let text = |key: &str| d[key].as_str().unwrap().to_owned();
                (text("name"), text("right"), d["sandboxes"].clone())
            })
            .collect()
    }

    /// The one access request that waits here.
    fn asked(&self) -> Value {
        let list = sample(&self.local(&Request::get(REQUESTS)), "AccessRequestList");
        let requests = list["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 1, "{list}");
        requests[0].clone()
    }

    /// The local caller answers the podstage that asks.
    fn answers(&self, allow: bool) {
        let id = self.asked()["id"].as_str().unwrap().to_owned();
        let (path, body) = if allow {
            ("allow", json!({"handover": true}))
        } else {
            ("deny", json!({}))
        };
        let answer = self.local(&post(&format!("{REQUESTS}/{id}/{path}"), body));
        assert_eq!(answer.status, 200, "{answer:?}");
    }

    fn asks(&self, other: &Host) -> Value {
        let ask = post(HANDOVER, json!({"address": other.address()}));
        sample(&self.local(&ask), "Handover")
    }

    fn handover(&self) -> Value {
        sample(&self.local(&Request::get(HANDOVER)), "Handover")
    }

    /// How many devices taken over have yet to sign in here.
    fn open(&self) -> Option<u64> {
        let list = sample(&self.local(&Request::get(DEVICES)), "DeviceList");
        list.get("handover_open").map(|n| n.as_u64().unwrap())
    }

    fn advance(&self, secs: u64) {
        self.world.advance(Duration::from_secs(secs));
    }
}

fn serve(world: &World, stand_ins: Vec<(&'static str, Handler)>) -> Running {
    let ip = ["-4", "-o", "addr", "show", "scope", "global"];
    world.run().on("ip", ip).ok("");
    start_with(
        world,
        ServeOpts {
            stand_ins,
            // On loopback, where the hosts of a test are.
            search: Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9)),
            ..opts()
        },
    )
}

fn delete(path: &str) -> Request {
    Request::new("DELETE", path)
        .header("Content-Type", "application/json")
        .body(b"{}")
}

/// Every device of `listed`. One listed as managing manages here too, the
/// others open `sandboxes` (absent for None).
fn all(listed: &Value, sandboxes: Option<Value>) -> Value {
    let picks: Vec<Value> = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| match (&sandboxes, d["right"].as_str()) {
            (_, Some("manage")) => json!({"id": d["id"], "right": "manage"}),
            (Some(list), _) => json!({"id": d["id"], "sandboxes": list}),
            _ => json!({"id": d["id"]}),
        })
        .collect();
    json!({ "devices": picks })
}

/// A handover from `old` to `new` up to the list.
fn listed(old: &Host, new: &Host) -> Value {
    assert_eq!(new.asks(old)["state"], "waiting");
    old.answers(true);
    let got = new.handover();
    assert_eq!(got["state"], "listed", "{got}");
    got
}

/// A handover of every device to the end of the new host's part.
fn taken(old: &Host, new: &Host) {
    let got = listed(old, new);
    let answer = new.local(&post(TAKE, all(&got, Some(json!(["stream-a"])))));
    sample(&answer, "Empty");
}

/// Signs in at the podstage of `offer` as the client does.
fn sign_in(new: &Host, offer: &Value) -> Answer {
    let ask = json!({"code": offer["code"], "device": "whatever"});
    tls(new.addr(), &post("/api/v1/auth/pair", ask))
}

/// The status of a GET of the state over http.
fn plain_state(host: &Host, req: Request) -> Value {
    sample(&send(&host.svc, &req), "State")
}
