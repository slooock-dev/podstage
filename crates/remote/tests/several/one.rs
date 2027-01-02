//! The page of a Steam game of a managed PC: the sandboxes that show it, the
//! session that starts with it, its update and its end.

use podstage_remote::screens::{OneGame, OneRow};
use podstage_sdlui::input::Button;

use super::stock::*;
use super::*;

const BOX_A: &str = "/api/v1/sandboxes/stream-a";
const BOX_B: &str = "/api/v1/sandboxes/stream-b";

/// A PC with two games: stream-a shows every game, stream-b the first alone.
fn pc(name: &'static str) -> Pc {
    let both = ["stream-a", "stream-b"];
    let mut waiting = steam(10, "Amber Coast", &both);
    waiting["update"] = json!("waiting");
    let games = vec![waiting, steam(20, "Blue Racer", &both[..1])];
    let pc = Pc::new(name, &both, games);
    pc.change(|s| {
        let games = vec![
            installed(10, "Amber Coast", "waiting", &both),
            installed(20, "Blue Racer", "current", &both[..1]),
        ];
        s.steam.accounts = vec![("stream-a", games)];
        s.steam.boxes = vec![sandbox_box("stream-a", &[]), sandbox_box("stream-b", &[10])];
    });
    pc
}

fn one(app: &App) -> &OneGame {
    match &app.page {
        Page::OneGame(page) => page,
        _ => panic!("the page of a game"),
    }
}

/// The page of `game`, opened from the list with X, its sandboxes read.
fn opened(pcs: &[&Pc], home: &Home, game: &str) -> Client {
    let mut c = Client::of(known(pcs, home), home);
    c.until("the hosts", |a| {
        lines(a).iter().all(String::is_empty) && !a.shown().is_empty()
    });
    c.app.act(Action::Extra);
    c.until("the games", |a| {
        page(a).games.iter().any(|g| !g.managed.is_empty())
    });
    c.select(game);
    c.app.act(Action::Extra);
    c.until("the sandboxes", |a| {
        let Page::OneGame(one) = &a.page else {
            return false;
        };
        !pcs[0].sent("GET", "/api/v1/steam/library").is_empty()
            && (a.one_rows(one).contains(&OneRow::Start) || a.one_rows(one).len() < 2)
    });
    c
}

/// Presses `row` of the page.
fn press_row(c: &mut Client, row: &OneRow) {
    let rows = c.app.one_rows(one(&c.app));
    let at = rows.iter().position(|r| r == row).expect("the row");
    for _ in 0..rows.len() {
        c.app.act(Action::Move(Dir::Up));
    }
    for _ in 0..at {
        c.app.act(Action::Move(Dir::Down));
    }
    c.app.act(Action::Confirm);
}

fn shown(sandbox: &str) -> OneRow {
    OneRow::Shown(sid(sandbox))
}

#[test]
fn test_the_page_of_a_game_lists_what_can_be_done_with_it() {
    covers!("F-STM-01", "F-STM-02");
    let a = pc("pc-a");
    let home = Home::new("");
    let c = opened(&[&a], &home, "Amber Coast");
    let rows = c.app.one_rows(one(&c.app));
    let want = [
        OneRow::Play,
        OneRow::Update,
        shown("stream-a"),
        shown("stream-b"),
        OneRow::Start,
        OneRow::Remove,
    ];
    assert_eq!(rows, want);
    let (mut c, texts) = c.texts();
    let want = [
        "Amber Coast",
        "Steam",
        "6.0 GB",
        "Update waiting",
        "Play",
        "Update",
        "In these sandboxes",
        "stream-a",
        "stream-b",
        "Start with the session",
        "Off",
        "Remove",
        "Select",
        "Back",
    ];
    in_order(&texts, &want);
    press_row(&mut c, &OneRow::Update);
    c.until("the order", |_| a.sent("POST", ORDERS).len() == 1);
    let sent = a.sent("POST", ORDERS);
    assert_eq!(
        sent,
        [json!({"action": "update", "appid": 10, "sandbox": "stream-a"})]
    );
    // While the order is open there is nothing more to order.
    c.until("its state", |a| {
        !a.one_rows(one(a)).contains(&OneRow::Update)
    });
    assert!(!c.app.one_rows(one(&c.app)).contains(&OneRow::Remove));
    c.app.act(Action::Back);
    assert_eq!(on(&c.app).as_deref(), Some("Amber Coast"));
}

/// Out of a sandbox that shows every game: it gets the list of the others,
/// as the editor of the web UI writes it. The last game of a list stays.
#[test]
fn test_a_game_goes_into_a_sandbox_and_out_of_it() {
    covers!("F-STM-01");
    let a = pc("pc-a");
    let home = Home::new("");
    let mut c = opened(&[&a], &home, "Amber Coast");
    let (back, texts) = c.texts();
    c = back;
    let line = "Once a game is taken out of a sandbox that shows all of them, games installed later are added there by hand.";
    assert!(texts.iter().any(|t| t == line), "{texts:?}");
    for (times, apps) in [(1, json!([20])), (2, json!([20, 10]))] {
        press_row(&mut c, &shown("stream-a"));
        c.until("the change", |_| a.sent("PATCH", BOX_A).len() == times);
        assert_eq!(a.sent("PATCH", BOX_A)[times - 1], json!({ "apps": apps }));
        c.tick(3);
    }
    press_row(&mut c, &shown("stream-b"));
    c.tick(3);
    assert!(a.sent("PATCH", BOX_B).is_empty());
    let last = "The last game of a sandbox cannot be taken out of it.";
    assert_eq!(one(&c.app).note, last);
    let (_, texts) = c.texts();
    assert!(
        !texts.iter().any(|t| t == line),
        "none shows every game: {texts:?}"
    );
}

#[test]
fn test_a_session_starts_with_the_game_of_the_page() {
    covers!("F-STM-02");
    let a = pc("pc-a");
    let home = Home::new("");
    let mut c = opened(&[&a], &home, "Blue Racer");
    // One sandbox shows it: on and off again at once.
    for (times, want) in [(1, json!(20)), (2, json!(null))] {
        press_row(&mut c, &OneRow::Start);
        assert!(c.app.overlay.is_none());
        c.until("the change", |_| a.sent("PATCH", BOX_A).len() == times);
        assert_eq!(
            a.sent("PATCH", BOX_A)[times - 1],
            json!({ "autostart_app": want })
        );
        c.tick(3);
    }
    // With another game there it asks.
    press_row(&mut c, &OneRow::Start);
    c.until("the change", |_| a.sent("PATCH", BOX_A).len() == 3);
    c.tick(3);
    c.app.act(Action::Back);
    c.select("Amber Coast");
    c.app.act(Action::Extra);
    c.until("the sandboxes", |a| {
        a.one_rows(one(a)).contains(&OneRow::Start)
    });
    press_row(&mut c, &OneRow::Start);
    let (mut c, texts) = c.texts();
    let asked = [
        "Amber Coast",
        "The session of which sandbox starts with it?",
        "stream-a: in place of Blue Racer",
        "stream-b",
        "Cancel",
    ];
    in_order(&texts, &asked);
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    c.until("the change", |_| a.sent("PATCH", BOX_B).len() == 1);
    assert_eq!(a.sent("PATCH", BOX_B), [json!({"autostart_app": 10})]);
    c.tick(3);
    let (_, texts) = c.texts();
    in_order(&texts, &["Start with the session", "stream-b"]);
}

/// The saves in a prefix go only with the answer that names them.
#[test]
fn test_a_remove_asks_and_keeps_the_saves_unless_told() {
    covers!("F-STM-01");
    let a = pc("pc-a");
    a.change(|s| s.steam.accounts[0].1[0]["prefix"] = json!(true));
    let home = Home::new("");
    for (up, prefix) in [(0, None), (2, Some(false)), (1, Some(true))] {
        let before = a.sent("POST", ORDERS).len();
        let mut c = opened(&[&a], &home, "Amber Coast");
        press_row(&mut c, &OneRow::Remove);
        let (back, texts) = c.texts();
        c = back;
        let asked = [
            "Remove Amber Coast?",
            "6.0 GB get free.",
            "Files in the game's own folder go with it in every sandbox: mods, and the saves some games keep there.",
            "Other saves in the sandbox stay, unless they go with it. Steam Cloud keeps what it has.",
            "Remove",
            "Remove with the saves in stream-a",
            "Cancel",
        ];
        in_order(&texts, &asked);
        for _ in 0..up {
            c.app.act(Action::Move(Dir::Up));
        }
        c.app.act(Action::Confirm);
        let Some(prefix) = prefix else {
            c.tick(3);
            assert_eq!(a.sent("POST", ORDERS).len(), before, "Cancel has the focus");
            continue;
        };
        c.until("the order", |_| a.sent("POST", ORDERS).len() == before + 1);
        let mut want = json!({"action": "remove", "appid": 10, "sandbox": "stream-a"});
        if prefix {
            want["prefix"] = json!(true);
        }
        assert_eq!(a.sent("POST", ORDERS)[before], want);
        a.change(|s| s.steam.orders.clear());
    }
}

/// What lies in the HOME of a sandbox shows there alone; what the desktop's
/// Steam installed is that Steam's to update and remove.
#[test]
fn test_a_game_podstage_did_not_install_offers_less() {
    covers!("F-STM-01", "F-STM-02");
    let a = pc("pc-a");
    a.change(|s| {
        let games = &mut s.steam.accounts[0].1;
        games[0]["place"] = json!("desktop");
        games[0]["removable"] = json!(false);
        games[1]["place"] = json!("sandbox");
    });
    let home = Home::new("");
    let c = opened(&[&a], &home, "Amber Coast");
    let want = [
        OneRow::Play,
        shown("stream-a"),
        shown("stream-b"),
        OneRow::Start,
    ];
    assert_eq!(c.app.one_rows(one(&c.app)), want);
    let c = opened(&[&a], &home, "Blue Racer");
    let want = [OneRow::Play, OneRow::Start, OneRow::Remove];
    assert_eq!(c.app.one_rows(one(&c.app)), want);
    let (_, texts) = c.texts();
    let line = "It lies in stream-a and shows there alone.";
    assert!(texts.iter().any(|t| t == line), "{texts:?}");
}

/// A sandbox that writes the desktop's libraries takes the update of a game
/// there, never its end. The order names that sandbox, not the first one.
#[test]
fn test_a_game_of_the_desktop_is_updated_by_the_sandbox_that_may() {
    covers!("F-STM-01");
    let a = pc("pc-a");
    a.change(|s| {
        let game = &mut s.steam.accounts[0].1[0];
        game["place"] = json!("desktop");
        game["removable"] = json!(false);
        let mut may = game.clone();
        may["updatable"] = json!(true);
        s.steam.accounts.push(("stream-b", vec![may]));
    });
    let home = Home::new("");
    let mut c = opened(&[&a], &home, "Amber Coast");
    let rows = c.app.one_rows(one(&c.app));
    assert!(rows.contains(&OneRow::Update), "{rows:?}");
    assert!(!rows.contains(&OneRow::Remove), "{rows:?}");
    press_row(&mut c, &OneRow::Update);
    c.until("the order", |_| a.sent("POST", ORDERS).len() == 1);
    let want = json!({"action": "update", "appid": 10, "sandbox": "stream-b"});
    assert_eq!(a.sent("POST", ORDERS), [want]);
    c.until("the list", |a| {
        !a.one_rows(one(a)).contains(&OneRow::Update)
    });

    a.change(|s| s.steam.orders.clear());
    c.app.act(Action::Back);
    c.now += 60_000;
    c.tick(5);
    let (_, texts) = c.texts();
    assert!(texts.iter().any(|t| t == "Update all (1)"), "{texts:?}");
}

#[test]
fn test_the_page_is_asked_about_between_two_pcs_and_changes_one() {
    covers!("F-STM-01", "F-CLT-11");
    let (a, b) = (pc("pc-a"), pc("pc-b"));
    let home = Home::new("");
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("the hosts", |a| lines(a) == ["", ""]);
    c.app.act(Action::Extra);
    c.until("both", |a| {
        page(a).games.iter().all(|g| g.managed.len() == 2)
    });
    c.until("the games", |a| listed(a).len() == 2);
    c.select("Amber Coast");
    c.app.act(Action::Extra);
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &["Amber Coast", "On which PC?", "pc-a", "pc-b", "Cancel"],
    );
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    c.until("the sandboxes", |a| {
        a.one_rows(one(a)).contains(&OneRow::Start)
    });
    press_row(&mut c, &shown("stream-a"));
    c.until("the change", |_| b.sent("PATCH", BOX_A).len() == 1);
    assert!(a.sent("PATCH", "/api/v1").is_empty());
    let (_, texts) = c.texts();
    assert!(texts.iter().any(|t| t == "pc-b"), "{texts:?}");
    b.side.check_tokens();
}

/// Removed here or by somebody else: its page has nothing left to show.
#[test]
fn test_the_page_closes_when_its_game_is_gone() {
    covers!("F-STM-01");
    let a = pc("pc-a");
    let home = Home::new("");
    let mut c = opened(&[&a], &home, "Amber Coast");
    a.change(|s| {
        s.games.remove(0);
        s.steam.accounts[0].1[0] = owned(10, "Amber Coast", None);
    });
    c.now += 30_000;
    c.until("the list", |a| matches!(a.page, Page::Games(_)));
    assert_eq!(listed(&c.app), ["Blue Racer"]);
    c.app.act(Action::Press(Button::Y));
    assert_eq!(super::steam::rows(&c.app), ["Amber Coast"]);
}

/// An own game has no page: its editor is the web UI's.
#[test]
fn test_an_own_game_opens_no_page() {
    covers!("F-CLT-13");
    let a = pc("pc-a");
    a.change(|s| s.games.push(own("z", "Zebra", &["stream-a"])));
    let home = Home::new("");
    let mut c = opened(&[&a], &home, "Amber Coast");
    c.app.act(Action::Back);
    c.select("Zebra");
    c.app.act(Action::Extra);
    assert!(matches!(c.app.page, Page::Games(_)) && c.app.overlay.is_none());
    let (_, texts) = c.texts();
    assert!(!texts.contains(&"Manage".to_owned()), "{texts:?}");
}
