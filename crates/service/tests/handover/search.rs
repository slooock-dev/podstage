//! The search for other podstages.

use podstage_proto::api::DeviceRight;
use podstage_testkit::covers;
use serde_json::json;

use super::{HANDOVER, HOSTS, Host};
use crate::common::{Request, post, sample, send};

/// What `avahi-browse` finds when it runs at `at`: `hosts`, by loopback.
pub fn announce(at: &Host, hosts: &[&Host]) {
    let lines: Vec<String> = hosts
        .iter()
        .map(|h| line("announced", h.addr().port()))
        .collect();
    browse(at, &lines.concat());
}

fn line(name: &str, port: u16) -> String {
    format!("=;eth0;IPv4;{name};_podstage._tcp;local;{name}.local;127.0.0.1;{port};\n")
}

fn browse(at: &Host, out: &str) {
    at.world
        .run()
        .on("avahi-browse", ["-rtp", "_podstage._tcp"])
        .ok(out);
}

#[test]
fn test_the_search_names_the_other_podstages_once() {
    covers!("F-HND-01");
    crate::calls!("devices.handover_hosts");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    // Itself, the other one, and something that answers no hello.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    drop(silent);
    browse(
        &new,
        &[
            line("desk", new.addr().port()),
            line("a name the network gave", old.addr().port()),
            line("gone", port),
        ]
        .concat(),
    );
    let found = sample(&new.local(&Request::get(HOSTS)), "HandoverHosts");
    assert_eq!(
        found,
        json!({"hosts": [{"name": "den", "address": old.address()}]})
    );
    // Nothing was asked of the old host but its name.
    let left = old.local(&Request::get(super::REQUESTS)).json();
    assert_eq!(left["requests"], json!([]));

    // A device that manages asks nobody but those; the person at the host
    // may type an address.
    let phone = new.device("phone", DeviceRight::Manage);
    let ask = |address: String| post(HANDOVER, json!({ "address": address })).bearer(&phone);
    for other in [format!("127.0.0.1:{port}"), "192.0.2.9".to_owned()] {
        send(&new.svc, &ask(other)).refused(400, "invalid");
    }
    sample(&send(&new.svc, &ask(old.address())), "Handover");
}

/// Announcements nobody answers take no place from a podstage that does.
#[test]
fn test_dead_announcements_do_not_hide_a_podstage() {
    covers!("F-HND-01");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let mut lines: String = (0..20)
        .map(|n| {
            let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            line(&format!("gone {n}"), gone.local_addr().unwrap().port())
        })
        .collect();
    lines += &line("den", old.addr().port());
    browse(&new, &lines);
    let found = sample(&new.local(&Request::get(HOSTS)), "HandoverHosts");
    assert_eq!(
        found,
        json!({"hosts": [{"name": "den", "address": old.address()}]})
    );
}

/// The own host behind another address, as with two network cards: its
/// certificate tells it.
#[test]
fn test_the_own_host_is_known_by_its_certificate() {
    covers!("F-HND-01");
    let new = Host::new("desk");
    let port = new.addr().port();
    browse(
        &new,
        &format!("=;eth0;IPv4;desk;_podstage._tcp;local;desk.local;127.0.0.1;{port};\n"),
    );
    let found = sample(&new.local(&Request::get(HOSTS)), "HandoverHosts");
    assert_eq!(found, json!({"hosts": []}));
    let ask = post(HANDOVER, json!({"address": format!("localhost:{port}")}));
    new.local(&ask).refused(400, "invalid");
}
