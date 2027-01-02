//! The routes of Steam's games.

use podstage_testkit::covers;
use podstage_testkit::steam_cache::{App, Cache, Package};
use serde_json::{Value, json};

use crate::routes_support::*;

#[test]
fn test_the_routes_answer_without_a_signed_in_sandbox() {
    covers!("F-STM-01");
    crate::calls!("steam.games", "steam.order", "steam.cancel", "steam.art");
    let f = fix(EXAMPLE);
    let none = f.ok(f.get("/api/v1/steam/games"), 200, "SteamGames");
    assert_eq!(none["sandbox"], Value::Null);
    assert_eq!(none["games"], json!([]));
    f.get("/api/v1/steam/games?x=1").refused(400, "invalid");
    f.get("/api/v1/steam/art/1001").refused(404, "not_found");
    f.get("/api/v1/steam/art/1001?sandbox=stream-a")
        .refused(400, "invalid");
    f.get("/api/v1/steam/art/one").refused(400, "invalid");

    let order = |body: Value| f.post("/api/v1/steam/orders", body);
    order(json!({"action": "install", "appid": 1001})).refused(409, "no_login");
    order(json!({"action": "buy", "appid": 1001})).refused(400, "bad_json");
    f.delete("/api/v1/steam/orders/1001", json!({}))
        .refused(404, "not_found");
    f.delete("/api/v1/steam/orders/one", json!({}))
        .refused(400, "invalid");
    let state = f.ok(f.get("/api/v1/state"), 200, "State");
    assert!(state.get("steam").is_none(), "{state}");
    f.svc.stop().unwrap();
}

/// A state read a moment before is cached: a client would miss a remove,
/// which is over within a second.
#[test]
fn test_an_order_and_its_cancel_show_in_the_next_state() {
    covers!("F-STM-01");
    let f = fix(EXAMPLE);
    let seat = f.world.sandbox("stream-a").logged_in("player_one");
    Cache::new()
        .package(Package::new(5, &[1001]))
        .app(App::game(1001, "Demo Racer", "Demo Racer"))
        .write(seat.home());
    let ordered = || {
        let state = f.ok(f.get("/api/v1/state"), 200, "State");
        let orders = state["steam"]["orders"].as_array().cloned();
        let ids = orders.unwrap_or_default();
        ids.iter().map(|o| o["appid"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(ordered(), [json!(null); 0]);
    let install = json!({"action": "install", "appid": 1001});
    f.ok(f.post("/api/v1/steam/orders", install), 200, "SteamWork");
    assert_eq!(ordered(), [json!(1001)]);
    let gone = f.delete("/api/v1/steam/orders/1001", json!({}));
    f.ok(gone, 200, "SteamWork");
    assert_eq!(ordered(), [json!(null); 0]);
    f.svc.stop().unwrap();
}
