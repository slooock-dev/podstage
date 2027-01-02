//! The page behind "Install a game": what the accounts own that is not
//! installed, the questions of an install, and the rows once it is ordered.

use podstage_remote::screens::GameRow as Row;
use podstage_sdlui::input::Button;
use serde_json::Value;

use super::steam::{asks, at, listing, one_pc, row, rows};
use super::stock::*;
use super::*;

const APPS: [&str; 2] = ["Castle of Paper", "Deep Signal"];

/// The page over `pcs`, opened from the list with Y.
fn installing(pcs: &[&Pc], home: &Home) -> Client {
    let mut c = listing(pcs, home);
    c.app.act(Action::Press(Button::Y));
    assert!(offered(&c.app), "{:?}", rows(&c.app));
    c
}

/// The page shows, not the list.
fn offered(app: &App) -> bool {
    page(app).games.is_empty()
}

/// Presses Install for the game `name` and takes the first answer.
fn install(c: &mut Client, name: &str) {
    at(c, name);
    c.app.act(Action::Confirm);
    assert!(asks(&c.app));
    c.app.act(Action::Confirm);
}

fn castle(state: &str) -> Value {
    order(30, &json!("Castle of Paper"), &json!("install"), state)
}

#[test]
fn test_what_is_not_installed_has_a_page_of_its_own() {
    covers!("F-CLT-13", "F-STM-01");
    let a = one_pc("pc-a");
    let home = Home::new("");
    let mut c = listing(&[&a], &home);
    at(&mut c, "Blue Racer");
    let (mut c, texts) = c.texts();
    let hints = ["Play", "Manage", "Install a game", "Back"];
    in_order(&texts, &hints);
    assert_eq!(rows(&c.app), ["Amber Coast", "Blue Racer"]);
    c.app.act(Action::Press(Button::Y));
    assert_eq!(rows(&c.app), APPS);
    assert_eq!(row(&c.app).as_deref(), Some(APPS[0]), "the first row");
    let (mut c, texts) = c.texts();
    let want = [
        "Install a game",
        "Games",
        "100 GB free",
        "Castle of Paper",
        "42 GB",
        "Deep Signal",
        "size unknown",
        "Install",
        "Back",
    ];
    in_order(&texts, &want);
    for never in ["Not installed", "Update all (1)", "Manage", "Amber Coast"] {
        assert!(!texts.iter().any(|t| t == never), "{never}: {texts:?}");
    }
    // B leads back to the row the list had.
    c.app.act(Action::Back);
    assert_eq!(row(&c.app).as_deref(), Some("Blue Racer"));

    // The button of the header leads there too, and B back to it.
    c.app.act(Action::Jump(Dir::Up));
    for _ in 0..2 {
        c.app.act(Action::Move(Dir::Up));
    }
    for _ in 0..2 {
        c.app.act(Action::Move(Dir::Left));
    }
    c.app.act(Action::Confirm);
    assert_eq!(rows(&c.app), APPS);
    c.app.act(Action::Move(Dir::Up));
    c.app.act(Action::Confirm);
    assert!(!offered(&c.app), "the button Games");
    c.app.act(Action::Confirm);
    assert!(offered(&c.app), "the focus is on the button again");
}

/// Far down a long list the page leaves everything where it was.
#[test]
fn test_the_list_keeps_its_place_while_the_page_is_open() {
    covers!("F-CLT-13");
    let a = one_pc("pc-a");
    a.change(|s| {
        let games =
            (0..40).map(|i| installed(200 + i, &format!("Game {i:02}"), "current", &["stream-a"]));
        s.steam.accounts[0].1.extend(games);
    });
    let home = Home::new("");
    let mut c = listing(&[&a], &home);
    at(&mut c, "Game 30");
    let (mut c, before) = c.texts();
    c.app.act(Action::Press(Button::Y));
    c.app.act(Action::Move(Dir::Down));
    c.now += 10_000;
    c.tick(5);
    c.app.act(Action::Back);
    let (_, after) = c.texts();
    assert_eq!(after, before);
}

#[test]
fn test_an_install_is_asked_with_its_size_and_its_row_keeps_the_focus() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    let home = Home::new("");
    let mut c = installing(&[&a], &home);
    at(&mut c, "Castle of Paper");
    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    let said = "It takes 42 GB. 100 GB are free.";
    in_order(
        &texts,
        &["Install Castle of Paper?", said, "Install", "Cancel"],
    );
    c.app.act(Action::Back);
    assert!(!asks(&c.app));
    c.tick(3);
    assert!(a.sent("POST", ORDERS).is_empty());
    c.app.act(Action::Confirm);
    c.app.act(Action::Confirm);
    c.until("the order", |_| a.sent("POST", ORDERS).len() == 1);
    let sent = a.sent("POST", ORDERS);
    let want = json!({"action": "install", "appid": 30, "sandbox": "stream-a"});
    assert_eq!(sent, [want]);
    c.tick(3);
    // The page stays, and so does the focus: the row is the order now.
    assert_eq!(rows(&c.app), APPS);
    assert_eq!(row(&c.app).as_deref(), Some("Castle of Paper"));
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &["Castle of Paper", "starts in a moment", "waits", "Cancel"],
    );
    // One that goes on shows how far it is.
    let mut loads = castle("running");
    (loads["done_bytes"], loads["total_bytes"]) = (json!(21 * GB), json!(42 * GB));
    a.change(|s| s.steam.orders = vec![loads]);
    c.now += 4_000;
    c.tick(5);
    let (mut c, texts) = c.texts();
    let want = ["Castle of Paper", "is being installed, 42 GB", "50 %"];
    in_order(&texts, &want);
    assert_eq!(row(&c.app).as_deref(), Some("Castle of Paper"));
    // Installed: it leaves the page, the next one has the focus.
    a.change(|s| {
        s.steam.orders.clear();
        s.games.push(steam(30, "Castle of Paper", &["stream-a"]));
        s.steam.accounts[0].1[2] = installed(30, "Castle of Paper", "current", &["stream-a"]);
    });
    c.now += 4_000;
    c.until("the end", |a| rows(a) == ["Deep Signal"]);
    assert_eq!(row(&c.app).as_deref(), Some("Deep Signal"));
    c.app.act(Action::Back);
    assert_eq!(
        rows(&c.app),
        ["Amber Coast", "Blue Racer", "Castle of Paper"]
    );
}

/// Steam names no size for a game, and somebody plays.
#[test]
fn test_an_install_says_what_is_not_known_and_when_it_starts() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| s.running = vec!["stream-a"]);
    let home = Home::new("");
    let mut c = installing(&[&a], &home);
    at(&mut c, "Deep Signal");
    c.app.act(Action::Confirm);
    let (_, texts) = c.texts();
    let size = "Steam does not say yet how much it takes. 100 GB are free.";
    in_order(&texts, &[size, "It is installed once nobody plays there."]);
}

/// Several orders, one after the other: each has its row by name, and a
/// press on it does what it does in the list.
#[test]
fn test_an_ordered_row_is_cancelled_or_tried_again_where_it_is() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    let home = Home::new("");
    let mut c = installing(&[&a], &home);
    install(&mut c, "Deep Signal");
    c.until("the order", |_| a.sent("POST", ORDERS).len() == 1);
    install(&mut c, "Castle of Paper");
    c.until("the orders", |_| a.sent("POST", ORDERS).len() == 2);
    c.tick(3);
    assert_eq!(rows(&c.app), APPS, "by name, not in the order they go");
    let (mut c, texts) = c.texts();
    let want = [
        "Castle of Paper",
        "after other orders",
        "waits",
        "Deep Signal",
        "starts in a moment",
    ];
    in_order(&texts, &want);

    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    let title = "Cancel the install of Castle of Paper?";
    in_order(&texts, &[title, "Yes", "No"]);
    c.app.act(Action::Confirm);
    c.until("the end", |_| a.count("/api/v1/steam/orders/30") == 1);
    c.tick(3);
    assert_eq!(rows(&c.app), APPS);
    assert_eq!(row(&c.app).as_deref(), Some("Castle of Paper"));
    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    in_order(&texts, &["Install Castle of Paper?"]);
    c.app.act(Action::Back);

    let mut failed = castle("failed");
    failed["why"] = json!("There is not enough free space for this game.");
    a.change(|s| s.steam.orders = vec![failed]);
    c.now += 4_000;
    c.tick(5);
    assert_eq!(rows(&c.app), APPS, "a failed one is listed once");
    let (mut c, texts) = c.texts();
    let why = "There is not enough free space for this game.";
    in_order(&texts, &["Castle of Paper", why, "Select"]);
    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    in_order(&texts, &["Try again", "Remove from the list", "Cancel"]);
    c.app.act(Action::Confirm);
    c.until("the new try", |_| a.sent("POST", ORDERS).len() == 3);
    c.tick(3);
    assert_eq!(row(&c.app).as_deref(), Some("Castle of Paper"));
}

#[test]
fn test_an_install_without_room_cannot_be_ordered() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| s.steam.free = Some(50 * GB));
    let home = Home::new("");
    let mut c = installing(&[&a], &home);
    at(&mut c, "Castle of Paper");
    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    let line = "That is not enough: 20 GB have to stay free beside it.";
    in_order(
        &texts,
        &["It takes 42 GB. 50 GB are free.", line, "Install", "Cancel"],
    );
    c.app.act(Action::Move(Dir::Up));
    c.app.act(Action::Confirm);
    assert!(!asks(&c.app), "Cancel has the focus alone");
    c.tick(3);
    assert!(a.sent("POST", ORDERS).is_empty());
}

#[test]
fn test_an_install_asks_to_which_pc_and_goes_there_alone() {
    covers!("F-STM-01", "F-CLT-11");
    let (a, b) = (one_pc("pc-a"), one_pc("pc-b"));
    b.change(|s| s.steam.free = Some(900 * GB));
    let home = Home::new("");
    let c = installing(&[&a, &b], &home);
    let (mut c, texts) = c.texts();
    let both = [
        "pc-a: 100 GB free  \u{b7}  pc-b: 900 GB free",
        "pc-a, pc-b  \u{b7}  42 GB",
    ];
    in_order(&texts, &both);
    at(&mut c, "Castle of Paper");
    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    let to = [
        "Where to?",
        "pc-a, 100 GB free",
        "pc-b, 900 GB free",
        "Cancel",
    ];
    in_order(&texts, &to);
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    c.until("the order", |_| b.sent("POST", ORDERS).len() == 1);
    c.tick(3);
    assert_eq!(
        (a.sent("POST", ORDERS).len(), b.sent("POST", ORDERS).len()),
        (0, 1)
    );
    // The other PC can have it as well. The order has the focus.
    assert_eq!(rows(&c.app), [APPS[0], APPS[0], APPS[1]]);
    let (mut c, texts) = c.texts();
    let want = [
        "Castle of Paper",
        "pc-b: starts in a moment",
        "Castle of Paper",
        "pc-a  \u{b7}  42 GB",
        "Cancel",
    ];
    in_order(&texts, &want);
    c.now += 4_000;
    c.tick(5);
    assert!(matches!(page(&c.app).row(), Some(Row::Order(_))));
    b.side.check_tokens();
}

#[test]
fn test_an_order_the_host_refuses_is_told_on_the_page() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    let home = Home::new("");
    let mut c = installing(&[&a], &home);
    let space = json!({"need_bytes": 62 * GB, "free_bytes": 40 * GB});
    for (status, code, extra, want) in [
        (
            409,
            "no_space",
            space,
            "Not enough space: 62 GB are needed, 40 GB are free.",
        ),
        (
            409,
            "desktop_steam",
            json!({}),
            "Steam is open on the PC's desktop. Close it there and try again.",
        ),
    ] {
        a.change(|s| s.steam.refuses = Some((status, code, extra)));
        at(&mut c, "Castle of Paper");
        c.app.act(Action::Confirm);
        c.app.act(Action::Confirm);
        c.until("the refusal", |a| !page(a).note.is_empty());
        assert_eq!(page(&c.app).note, want);
        assert!(matches!(page(&c.app).row(), Some(Row::Offer(_))));
    }
    // It goes with the next move.
    c.app.act(Action::Move(Dir::Down));
    assert_eq!(page(&c.app).note, "");
}

/// With nothing installed the list is one line, and the focus is where the
/// first game comes from.
#[test]
fn test_with_nothing_installed_the_button_has_the_focus() {
    covers!("F-CLT-13");
    let a = one_pc("pc-a");
    a.change(|s| {
        s.games.clear();
        s.steam.accounts[0].1.drain(..2);
    });
    let home = Home::new("");
    let mut c = Client::of(known(&[&a], &home), &home);
    c.until("the host", |a| !a.shown().is_empty());
    c.app.act(Action::Extra);
    c.tick(20);
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &[
            "Games",
            "Install a game",
            "No games installed yet.",
            "Install a game",
        ],
    );
    c.app.act(Action::Confirm);
    assert_eq!(rows(&c.app), APPS);

    // And with nothing left to install the page is.
    a.change(|s| {
        s.games = vec![steam(30, APPS[0], &[]), steam(40, APPS[1], &[])];
        s.steam.accounts[0].1 = vec![
            installed(30, APPS[0], "current", &["stream-a"]),
            installed(40, APPS[1], "current", &["stream-a"]),
        ];
    });
    c.now += 60_000;
    c.until("the last", |a| rows(a).is_empty());
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &["Install a game", "There is nothing left to install."],
    );
    c.app.act(Action::Back);
    assert_eq!(rows(&c.app), APPS);
    c.app.act(Action::Press(Button::Y));
    assert!(!offered(&c.app), "there is nothing to open");
    let (_, texts) = c.texts();
    assert!(!texts.contains(&"Install a game".to_owned()), "{texts:?}");
}

/// 600 offers: L1 and R1 go by letter, Left and Right by the rows shown, and
/// only those are drawn.
#[test]
fn test_several_hundred_offers_go_by_letter_and_by_page() {
    covers!("F-CLT-13");
    let a = one_pc("pc-a");
    a.change(|s| {
        let names = (b'A'..=b'Z').cycle().take(600).enumerate();
        let games = names.map(|(i, c)| {
            owned(
                1000 + i as u32,
                &format!("{} game {i:03}", char::from(c)),
                Some(GB),
            )
        });
        s.steam.accounts[0].1.truncate(2);
        s.steam.accounts[0].1.extend(games);
    });
    let home = Home::new("");
    let c = installing(&[&a], &home);
    assert_eq!(rows(&c.app).len(), 600);
    let (mut c, texts) = c.texts();
    assert!(texts.len() < 60, "the rows on the screen: {}", texts.len());
    let first = |app: &App| row(app).expect("a row")[..1].to_owned();
    for letter in ["B", "C", "D"] {
        c.app.act(Action::Jump(Dir::Down));
        assert_eq!(first(&c.app), letter);
    }
    c.app.act(Action::Jump(Dir::Up));
    assert_eq!(first(&c.app), "C");
    let (mut c, _) = c.texts();
    let place = |app: &App| rows(app).iter().position(|r| Some(r) == row(app).as_ref());
    let from = place(&c.app).expect("a row");
    c.app.act(Action::Move(Dir::Right));
    let to = place(&c.app).expect("a row");
    assert!((3..20).contains(&(to - from)), "{from} to {to}");
    c.app.act(Action::Move(Dir::Left));
    assert_eq!(place(&c.app), Some(from));
}
