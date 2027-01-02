//! How a handover ends before its devices signed in.

use std::time::Duration;

use podstage_proto::api::DeviceRight;
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::{DEVICES, HANDOVER, Host, REQUESTS, TAKE, all, delete, listed, sign_in, taken};
use crate::common::{post, sample};

#[test]
fn test_denied_expired_and_given_up() {
    covers!("F-HND-02", "F-HND-03");
    crate::calls!("devices.handover_cancel", "devices.deny");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    new.asks(&old);
    old.answers(false);
    let got = new.handover();
    assert_eq!(
        (&got["state"], &got["host"]),
        (&json!("denied"), &json!("den"))
    );
    assert_eq!(new.handover()["state"], "denied", "said again to a reload");
    // The next one takes its place; the old host waits five minutes after a
    // deny and says so.
    let ask = || post(HANDOVER, json!({"address": old.address()}));
    new.local(&ask()).refused(429, "too_many");
    old.advance(300);
    new.asks(&old);
    // Nobody answers for five minutes.
    old.advance(300);
    assert_eq!(new.handover()["state"], "expired");

    new.asks(&old);
    sample(&new.local(&delete(HANDOVER)), "Empty");
    assert_eq!(new.handover(), json!({"state": "none"}));
    let left = old.local(&crate::common::Request::get(REQUESTS)).json();
    assert_eq!(left["requests"], json!([]), "withdrawn there as well");
    sample(&new.local(&delete(HANDOVER)), "Empty");
}

#[test]
fn test_one_at_a_time_for_ten_minutes() {
    covers!("F-HND-03");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    old.device("laptop", DeviceRight::Play);
    let ask = || post(HANDOVER, json!({"address": old.address()}));
    new.asks(&old);
    new.local(&ask()).refused(409, "busy");
    old.answers(true);
    let got = new.handover();
    new.local(&ask()).refused(409, "busy");
    assert_eq!(new.handover(), got);
    for host in [&old, &new] {
        host.advance(600);
    }
    assert_eq!(new.handover(), json!({"state": "none"}));
    new.local(&post(TAKE, all(&got, None)))
        .refused(404, "not_found");

    // The old host counts its own ten minutes: codes that come later find
    // nothing, whatever the new one's clock says.
    let got = listed(&old, &new);
    old.advance(600);
    new.local(&post(TAKE, all(&got, None)))
        .refused(404, "not_found");
    assert_eq!(new.open(), None);
    assert_eq!(new.handover()["state"], "expired");
    new.asks(&old);
}

#[test]
fn test_a_restart_of_either_side_ends_it() {
    covers!("F-HND-03");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Play);
    listed(&old, &new);
    let new = new.restarted();
    assert_eq!(new.handover(), json!({"state": "none"}));

    old.advance(30);
    let got = listed(&old, &new);
    let old = old.restarted();
    // Another port: the restarted host is out of reach at the old one, as
    // one that forgot the flow is.
    new.local(&post(TAKE, all(&got, None)))
        .refused(409, "no_answer");
    assert_eq!(new.open(), None);
    assert_eq!(old.offers(&laptop), Value::Null);

    // What was sent before outlives both.
    sample(&new.local(&delete(HANDOVER)), "Empty");
    old.advance(30);
    taken(&old, &new);
    let (old, new) = (old.restarted(), new.restarted());
    assert_eq!(new.open(), Some(1));
    let offer = old.offers(&laptop)[0].clone();
    sample(&sign_in(&new, &offer), "Token");
}

/// Lowered at the old host, a device takes no right to manage to the new one.
/// What it has read before counts on there.
#[test]
fn test_a_device_lowered_at_the_old_host_loses_its_offer() {
    covers!("F-HND-05");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Manage);
    let tablet = old.device("tablet", DeviceRight::Manage);
    taken(&old, &new);
    let list = old.local(&crate::common::Request::get(DEVICES)).json();
    let id = list["devices"][0]["id"].as_str().unwrap();
    let lower = crate::common::Request::new("PATCH", &format!("{DEVICES}/{id}"))
        .header("Content-Type", "application/json")
        .body(br#"{"right": "play"}"#);
    sample(&old.local(&lower), "Device");
    assert_eq!(old.offers(&laptop), Value::Null);
    assert_eq!(old.offers(&tablet).as_array().unwrap().len(), 1);
}

#[test]
fn test_a_device_removed_at_the_old_host_loses_its_offer() {
    covers!("F-HND-05");
    let (old, new) = (Host::new("den"), Host::new("desk"));
    let laptop = old.device("laptop", DeviceRight::Play);
    old.device("tablet", DeviceRight::Play);
    taken(&old, &new);
    assert_eq!(old.offers(&laptop).as_array().unwrap().len(), 1);
    let list = old.local(&crate::common::Request::get(DEVICES)).json();
    for d in list["devices"].as_array().unwrap() {
        let id = d["id"].as_str().unwrap();
        sample(&old.local(&delete(&format!("{DEVICES}/{id}"))), "Empty");
    }
    assert!(!old.has("handover_offers.json"));
    // The invites at the new host stay open until Withdraw or their end.
    assert_eq!(new.open(), Some(2));
    new.world.advance(Duration::from_secs(30 * 24 * 3600));
    assert_eq!(new.open(), None);
}
