//! What an order is refused for before anything runs.

use podstage_core::config;
use podstage_core::ops::steam as ops;
use podstage_core::steam::orders;
use podstage_core::steam::shared::SPARE_BYTES;
use podstage_proto::Code;
use podstage_proto::api::{SteamAction, SteamOrderRequest};
use podstage_testkit::steam_cache::{App, Cache, Depot, Package};
use podstage_testkit::{covers, sid};

use super::yard::*;

fn code(y: &Yard, asked: &SteamOrderRequest) -> Code {
    let e = ops::order(y.ctx(), asked).unwrap_err();
    assert_eq!(y.orders(), [], "a refused order is none");
    e.code
}

#[test]
fn test_an_order_names_a_game_it_can_be_done_for() {
    covers!("F-STM-01");
    let y = shared(34000);
    assert_eq!(code(&y, &ask(SteamAction::Install, 7)), Code::NotFound);
    assert_eq!(code(&y, &ask(SteamAction::Remove, RACER)), Code::Invalid);
    assert_eq!(code(&y, &ask(SteamAction::Update, RACER)), Code::Invalid);
    let mut asked = ask(SteamAction::Install, RACER);
    asked.appid = None;
    assert_eq!(code(&y, &asked), Code::Invalid);
    let mut asked = ask(SteamAction::Install, RACER);
    asked.prefix = true;
    assert_eq!(code(&y, &asked), Code::Invalid);
    install(&y.steamapps, RACER, "Demo Racer");
    assert_eq!(code(&y, &ask(SteamAction::Install, RACER)), Code::Invalid);
}

/// A game of the desktop's library is there already, and never podstage's
/// to change.
#[test]
fn test_a_game_of_the_desktop_is_not_touched() {
    covers!("F-STM-01");
    let y = at_home(34100);
    let desktop = y.ctx().paths.home.clone().unwrap();
    let desktop = desktop.join(".local/share/Steam/steamapps");
    install(&desktop, RACER, "Demo Racer");
    assert_eq!(code(&y, &ask(SteamAction::Install, RACER)), Code::Invalid);
    assert_eq!(code(&y, &ask(SteamAction::Remove, RACER)), Code::Invalid);
    assert_eq!(code(&y, &ask(SteamAction::Update, RACER)), Code::Invalid);
}

#[test]
fn test_an_order_needs_one_signed_in_sandbox() {
    covers!("F-STM-01");
    let y = shared(34200);
    let mut asked = ask(SteamAction::Install, RACER);
    asked.sandbox = Some(sid("stream-b"));
    assert_eq!(code(&y, &asked), Code::NoLogin);
    asked.sandbox = Some(sid("stream-c"));
    assert_eq!(code(&y, &asked), Code::Invalid);

    sign_in(&y.s.home("stream-b"));
    assert_eq!(code(&y, &ask(SteamAction::Install, RACER)), Code::Invalid);
    asked.sandbox = Some(sid("stream-a"));
    let work = ops::order(y.ctx(), &asked).unwrap();
    assert_eq!(work.orders[0].sandbox, sid("stream-a"));
    orders::done(y.ctx(), &y.orders()[0]).unwrap();

    for name in ["stream-a", "stream-b"] {
        std::fs::remove_file(crate::steam_fixture::login_file(&y.s.home(name))).unwrap();
    }
    assert_eq!(code(&y, &ask(SteamAction::Install, RACER)), Code::NoLogin);
}

/// The size of the game, what is on its way and the spare space.
#[test]
fn test_an_install_that_does_not_fit_says_what_it_needs() {
    covers!("F-STM-01");
    let y = shared(34300);
    let mut huge = App::game(TILES, "Tiles & Co", "Tiles");
    for n in 0..4000 {
        huge = huge.depot(Depot::new(100 + n).size(u32::MAX));
    }
    Cache::new()
        .package(Package::new(5, &[RACER, TILES]))
        .app(App::game(RACER, "Demo Racer", "Demo Racer").depot(Depot::new(6).size(50_000)))
        .app(huge)
        .write(&y.home());
    let e = ops::order(y.ctx(), &ask(SteamAction::Install, TILES)).unwrap_err();
    assert_eq!(e.code, Code::NoSpace);
    let needs = 4000 * u64::from(u32::MAX) + SPARE_BYTES;
    assert_eq!(e.extra.get("need_bytes").unwrap().as_u64(), Some(needs));
    assert!(e.extra.get("free_bytes").unwrap().as_u64().unwrap() < needs);
    ops::order(y.ctx(), &ask(SteamAction::Install, RACER)).unwrap();
}

/// Cancelling forgets a waiting order; there is nothing to take back.
#[test]
fn test_a_cancel_names_an_order() {
    covers!("F-STM-01");
    let y = shared(34400);
    assert_eq!(
        ops::cancel(y.ctx(), RACER).unwrap_err().code,
        Code::NotFound
    );
    y.order(SteamAction::Install, RACER);
    assert_eq!(ops::cancel(y.ctx(), RACER).unwrap().orders, []);
    assert_eq!(y.orders(), []);
    assert!(config::load(y.ctx()).is_ok());
}
