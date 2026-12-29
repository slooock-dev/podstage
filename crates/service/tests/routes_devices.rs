//! The device routes: the list, name and rights, revoke and the answers
//! to access requests; pairing a Moonlight in `routes_devices/pairing.rs`.

mod common;
#[path = "routes_devices/pairing.rs"]
mod pairing;

use std::fs;

use common::{Answer, Request, local, send, start, token};
use podstage_proto::contract::{Contract, check_sample};
use podstage_testkit::{World, covers};
use serde_json::{Value, json};

const CLEARED: &str = "podstage_token=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0";

fn contract() -> Contract {
    Contract::load(include_str!("../../../contracts/client-v2.json")).unwrap()
}

fn sample(answer: &Answer, name: &str) -> Value {
    assert_eq!(
        answer.status,
        200,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    let value = answer.json();
    check_sample(&contract(), name, &value).unwrap();
    value
}

fn with_body(method: &str, target: &str, body: Value) -> Request {
    Request::new(method, target)
        .header("Content-Type", "application/json")
        .body(body.to_string().as_bytes())
}

fn devices(svc: &podstage_service::Running) -> Value {
    sample(
        &local(svc, &Request::get("/api/v1/auth/devices")),
        "DeviceList",
    )
}

/// A second device and its token.
fn second(world: &World) -> (String, String) {
    let first = token(world);
    let other = token(world);
    (first, other)
}

/// LAN access on and the sandboxes stream-a and stream-b.
fn two_sandboxes(world: &World) {
    world.config(&format!(
        "{}\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n",
        common::LAN_ON
    ));
}

/// The id of the device holding `token`.
fn own_id(svc: &podstage_service::Running, token: &str) -> String {
    let list = send(svc, &Request::get("/api/v1/auth/devices").bearer(token)).json();
    list["current"].as_str().unwrap().to_owned()
}

#[test]
fn test_list_names_the_calling_device() {
    let world = World::new();
    let svc = start(&world);
    let mine = token(&world);
    let own = sample(
        &send(&svc, &Request::get("/api/v1/auth/devices").bearer(&mine)),
        "DeviceList",
    );
    assert_eq!(own["current"], own["devices"][0]["id"]);
    assert_eq!(own["devices"][0]["name"], "steamdeck");
    assert_eq!(devices(&svc)["current"], Value::Null);
    svc.stop().unwrap();
}

#[test]
fn test_rename_answers_the_device() {
    crate::calls!("devices.rename");
    let world = World::new();
    let svc = start(&world);
    let mine = token(&world);
    let id = devices(&svc)["devices"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/api/v1/auth/devices/{id}");
    let answer = send(
        &svc,
        &with_body("PATCH", &path, json!({"name": "tablet"})).bearer(&mine),
    );
    assert_eq!(sample(&answer, "Device")["name"], "tablet");
    let rename = |name: &str| local(&svc, &with_body("PATCH", &path, json!({"name": name})));
    rename("").refused(403, "bad_device");
    local(
        &svc,
        &with_body("PATCH", &format!("{path}?x=1"), json!({"name": "a"})),
    )
    .refused(400, "invalid");
    local(
        &svc,
        &with_body(
            "PATCH",
            "/api/v1/auth/devices/00000000",
            json!({"name": "a"}),
        ),
    )
    .refused(404, "not_found");
    fs::write(world.paths().state_dir().join("web/devices.json"), "{").unwrap();
    rename("tablet").refused(500, "store_invalid");
    svc.stop().unwrap();
}

#[test]
fn test_revoke_of_another_device_keeps_the_cookie_and_of_itself_clears_it() {
    crate::calls!("devices.revoke");
    let world = World::new();
    let svc = start(&world);
    let (mine, other) = second(&world);
    let list = devices(&svc);
    let id = |i: usize| list["devices"][i]["id"].as_str().unwrap().to_owned();
    let revoke = |device: &str| {
        with_body(
            "DELETE",
            &format!("/api/v1/auth/devices/{device}"),
            json!({}),
        )
    };
    let answer = send(&svc, &revoke(&id(1)).bearer(&mine));
    assert_eq!(sample(&answer, "Empty"), json!({}));
    assert!(answer.all("Set-Cookie").is_empty());
    send(&svc, &Request::get("/api/v1/state").bearer(&other)).refused(401, "unauthorized");

    let answer = send(&svc, &revoke(&id(0)).bearer(&mine));
    assert_eq!(sample(&answer, "Empty"), json!({}));
    assert_eq!(answer.all("Set-Cookie"), vec![CLEARED]);
    send(&svc, &Request::get("/api/v1/state").bearer(&mine)).refused(401, "unauthorized");

    local(&svc, &revoke("00000000")).refused(404, "not_found");
    local(&svc, &revoke("00000000?x=1")).refused(400, "invalid");
    // The local caller also revokes by name.
    token(&world);
    sample(&local(&svc, &revoke("steamdeck")), "Empty");
    fs::write(world.paths().state_dir().join("web/devices.json"), "{").unwrap();
    local(&svc, &revoke("steamdeck")).refused(500, "store_invalid");
    local(&svc, &Request::get("/api/v1/auth/devices")).refused(500, "store_invalid");
    local(&svc, &Request::get("/api/v1/auth/devices?x=1")).refused(400, "invalid");
    svc.stop().unwrap();
}

#[test]
fn test_deny_and_the_refusals_of_the_request_routes() {
    covers!("R-AUT-10");
    crate::calls!("devices.deny");
    let world = World::new();
    let svc = start(&world);
    let ticket = sample(
        &send(
            &svc,
            &Request::post("/api/v1/auth/request", r#"{"device":"tablet"}"#),
        ),
        "AccessTicket",
    );
    let id = ticket["id"].as_str().unwrap();
    let answer = |verb: &str| {
        local(
            &svc,
            &Request::post(&format!("/api/v1/auth/requests/{id}/{verb}"), "{}"),
        )
    };
    local(
        &svc,
        &Request::post(&format!("/api/v1/auth/requests/{id}/deny?x=1"), "{}"),
    )
    .refused(400, "invalid");
    local(
        &svc,
        &Request::post(&format!("/api/v1/auth/requests/{id}/allow?x=1"), "{}"),
    )
    .refused(400, "invalid");
    local(&svc, &Request::get("/api/v1/auth/requests?x=1")).refused(400, "invalid");
    assert_eq!(sample(&answer("deny"), "Empty"), json!({}));
    answer("deny").refused(404, "not_found");
    let poll = send(
        &svc,
        &Request::post(
            "/api/v1/auth/request/poll",
            &json!({"id": ticket["id"], "poll": ticket["poll"]}).to_string(),
        ),
    );
    assert_eq!(sample(&poll, "AccessPollState"), json!({"state": "denied"}));
    world.config(&format!("{}access_requests = false\n", common::LAN_ON));
    answer("allow").refused(403, "requests_off");
    let list = sample(
        &local(&svc, &Request::get("/api/v1/auth/requests")),
        "AccessRequestList",
    );
    assert_eq!(list["enabled"], false);
    svc.stop().unwrap();
}

#[test]
fn test_device_routes_need_a_token() {
    let world = World::new();
    let svc = start(&world);
    for req in [
        Request::get("/api/v1/auth/devices"),
        with_body(
            "PATCH",
            "/api/v1/auth/devices/00000000",
            json!({"name": "a"}),
        ),
        with_body("DELETE", "/api/v1/auth/devices/00000000", json!({})),
        Request::get("/api/v1/auth/requests"),
        Request::post("/api/v1/auth/requests/00000000/allow", "{}"),
        Request::post("/api/v1/auth/requests/00000000/deny", "{}"),
    ] {
        send(&svc, &req).refused(401, "unauthorized");
    }
    svc.stop().unwrap();
}

#[test]
fn test_patch_sets_the_sandboxes_a_device_may_open() {
    covers!("F-DEV-03", "F-DEV-01");
    let world = World::new();
    let svc = start(&world);
    two_sandboxes(&world);
    let mine = token(&world);
    let id = own_id(&svc, &mine);
    let path = format!("/api/v1/auth/devices/{id}");
    let patch = |body: Value| local(&svc, &with_body("PATCH", &path, body));
    let listed = sample(&patch(json!({"sandboxes": ["stream-a"]})), "Device");
    assert_eq!(listed["sandboxes"], json!(["stream-a"]));
    assert_eq!(
        (&listed["kind"], &listed["name"]),
        (&json!("web"), &json!("steamdeck"))
    );
    let both = sample(&patch(json!({"name": "tablet", "sandboxes": []})), "Device");
    assert_eq!(
        (&both["name"], &both["sandboxes"]),
        (&json!("tablet"), &json!([]))
    );
    // A name kept, null opens every sandbox, an absent field changes nothing.
    let all = sample(&patch(json!({"sandboxes": null})), "Device");
    assert_eq!(
        (&all["name"], &all["sandboxes"]),
        (&json!("tablet"), &Value::Null)
    );
    assert_eq!(sample(&patch(json!({})), "Device"), all);
    // A name that is no sandbox, or no sandbox name at all, changes nothing.
    patch(json!({"sandboxes": ["stream-z"]})).refused(400, "invalid");
    let answer = patch(json!({"sandboxes": ["stream-a", "../stream-b"]}));
    answer.refused(400, "invalid");
    assert!(answer.json()["error"]["fields"]["sandboxes[1]"].is_string());
    for bad in [json!({"sandboxes": "all"}), json!({"x": 1})] {
        patch(bad).refused(400, "bad_json");
    }
    let raw = Request::new("PATCH", &path)
        .header("Content-Type", "application/json")
        .body(b"{\"name\":\"\xff\xfe\"}");
    local(&svc, &raw).refused(400, "bad_json");
    patch(json!({"name": "x".repeat(41), "sandboxes": []})).refused(403, "bad_device");
    patch(json!({"name": "a\u{0}b"})).refused(403, "bad_device");
    assert_eq!(devices(&svc)["devices"][0], all);
    // An id with a path in it names no device.
    for target in ["..%2Fdevices", "%2E%2E", "00000000%00"] {
        local(
            &svc,
            &with_body(
                "PATCH",
                &format!("/api/v1/auth/devices/{target}"),
                json!({}),
            ),
        )
        .refused(404, "not_found");
    }
    svc.stop().unwrap();
}

#[test]
fn test_a_device_changes_its_own_rights() {
    covers!("F-DEV-03");
    // Rights are a play filter (design 6.6): a device changes any
    // device's rights, its own included, as the host does.
    let world = World::new();
    let svc = start(&world);
    two_sandboxes(&world);
    let (mine, other) = second(&world);
    let (me, them) = (own_id(&svc, &mine), own_id(&svc, &other));
    let patch = |id: &str, body: Value| {
        send(
            &svc,
            &with_body("PATCH", &format!("/api/v1/auth/devices/{id}"), body).bearer(&mine),
        )
    };
    let narrowed = sample(&patch(&them, json!({"sandboxes": ["stream-b"]})), "Device");
    assert_eq!(narrowed["sandboxes"], json!(["stream-b"]));
    sample(&patch(&me, json!({"sandboxes": []})), "Device");
    let widened = sample(&patch(&me, json!({"sandboxes": null})), "Device");
    assert_eq!(widened["sandboxes"], Value::Null);
    svc.stop().unwrap();
}

#[test]
fn test_a_device_call_notes_last_seen() {
    covers!("F-DEV-08");
    let world = World::new();
    let svc = start(&world);
    let mine = token(&world);
    assert_eq!(devices(&svc)["devices"][0]["last_seen"], Value::Null);
    sample(
        &send(&svc, &Request::get("/api/v1/auth/devices").bearer(&mine)),
        "DeviceList",
    );
    assert!(devices(&svc)["devices"][0]["last_seen"].is_u64());
    // A local call is no device call.
    token(&world);
    devices(&svc);
    assert_eq!(devices(&svc)["devices"][1]["last_seen"], Value::Null);
    svc.stop().unwrap();
}
