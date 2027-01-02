//! The list "Games" with a signed-in Steam: its sections, its orders and who
//! sees nothing of them. What is not installed has a page of its own
//! (`install.rs`).

use podstage_sdlui::input::Button;
use serde_json::Value;

use super::stock::*;
use super::*;

/// A PC with one signed-in sandbox: a game that waits for its update, one
/// that is as it should be, and two that are not installed.
pub fn one_pc(name: &'static str) -> Pc {
    let boxes = ["stream-a"];
    let mut waiting = steam(20, "Blue Racer", &boxes);
    waiting["update"] = json!("waiting");
    let pc = Pc::new(
        name,
        &boxes,
        vec![waiting, steam(10, "Amber Coast", &boxes)],
    );
    pc.change(|s| {
        let games = vec![
            installed(10, "Amber Coast", "current", &boxes),
            installed(20, "Blue Racer", "waiting", &boxes),
            owned(30, "Castle of Paper", Some(42 * GB)),
            owned(40, "Deep Signal", None),
        ];
        s.steam.accounts = vec![("stream-a", games)];
        s.steam.free = Some(100 * GB);
    });
    pc
}

pub fn rows(app: &App) -> Vec<String> {
    page(app).rows().map(|r| r.name().to_owned()).collect()
}

pub fn row(app: &App) -> Option<String> {
    page(app).row().map(|r| r.name().to_owned())
}

/// The list over `pcs`, opened with X, once every account answered.
pub fn listing(pcs: &[&Pc], home: &Home) -> Client {
    let mut c = Client::of(known(pcs, home), home);
    c.until("the hosts", |a| {
        a.pcs().iter().all(|pc| pc.state.is_some()) && lines(a).iter().all(String::is_empty)
    });
    c.app.act(Action::Extra);
    assert!(matches!(c.app.page, Page::Games(_)));
    // The accounts of every PC answered: what each has is managed there.
    c.until("the games", |a| {
        let signed_in = |pc: &&podstage_remote::screens::Pc| {
            let state = pc.state.as_ref();
            state.is_some_and(|s| s.host.steam_orders)
        };
        let has = |key| page(a).games.iter().any(|g| g.managed.contains(&key));
        let mut pcs = a.pcs().iter().filter(signed_in);
        !page(a).games.is_empty() && pcs.all(|pc| has(pc.key))
    });
    c
}

pub fn at(c: &mut Client, name: &str) {
    for _ in 0..rows(&c.app).len() {
        c.app.act(Action::Move(Dir::Up));
    }
    c.app.act(Action::Move(Dir::Down));
    while row(&c.app).as_deref() != Some(name) {
        let before = row(&c.app);
        c.app.act(Action::Move(Dir::Down));
        assert_ne!(row(&c.app), before, "{name} is listed");
    }
}

pub fn asks(app: &App) -> bool {
    matches!(app.overlay, Some(Overlay::Choice(_)))
}

#[test]
fn test_one_pc_with_a_signed_in_steam_has_the_list_of_all_it_owns() {
    covers!("F-CLT-13", "F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| {
        let mut loads = order(50, &json!("Echo Park"), &json!("install"), "running");
        (loads["done_bytes"], loads["total_bytes"]) = (json!(3 * GB), json!(12 * GB));
        let after = order(60, &json!("Fern Valley"), &json!("remove"), "waiting");
        s.steam.orders = vec![loads, after];
    });
    let home = Home::new("");
    let mut c = Client::of(known(&[&a], &home), &home);
    c.until("the host", |a| !a.shown().is_empty());
    let (mut c, texts) = c.texts();
    in_order(&texts, &["Games", "stream-a", "Games"]);
    c.app.act(Action::Extra);
    c.until("the games", |a| {
        rows(a).len() == 4 && page(a).games.iter().all(|g| !g.managed.is_empty())
    });
    let (_, texts) = c.texts();
    for head in ["Games", "Sandboxes", "Update all (1)", "Install a game"] {
        assert!(texts.iter().any(|t| t == head), "{head}: {texts:?}");
    }
    let want = [
        "Running now",
        "Echo Park",
        "is being installed, 12 GB",
        "25 %",
        "Fern Valley",
        "is removed after that",
        "waits",
        "Installed",
        "Amber Coast",
        "Steam  \u{b7}  6.0 GB",
        "Blue Racer",
        "Steam  \u{b7}  6.0 GB",
        "Update waiting",
    ];
    in_order(&texts, &want);
    for gone in ["Not installed", "Castle of Paper", "100 GB free"] {
        assert!(!texts.iter().any(|t| t == gone), "{gone}: {texts:?}");
    }
}

/// Who signed nobody in has the start page as it is, and nothing is asked.
#[test]
fn test_a_signed_out_host_and_one_without_the_routes_are_asked_for_nothing() {
    covers!("F-CLT-13", "F-STM-01");
    let out = one_pc("pc-a");
    out.change(|s| s.steam.accounts.clear());
    let home = Home::new("");
    let mut c = Client::of(known(&[&out], &home), &home);
    c.until("the host", |a| !a.shown().is_empty());
    let (mut c, texts) = c.texts();
    assert!(!texts.contains(&"Games".to_owned()), "{texts:?}");
    c.app.act(Action::Extra);
    assert!(matches!(c.app.page, Page::Tiles(_)), "X does nothing");
    c.now += 60_000;
    c.tick(5);
    assert_eq!((out.count(LIBRARY), out.count(STEAM_GAMES)), (0, 0));

    // Beside a PC with a Steam the older one lists what it has.
    let new = one_pc("pc-b");
    let home = Home::new("");
    let c = listing(&[&out, &new], &home);
    let (c, texts) = c.texts();
    let both = "Steam  \u{b7}  pc-a, pc-b  \u{b7}  6.0 GB";
    in_order(&texts, &["Amber Coast", both]);
    assert_eq!(out.count(STEAM_GAMES), 0);
    drop(c);
}

/// A row says where its game comes from. One added by hand, from a folder or
/// from a shortcut is an own one, as is one of a host that does not say it.
#[test]
fn test_a_row_says_where_its_game_comes_from() {
    covers!("F-CLT-13");
    let a = one_pc("pc-a");
    let from = |name: &str, origin: &str| {
        let mut game = own(name, name, &["stream-a"]);
        if !origin.is_empty() {
            game["origin"] = json!(origin);
        }
        game
    };
    a.change(|s| {
        s.games = vec![
            from("Amber Coast", "heroic"),
            from("Blue Racer", "lutris"),
            from("Castle of Paper", "scan"),
            from("Deep Signal", "manual"),
            from("Echo Park", "desktop-steam"),
            from("Fern Valley", ""),
            steam(70, "Hollow Peaks", &["stream-a"]),
        ];
        s.steam.accounts.clear();
    });
    let b = Pc::new("pc-b", &["stream-b"], vec![own("x", "Iron Orchard", &[])]);
    let home = Home::new("");
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("the hosts", |a| {
        a.pcs().iter().all(|pc| pc.state.is_some()) && lines(a).iter().all(String::is_empty)
    });
    c.app.act(Action::Extra);
    c.until("the games", |a| page(a).games.len() == 8);
    let want = [
        ("Amber Coast", "Heroic"),
        ("Blue Racer", "Lutris"),
        ("Castle of Paper", "Own"),
        ("Deep Signal", "Own"),
        ("Echo Park", "Own"),
        ("Fern Valley", "Own"),
        ("Hollow Peaks", "Steam"),
    ];
    for (name, origin) in want {
        c.select(name);
        let (client, texts) = c.texts();
        c = client;
        let line = format!("{origin}  \u{b7}  pc-a");
        let at = texts.iter().position(|t| t == name).expect(name);
        assert!(
            texts[at + 1].starts_with(&line),
            "{name}: {}",
            texts[at + 1]
        );
    }
}

/// It plays what it may open. Orders, the game's page and what is not
/// installed are for a device that manages the PC.
#[test]
fn test_a_device_that_only_plays_sees_the_installed_games_alone() {
    covers!("F-CLT-13", "F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| {
        s.right = "play";
        s.steam.orders = vec![order(
            30,
            &json!("Castle of Paper"),
            &json!("install"),
            "waiting",
        )];
    });
    let home = Home::new("");
    let mut c = Client::of(known(&[&a], &home), &home);
    c.until("the host", |a| !a.shown().is_empty());
    c.app.act(Action::Extra);
    c.until("the games", |a| rows(a) == ["Amber Coast", "Blue Racer"]);
    c.app.act(Action::Extra);
    c.app.act(Action::Press(Button::Y));
    assert!(matches!(c.app.page, Page::Games(_)), "no page of a game");
    assert_eq!(rows(&c.app), ["Amber Coast", "Blue Racer"]);
    let (mut c, texts) = c.texts();
    for never in [
        "Manage",
        "Update all (1)",
        "Install a game",
        "Installed",
        "Castle of Paper",
        "100 GB free",
    ] {
        assert!(!texts.iter().any(|t| t == never), "{never}: {texts:?}");
    }
    c.now += 60_000;
    c.tick(5);
    assert_eq!(a.count(STEAM_GAMES), 0);
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Session(_)));
}

#[test]
fn test_an_order_ends_only_after_a_yes() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| {
        s.steam.orders = vec![order(
            30,
            &json!("Castle of Paper"),
            &json!("install"),
            "waiting",
        )];
        s.steam.waits = Some("session");
    });
    let home = Home::new("");
    let mut c = listing(&[&a], &home);
    at(&mut c, "Castle of Paper");
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &[
            "Waiting",
            "Castle of Paper",
            "goes on once nobody plays",
            "Cancel",
        ],
    );
    c.app.act(Action::Confirm);
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &["Cancel the install of Castle of Paper?", "Yes", "No"],
    );
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    c.tick(3);
    assert!(a.sent("DELETE", ORDERS).is_empty());
    c.app.act(Action::Confirm);
    c.app.act(Action::Confirm);
    c.until("the end", |a| page(a).orders.is_empty());
    assert_eq!(a.count("/api/v1/steam/orders/30"), 1);
    assert_eq!(rows(&c.app), ["Amber Coast", "Blue Racer"]);
}

#[test]
fn test_a_failed_order_says_why_and_is_tried_again_or_goes() {
    covers!("F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| {
        let mut failed = order(20, &json!("Blue Racer"), &json!("remove"), "failed");
        failed["prefix"] = json!(true);
        s.steam.orders = vec![failed];
    });
    let home = Home::new("");
    let mut c = listing(&[&a], &home);
    at(&mut c, "Blue Racer");
    for (moves, method) in [(0, "POST"), (1, "DELETE")] {
        let (back, texts) = c.texts();
        c = back;
        in_order(
            &texts,
            &["Not done", "Blue Racer", "Steam did not manage it."],
        );
        c.app.act(Action::Confirm);
        let (back, texts) = c.texts();
        c = back;
        in_order(&texts, &["Try again", "Remove from the list", "Cancel"]);
        for _ in 0..moves {
            c.app.act(Action::Move(Dir::Down));
        }
        c.app.act(Action::Confirm);
        c.until("the answer", |_| a.sent(method, ORDERS).len() == 1);
        c.until("the list", |a| {
            page(a)
                .orders
                .iter()
                .all(|o| o.order.state.as_str() == "waiting")
        });
        if method == "POST" {
            let again =
                json!({"action": "remove", "appid": 20, "sandbox": "stream-a", "prefix": true});
            assert_eq!(a.sent(method, ORDERS), [again]);
            a.change(|s| s.steam.orders[0]["state"] = json!("failed"));
            c.now += 4_000;
            c.until("the failure", |a| page(a).orders[0].failed());
            at(&mut c, "Blue Racer");
        }
    }
    assert!(page(&c.app).orders.is_empty());
}

#[test]
fn test_update_all_orders_once_for_each_account_that_has_updates() {
    covers!("F-STM-01");
    let (a, b) = (one_pc("pc-a"), one_pc("pc-b"));
    // The second account of pc-a shares the game of the first.
    a.change(|s| {
        s.sandboxes.push(sandbox("stream-b", true, json!([])));
        let games = vec![
            installed(20, "Blue Racer", "waiting", &["stream-a", "stream-b"]),
            installed(70, "Glass Harbour", "waiting", &["stream-b"]),
        ];
        s.steam.accounts.push(("stream-b", games));
    });
    b.change(|s| s.steam.accounts[0].1[1]["update"] = json!("current"));
    let home = Home::new("");
    let mut c = listing(&[&a, &b], &home);
    at(&mut c, "Amber Coast");
    c.app.act(Action::Move(Dir::Up));
    c.app.act(Action::Move(Dir::Left));
    let (mut c, texts) = c.texts();
    in_order(&texts, &["Games", "Update all (2)", "Update"]);
    c.app.act(Action::Confirm);
    c.until("the orders", |_| a.sent("POST", ORDERS).len() == 2);
    let every = |sandbox: &str| json!({"action": "update", "sandbox": sandbox});
    let mut sent = a.sent("POST", ORDERS);
    sent.sort_by_key(Value::to_string);
    assert_eq!(sent, [every("stream-a"), every("stream-b")]);
    assert!(b.sent("POST", ORDERS).is_empty());
}

/// An install that ended is there at once, not with the next half minute.
#[test]
fn test_the_list_is_read_again_when_an_order_ends() {
    covers!("F-CLT-13", "F-STM-01");
    let a = one_pc("pc-a");
    a.change(|s| {
        s.steam.orders = vec![order(
            30,
            &json!("Castle of Paper"),
            &json!("install"),
            "running",
        )];
    });
    let home = Home::new("");
    let mut c = listing(&[&a], &home);
    let asked = a.count(STEAM_GAMES);
    a.change(|s| {
        s.steam.orders.clear();
        s.games.push(steam(30, "Castle of Paper", &["stream-a"]));
        s.steam.accounts[0].1[2] = installed(30, "Castle of Paper", "current", &["stream-a"]);
    });
    let from = c.now;
    c.until("the game", |a| listed(a).len() == 3);
    assert!(c.now - from < 20_000, "{}", c.now - from);
    assert!(a.count(STEAM_GAMES) > asked);
    assert_eq!(rows(&c.app)[2..], ["Castle of Paper"]);
}

/// From section to section, and in a long one by the first letter.
#[test]
fn test_the_shoulder_buttons_jump_between_sections_and_letters() {
    covers!("F-CLT-13");
    let a = one_pc("pc-a");
    a.change(|s| {
        s.steam.orders = vec![order(20, &json!("Blue Racer"), &json!("update"), "waiting")];
        let names = [
            "1 Up", "2 Up", "Ants", "Axes", "Bees", "Caves", "cups", "Dunes", "Dust",
        ];
        let games = names.iter().enumerate();
        let games = games.map(|(i, name)| installed(100 + i as u32, name, "current", &[]));
        s.games.clear();
        s.steam.accounts[0].1 = games.collect();
    });
    let home = Home::new("");
    let mut c = listing(&[&a], &home);
    for _ in 0..3 {
        c.app.act(Action::Move(Dir::Up));
    }
    assert_eq!(row(&c.app), None, "on the header");
    let mut jump = |dir, to: &[&str]| {
        for name in to {
            c.app.act(Action::Jump(dir));
            assert_eq!(row(&c.app).as_deref(), Some(*name), "{dir:?}");
        }
    };
    let down = [
        "Blue Racer",
        "1 Up",
        "Ants",
        "Bees",
        "Caves",
        "Dunes",
        "Dunes",
    ];
    jump(Dir::Down, &down);
    let up = ["Caves", "Bees", "Ants", "1 Up", "Blue Racer", "Blue Racer"];
    jump(Dir::Up, &up);
}
