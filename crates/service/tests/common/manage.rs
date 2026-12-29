//! Shared by the setup and settings route tests: a service whose programs
//! all answer and whose program file exists, and the two callers.

use std::fs;

use podstage_proto::contract::{Contract, check_sample};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::World;
use serde_json::Value;

use super::{Answer, LAN_ON, Request, local, opts, send, token};

/// A config with LAN access on and one sandbox.
pub const CONFIG: &str = "schema = 1\n\n[web]\nlan = true\n\n\
                          [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

pub const ELEVATING: [&str; 6] = ["pkexec", "sudo", "su", "doas", "run0", "machinectl"];

/// A running container `name` in the fake podman; `sid` makes it a
/// session container of this instance.
pub fn running(world: &World, name: &str, sid: Option<&str>) {
    let podman = world.run().podman();
    podman.image("aaaaaaaaaaaa0001").add();
    let container = podman
        .container(name)
        .id("bbbbbbbbbbbb0001")
        .image("aaaaaaaaaaaa0001")
        .state("running");
    match sid {
        Some(sid) => container.session(sid).add(),
        None => container.add(),
    }
}

/// Declares every program a setup route may ask; declare a case's own
/// answer before this (the first rule that matches answers).
pub fn programs(w: &World) {
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run().on("firewall-cmd", [""; 0]).ok("no\n");
    w.run().on("systemctl", [""; 0]).ok("");
    w.run().on("loginctl", [""; 0]).ok("Linger=no\n");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    w.run().on("systemd-run", [""; 0]).ok("");
    w.run().on("ip", [""; 0]).ok("");
    w.run().on("id", ["-un"]).ok("stream\n");
    w.run()
        .on("curl", [""; 0])
        .ok(r#"{"tag_name":"v99.0.0","html_url":"https://github.com/slooock-dev/podstage/releases/tag/v99.0.0"}"#);
    w.run()
        .on("podman", ["--version"])
        .ok("podman version 5.0.0\n");
    w.run().podman();
    w.run()
        .on("podman", ["build"])
        .ok("STEP 1/2: FROM scratch\n");
    for program in ["pasta", "nvidia-ctk", "nvidia-smi", "modinfo"] {
        w.run().on(program, [""; 0]).not_found();
    }
}

/// A service on `world` with `config`, a program file at `bin/podstage`
/// (or `appimage` as the AppImage it runs from) and `serve` options.
pub fn serve_with(
    world: &World,
    config: &str,
    appimage: Option<&str>,
    serve: ServeOpts,
) -> Running {
    world.config(config);
    let mut ctx = world.ctx();
    let exe = world.root().join("bin/podstage");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, "podstage").unwrap();
    ctx.paths.exe = Some(exe);
    if let Some(rel) = appimage {
        let file = world.root().join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "appimage").unwrap();
        ctx.paths.appimage = Some(file);
    }
    podstage_service::start(ctx, serve).expect("start the service")
}

pub fn serve(world: &World) -> Running {
    serve_with(world, CONFIG, None, opts())
}

/// LAN on in the config and TCP on a free loopback port, as [`serve`].
pub fn serve_lan_on(world: &World) -> Running {
    serve_with(world, LAN_ON, None, opts())
}

/// A signed-in device's requests over TCP.
pub struct Device<'a> {
    pub svc: &'a Running,
    pub token: String,
}

impl<'a> Device<'a> {
    pub fn new(world: &World, svc: &'a Running) -> Device<'a> {
        Device {
            svc,
            token: token(world),
        }
    }

    pub fn get(&self, target: &str) -> Answer {
        send(self.svc, &Request::get(target).bearer(&self.token))
    }

    pub fn post(&self, target: &str, body: &str) -> Answer {
        send(self.svc, &Request::post(target, body).bearer(&self.token))
    }

    pub fn patch(&self, target: &str, body: &str) -> Answer {
        send(self.svc, &patch(target, body).bearer(&self.token))
    }
}

/// A PATCH with a JSON body.
pub fn patch(target: &str, body: &str) -> Request {
    Request::new("PATCH", target)
        .header("Content-Type", "application/json")
        .body(body.as_bytes())
}

pub fn patch_local(svc: &Running, body: &str) -> Answer {
    local(svc, &patch("/api/v1/settings", body))
}

/// The JSON of a 200, checked against the contract's `object`.
pub fn sample(answer: &Answer, object: &str) -> Value {
    assert_eq!(answer.status, 200, "{}", answer.json());
    let contract = Contract::load(include_str!("../../../../contracts/client-v2.json")).unwrap();
    let value = answer.json();
    check_sample(&contract, object, &value).unwrap_or_else(|e| panic!("{object}: {e:?} {value}"));
    value
}

/// The id of the job a 202 started.
pub fn job_of(answer: &Answer) -> String {
    assert_eq!(answer.status, 202, "{}", answer.json());
    answer.json()["job"].as_str().unwrap().to_owned()
}
