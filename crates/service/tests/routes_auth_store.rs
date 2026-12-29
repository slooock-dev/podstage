//! What the auth and device routes answer when a store is held or corrupt.

mod common;

use std::fs;

use common::{Request, local, send, start, token};
use podstage_core::auth::requests;
use podstage_proto::Code;
use podstage_proto::api::{COMMON_CODES, ROUTES};
use podstage_testkit::{World, covers};
use serde_json::json;

/// The contract lists `code` for route `id`, itself or as a code every
/// route may answer.
fn assert_listed(id: &str, code: Code) {
    let route = ROUTES.iter().find(|r| r.id == id).unwrap();
    assert!(
        route.codes.contains(&code) || COMMON_CODES.contains(&code),
        "{id} does not list {code:?}"
    );
}

fn body(method: &str, target: &str, value: serde_json::Value) -> Request {
    Request::new(method, target)
        .header("Content-Type", "application/json")
        .body(value.to_string().as_bytes())
}

/// Every route that changes an auth store answers `busy` while another
/// holds its lock. The requests run at once: each waits the lock out.
#[test]
fn test_the_writer_routes_answer_busy_while_the_store_is_held() {
    covers!("R-AUT-10");
    let world = World::new();
    let svc = start(&world);
    let mine = token(&world);
    // An answered request: its poll and its cancel change the store. The
    // socket asks, so the TCP address is under no limit.
    let ticket = local(
        &svc,
        &body("POST", "/api/v1/auth/request", json!({"device": "tablet"})),
    )
    .json();
    let id = ticket["id"].as_str().unwrap().to_owned();
    local(
        &svc,
        &body(
            "POST",
            &format!("/api/v1/auth/requests/{id}/allow"),
            json!({}),
        ),
    );
    let answered = json!({"id": id, "poll": ticket["poll"]});
    let routes = [
        (
            "auth.pair",
            "POST",
            "/api/v1/auth/pair".to_owned(),
            json!({"code": "ABCDEF", "device": "steamdeck"}),
        ),
        (
            "auth.request",
            "POST",
            "/api/v1/auth/request".to_owned(),
            json!({"device": "steamdeck"}),
        ),
        (
            "auth.request_poll",
            "POST",
            "/api/v1/auth/request/poll".to_owned(),
            answered.clone(),
        ),
        (
            "auth.request_cancel",
            "POST",
            "/api/v1/auth/request/cancel".to_owned(),
            answered,
        ),
        (
            "auth.invite",
            "POST",
            "/api/v1/auth/invite".to_owned(),
            json!({}),
        ),
        (
            "auth.logout",
            "POST",
            "/api/v1/auth/logout".to_owned(),
            json!({}),
        ),
        (
            "devices.rename",
            "PATCH",
            "/api/v1/auth/devices/00000000".to_owned(),
            json!({"name": "a"}),
        ),
        (
            "devices.revoke",
            "DELETE",
            "/api/v1/auth/devices/00000000".to_owned(),
            json!({}),
        ),
        (
            "devices.allow",
            "POST",
            "/api/v1/auth/requests/00000000/allow".to_owned(),
            json!({}),
        ),
        (
            "devices.deny",
            "POST",
            "/api/v1/auth/requests/00000000/deny".to_owned(),
            json!({}),
        ),
    ];
    let _held = requests::hold(&world.ctx()).unwrap();
    std::thread::scope(|scope| {
        for (id, method, path, value) in &routes {
            let (svc, mine) = (&svc, &mine);
            scope.spawn(move || {
                let answer = send(svc, &body(method, path, value.clone()).bearer(mine));
                assert_eq!(
                    (answer.status, answer.code()),
                    (409, "busy".to_owned()),
                    "{id}"
                );
            });
        }
    });
    for (id, ..) in &routes {
        assert_listed(id, Code::Busy);
    }
    svc.stop().unwrap();
}

/// A device store that does not read refuses a device caller at its token.
#[test]
fn test_a_corrupt_device_store_is_store_invalid() {
    let world = World::new();
    let svc = start(&world);
    let mine = token(&world);
    fs::write(world.paths().state_dir().join("web/devices.json"), "{").unwrap();
    for (id, path) in [
        ("auth.logout", "/api/v1/auth/logout"),
        ("devices.allow", "/api/v1/auth/requests/00000000/allow"),
        ("devices.deny", "/api/v1/auth/requests/00000000/deny"),
    ] {
        send(&svc, &body("POST", path, json!({})).bearer(&mine)).refused(500, "store_invalid");
        assert_listed(id, Code::StoreInvalid);
    }
    svc.stop().unwrap();
}
