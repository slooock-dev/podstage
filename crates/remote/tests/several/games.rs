//! The view of all hosts' games: what it lists and asks, and what a press
//! on a game starts where.

use std::time::Instant;

use podstage_client::Fingerprint;
use podstage_remote::screens::{Kind, screen_for};
use podstage_sdlui::input::Raw;
use podstage_testkit::tls::Identity;

use super::stock::*;
use super::*;

#[path = "games_press.rs"]
mod press;

#[test]
fn test_every_game_is_listed_once_with_its_pcs() {
    covers!("F-CLT-13");
    let mut waiting = steam(10, "Blue Racer", &["stream-b"]);
    waiting["update"] = json!("waiting");
    let mut running = steam(20, "red tower", &["stream-b"]);
    running["update"] = json!("running");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![
                steam(10, "Blue Racer", &["stream-a"]),
                own("puzzle", "Puzzle Box", &["stream-a"]),
            ],
        ),
        Pc::new(
            "pc-b",
            &["stream-b"],
            vec![waiting, own("other", "Quiet Hills", &[]), running],
        ),
    );
    let home = Home::new("");
    let all = ["Blue Racer", "Puzzle Box", "Quiet Hills", "red tower"];
    let c = viewing(&[&a, &b], &home, &all);
    assert_eq!(on(&c.app).as_deref(), Some("Blue Racer"));
    let (c, page) = c.texts();
    let want = [
        "Games",
        "Sandboxes",
        "Blue Racer",
        "Steam  \u{b7}  pc-a, pc-b",
        "pc-b: Update waiting",
        "Puzzle Box",
        "Own  \u{b7}  pc-a",
        "Quiet Hills",
        "Own  \u{b7}  pc-b",
        "In no sandbox",
        "red tower",
        "Steam  \u{b7}  pc-b",
        "Update running",
        "Play",
        "Back",
    ];
    assert_eq!(page, want);
    a.side.check_tokens();
    b.side.check_tokens();
    drop(c);
}

/// The button from the second host on, the query while the view is open:
/// at once, then every half minute.
#[test]
fn test_one_host_has_no_view_and_is_never_asked() {
    covers!("F-CLT-13", "F-CLT-04");
    let game = || vec![steam(10, "Blue Racer", &["stream-a"])];
    let a = Pc::new("pc-a", &["stream-a"], game());
    let home = Home::new("");
    let mut c = Client::of(known(&[&a], &home), &home);
    c.until("the host", |a| !a.shown().is_empty());
    let (mut c, texts) = c.texts();
    assert!(!texts.contains(&"Games".to_owned()), "{texts:?}");
    // Over the tiles is the Menu button alone.
    c.app.act(Action::Move(Dir::Up));
    c.app.act(Action::Move(Dir::Left));
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.overlay, Some(Overlay::Menu(_))));
    c.app.act(Action::Back);
    for _ in 0..40 {
        c.now += 1000;
        c.tick(1);
    }
    assert_eq!(a.count(LIBRARY), 0);

    let b = Pc::new("pc-b", &["stream-b"], game());
    let home = Home::new("");
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    let asked = |n: usize| (a.count(LIBRARY), b.count(LIBRARY)) == (n, n);
    c.now += 40_000;
    c.tick(10);
    assert!(asked(0), "the start page asks for no library");
    let (mut c, texts) = c.texts();
    in_order(&texts, &["Menu", "Games", "pc-a"]);
    c.open_games();
    c.until("the first query", |_| asked(1));
    c.now += 27_000;
    c.tick(10);
    assert!(asked(1), "within half a minute");
    c.now += 3_000;
    c.until("the second query", |_| asked(2));
    c.app.act(Action::Back);
    assert!(matches!(c.app.page, Page::Tiles(_)));
    c.now += 60_000;
    c.tick(10);
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Session(_)));
    c.now += 60_000;
    c.tick(10);
    assert!(asked(2), "no other page asks");
}

#[test]
fn test_a_pc_whose_games_are_missing_is_named_and_the_others_show() {
    covers!("F-CLT-13", "F-CLT-08", "F-CLT-12");
    let pc = |name: &'static str| {
        let game = own("game", &format!("Game of {name}"), &["stream-a"]);
        Pc::new(name, &["stream-a"], vec![game])
    };
    let (a, silent, old) = (pc("pc-a"), pc("pc-b"), pc("pc-c"));
    let (other, slow) = (pc("pc-d"), pc("pc-e"));
    silent.side.set(SILENT);
    old.change(|s| s.query = false);
    other.side.host.show(Some(&Arc::new(Identity::new())));
    slow.side.set(HANGS);
    let home = Home::new("");
    let mut state = known(&[&a, &silent, &old, &other, &slow], &home);
    state.hosts[2].cert = Some(Fingerprint::of(b"another"));
    let mut c = Client::of(state, &home);
    c.until("the first host", |a| !a.shown().is_empty());
    c.open_games();
    c.until("its games", |a| listed(a) == ["Game of pc-a"]);
    let told = [
        "",
        "Not reachable",
        "",
        "This PC identifies itself differently than before.",
        "Connecting ...",
    ];
    c.until("the others' lines", |a| lines(a) == told);
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &[
            "pc-b: Not reachable",
            "pc-c: podstage there is too old for this view.",
            "pc-d: This PC identifies itself differently than before.",
            "pc-e: Connecting ...",
            "Game of pc-a",
        ],
    );
    let asked = [&silent, &old, &other].map(|pc| pc.count(LIBRARY));
    assert_eq!(asked, [0, 0, 0]);
    // The one that comes back is asked at once.
    slow.side.set(ANSWERS);
    silent.side.set(ANSWERS);
    c.now += 8_000;
    let all = ["Game of pc-a", "Game of pc-b", "Game of pc-e"];
    c.until("the games of both", |a| listed(a) == all);
    // The one that goes takes its games along.
    a.side.set(SILENT);
    c.now += 2_000;
    c.until("its games are gone", |a| listed(a) == all[1..]);
    a.side.set(ANSWERS);
}

/// A library that does not come is no silent host: its sandboxes stay.
#[test]
fn test_a_refused_library_is_told_and_costs_nothing_else() {
    covers!("F-CLT-13");
    let game = own("game", "Puzzle Box", &["stream-a"]);
    let a = Pc::new("pc-a", &["stream-a"], vec![game]);
    let b = Side::with("pc-b", &["stream-b"], |r| match r.path.as_str() {
        LIBRARY => Some(dropped()),
        "/api/v1/state" => {
            let mut state = state(vec![], vec![sandbox("stream-b", true, json!([]))]);
            state["host"]["library"] = json!(true);
            Some(ok(state))
        }
        _ => None,
    });
    let home = Home::new("");
    let mut c = client(&[&a.side, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.open_games();
    c.until("the games", |a| listed(a) == ["Puzzle Box"]);
    c.until("the refusal", |a| {
        !a.pcs().iter().any(|pc| a.reads_games(pc))
    });
    assert_eq!(b.host.count(LIBRARY), 1);
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &["pc-b: Its games could not be read.", "Puzzle Box"],
    );
    assert_eq!(lines(&c.app), ["", ""]);
    c.app.act(Action::Back);
    let (_, texts) = c.texts();
    in_order(&texts, &["pc-b", "stream-b"]);
}

/// The library of a host that was removed meanwhile is dropped.
#[test]
fn test_the_answer_of_a_removed_host_is_dropped() {
    covers!("F-CLT-13", "F-CLT-11");
    let pc = |name: &'static str| {
        let game = own("game", &format!("Game of {name}"), &["stream-a"]);
        Pc::new(name, &["stream-a"], vec![game])
    };
    let (a, b, gone) = (pc("pc-a"), pc("pc-b"), pc("pc-c"));
    gone.change(|s| s.lists = false);
    let home = Home::new("");
    let both = ["Game of pc-a", "Game of pc-b"];
    let mut c = viewing(&[&a, &b, &gone], &home, &both);
    c.until("the query", |_| gone.count(LIBRARY) == 1);
    c.app.act(Action::Back);
    c.pick(Pick::Pcs);
    c.press_pc(PcRow::Known(c.app.pcs()[2].key));
    press(&mut c.app, 0);
    assert_eq!(names(&c.app), ["pc-a", "pc-b"]);
    c.app.act(Action::Back);
    c.open_games();
    gone.change(|s| s.lists = true);
    c.tick(20);
    assert_eq!(listed(&c.app), both);
}

/// The answers come one after the other: at first the list begins at its
/// top, later the focus stays with its game, also over a silence of its
/// host.
#[test]
fn test_the_focus_stays_on_its_game() {
    covers!("F-CLT-13");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![own("z", "Zebra", &["stream-a"])],
        ),
        Pc::new(
            "pc-b",
            &["stream-b"],
            vec![own("m", "Moles", &["stream-b"])],
        ),
    );
    b.change(|s| s.lists = false);
    let home = Home::new("");
    let mut c = viewing(&[&a, &b], &home, &["Zebra"]);
    b.change(|s| s.lists = true);
    until("the second answer", || {
        c.app.tick(c.now);
        listed(&c.app).len() == 2
    });
    assert_eq!(on(&c.app).as_deref(), Some("Moles"), "the top at first");
    c.now += 1_000;
    a.change(|s| s.games.push(own("a", "Ants", &["stream-a"])));
    c.now += 30_000;
    c.until("the third game", |a| listed(a).len() == 3);
    assert_eq!(on(&c.app).as_deref(), Some("Moles"), "then its game");
    c.select("Ants");
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Move(Dir::Down));
    assert_eq!(on(&c.app).as_deref(), Some("Zebra"));
    a.side.set(SILENT);
    c.now += 2_000;
    c.until("the silence", |a| listed(a) == ["Moles"]);
    assert_eq!(on(&c.app).as_deref(), Some("Moles"));
    a.side.set(ANSWERS);
    c.now += 8_000;
    c.until("the host is back", |a| listed(a).len() == 3);
    assert_eq!(on(&c.app).as_deref(), Some("Zebra"));
}

/// A device that only plays reads what the hosts cut for it, and the line of
/// one that has nothing for it.
#[test]
fn test_a_device_that_only_plays_sees_what_the_host_sends() {
    covers!("F-CLT-13");
    let game = own("game", "Puzzle Box", &["stream-a"]);
    let a = Pc::new("pc-a", &["stream-a"], vec![game]);
    let b = Pc::new("pc-b", &[], vec![]);
    for pc in [&a, &b] {
        pc.change(|s| s.right = "play");
    }
    let home = Home::new("");
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("both hosts", |a| {
        a.pcs().iter().all(|pc| pc.state.is_some())
    });
    c.open_games();
    c.until("the games", |a| listed(a) == ["Puzzle Box"]);
    let (_, texts) = c.texts();
    let none = "pc-b: No sandbox for this device yet. Create or open one for it on the host, or let it manage there.";
    let want = [
        "Games",
        "Sandboxes",
        none,
        "Puzzle Box",
        "Own  \u{b7}  pc-a",
        "Play",
        "Back",
    ];
    assert_eq!(texts, want);
}

/// A press on a row while an answer puts another game in its place.
#[test]
fn test_a_click_across_an_answer_plays_the_pressed_game() {
    covers!("F-CLT-13");
    let (a, b) = (
        Pc::new("pc-a", &["stream-a"], vec![own("m", "Moles", &[])]),
        Pc::new("pc-b", &["stream-b"], vec![]),
    );
    let home = Home::new("");
    let c = viewing(&[&a, &b], &home, &["Moles"]);
    let app = Rc::new(RefCell::new(c.app));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let mut now = c.now;
    router.frame(1280.0, now);
    // On the first row, below the header.
    let (x, y) = (400.0, 140.0);
    router.input(Raw::PointerDown { x, y }, now);
    a.change(|s| s.games.push(own("a", "Ants", &["stream-a"])));
    now += 30_000;
    until("the other game", || {
        now += 100;
        app.borrow_mut().tick(now);
        listed(&app.borrow()) == ["Ants", "Moles"]
    });
    router.input(Raw::PointerUp { x, y }, now);
    let app = app.borrow();
    assert_eq!(on(&app).as_deref(), Some("Moles"));
}

/// What the view costs with 3 hosts of 500 games each; `--nocapture` shows
/// it.
#[test]
fn test_only_the_visible_rows_of_a_long_list_are_drawn() {
    covers!("F-CLT-13");
    let many = |name: &'static str, from: u32| {
        // 400 games of its own and 100 every host has.
        let ids = (0..100).chain(from..from + 400);
        let games = ids.map(|i| steam(i, &format!("Example Game {i:04}"), &["stream-a"]));
        Pc::new(name, &["stream-a"], games.collect())
    };
    let pcs = [many("pc-a", 1000), many("pc-b", 2000), many("pc-c", 3000)];
    let home = Home::new("");
    let mut c = Client::of(known(&[&pcs[0], &pcs[1], &pcs[2]], &home), &home);
    c.until("the hosts", |a| lines(a).iter().all(String::is_empty));
    c.open_games();
    let mut slowest = std::time::Duration::ZERO;
    until("every game", || {
        c.now += 10;
        let start = Instant::now();
        c.app.tick(c.now);
        slowest = slowest.max(start.elapsed());
        listed(&c.app).len() == 1300
    });
    let app = Rc::new(RefCell::new(c.app));
    let mut router = Router::new(Box::new(Shell::new(app.clone())));
    let mut drawn = Vec::new();
    for _ in 0..50 {
        let start = Instant::now();
        let frame = router.frame(1280.0, c.now);
        drawn.push(start.elapsed());
        let rows = frame.texts().into_iter();
        assert_eq!(rows.filter(|t| t.starts_with("Example")).count(), 8);
        drop(frame);
        app.borrow_mut().act(Action::Move(Dir::Down));
    }
    drawn.sort();
    println!(
        "1300 games of 3 hosts: slowest tick with a merge {slowest:?}, a frame {:?} (median of 50)",
        drawn[25]
    );
    for _ in 0..1300 {
        app.borrow_mut().act(Action::Move(Dir::Down));
    }
    assert_eq!(on(&app.borrow()).as_deref(), Some("Example Game 3399"));
    let frame = router.frame(1280.0, c.now);
    assert!(frame.texts().contains(&"Example Game 3399"));
}

/// Left and Right go by the rows on the screen, for a list of hundreds.
#[test]
fn test_left_and_right_move_by_the_rows_shown() {
    covers!("F-CLT-13");
    let games = (0..30).map(|i| steam(i, &format!("Game {i:02}"), &["stream-a"]));
    let (a, b) = (
        Pc::new("pc-a", &["stream-a"], games.collect()),
        Pc::new("pc-b", &["stream-b"], vec![]),
    );
    let home = Home::new("");
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("the hosts", |a| lines(a).iter().all(String::is_empty));
    c.open_games();
    c.until("the games", |a| listed(a).len() == 30);
    let (mut c, texts) = c.texts();
    let shown = texts.iter().filter(|t| t.starts_with("Game ")).count();
    assert_eq!(shown, 8);
    let mut go = |dir, game: &str| {
        c.app.act(Action::Move(dir));
        assert_eq!(on(&c.app).as_deref(), Some(game), "{dir:?}");
    };
    go(Dir::Right, "Game 08");
    go(Dir::Down, "Game 09");
    for game in ["Game 17", "Game 25", "Game 29", "Game 29"] {
        go(Dir::Right, game);
    }
    // The ends stop it: the header's button is Up's alone.
    for game in ["Game 21", "Game 13", "Game 05", "Game 00", "Game 00"] {
        go(Dir::Left, game);
    }
    c.app.act(Action::Move(Dir::Up));
    assert_eq!(on(&c.app), None);
    for dir in [Dir::Left, Dir::Right] {
        c.app.act(Action::Move(dir));
        assert_eq!(on(&c.app), None, "{dir:?}");
    }
    c.app.act(Action::Move(Dir::Down));
    assert_eq!(on(&c.app).as_deref(), Some("Game 00"));
}
