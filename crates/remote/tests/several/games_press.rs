//! What a press on a game does: the sandbox it opens, what the start
//! carries, and the question when there are several.

use super::*;

const STREAM: &str = "/api/v1/session/stream";
const CHECK_ROUTE: &str = "/api/v1/session/check";

/// The page of a session: its host's name and its sandbox.
fn session_page(app: &App) -> Option<(String, String)> {
    let Page::Session(page) = &app.page else {
        return None;
    };
    Some((app.pc_name(app.host()), page.sandbox.to_string()))
}

fn at(pc: &str, sandbox: &str) -> Option<(String, String)> {
    Some((pc.to_owned(), sandbox.to_owned()))
}

/// The labels of the question's buttons.
fn asked(c: Client) -> (Client, Vec<String>) {
    assert!(matches!(c.app.overlay, Some(Overlay::Places(_))));
    let (c, texts) = c.texts();
    let from = texts.iter().position(|t| t == "In which sandbox?");
    let from = from.expect("the question") + 1;
    let to = texts.iter().rposition(|t| t == "Select").expect("hints");
    let labels = texts[from..to].to_vec();
    (c, labels)
}

fn focus(app: &App) -> usize {
    match &app.overlay {
        Some(Overlay::Places(question)) => question.focus,
        _ => panic!("the question"),
    }
}

/// The stream of `sandbox` ended and its session runs on.
fn returned(app: &App, sandbox: &str) -> bool {
    let local = app.host().local.get(&sid(sandbox));
    local.is_some_and(|l| l.returned)
}

#[test]
fn test_a_game_of_one_sandbox_starts_there_with_the_game() {
    covers!("F-CLT-13", "F-CLT-06");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![own("m", "Moles", &["stream-a"])],
        ),
        Pc::new(
            "pc-b",
            &["stream-a", "stream-b"],
            vec![own("z", "Zebra", &["stream-b"])],
        ),
    );
    let home = Home::new(&ends("user"));
    let mut c = viewing(&[&a, &b], &home, &["Moles", "Zebra"]);
    c.select("Zebra");
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
    c.until("the end of the stream", |a| returned(a, "stream-b"));
    for route in [CHECK_ROUTE, START] {
        let body = b.side.host.last(route).body;
        assert_eq!(body["game"], "z", "{route}: {body}");
        assert_eq!(body["sandbox"], "stream-b");
        assert_eq!(a.count(route), 0);
    }
    assert_eq!(b.count(STREAM), 1);
    // The list shows again, on the game played last, whose PC is first now.
    assert_eq!(on(&c.app).as_deref(), Some("Zebra"));
    assert_eq!(names(&c.app), ["pc-b", "pc-a"]);
    // The next start from the sandbox's page is one of the sandbox alone.
    let state = c.app.host().state.clone().expect("state");
    let sandbox = &state.sandboxes[1];
    assert_eq!(
        screen_for(&state, sandbox, &Default::default(), false).0,
        Kind::Ready
    );
    c.app.act(Action::Back);
    assert!(matches!(c.app.page, Page::Tiles(_)));
    c.app.act(Action::Move(Dir::Right));
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
    c.app.act(Action::Confirm);
    c.until("the next start", |_| b.count(START) == 2);
    assert_eq!(b.side.host.last(START).body.get("game"), None);
    // One from the start page leaves the page it was started on.
    c.until("the end of the stream", |a| returned(a, "stream-b"));
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
}

#[test]
fn test_a_game_no_start_goes_into_is_named_on_the_page() {
    covers!("F-CLT-13", "F-CLT-05");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a", "stream-b"],
            vec![
                steam(10, "Blue Racer", &["stream-a"]),
                steam(20, "Red Tower", &["stream-b"]),
            ],
        ),
        Pc::new("pc-b", &["stream-b"], vec![]),
    );
    a.change(|s| {
        s.starting = true;
        s.sandboxes[1]["surface"] = json!("podstage");
    });
    let home = Home::new(&ends("user"));
    let mut c = viewing(&[&a, &b], &home, &["Blue Racer", "Red Tower"]);
    for (game, sandbox, line) in [
        ("Blue Racer", "stream-a", "Choose Blue Racer in Steam."),
        (
            "Red Tower",
            "stream-b",
            "Red Tower is a Steam game: set Surface to Big Picture to play it.",
        ),
    ] {
        c.select(game);
        c.app.act(Action::Confirm);
        c.until("the start", |a| {
            let local = a.host().local.get(&sid(sandbox));
            local.is_some_and(|l| l.status == Some(Status::Starting))
        });
        let body = a.side.host.last(START).body;
        assert_eq!(body.get("game"), None, "{body}");
        assert_eq!(body["sandbox"], sandbox);
        let (back, texts) = c.texts();
        in_order(&texts, &["Starting the session ...", line, "Cancel"]);
        c = back;
        // Without a start the page says nothing of the game.
        c.app.act(Action::Confirm);
        let (back, texts) = c.texts();
        assert!(!texts.contains(&line.to_owned()), "{texts:?}");
        c = back;
        c.app.act(Action::Back);
    }
}

#[test]
fn test_several_sandboxes_are_asked_about_the_pc_used_last_first() {
    covers!("F-CLT-13");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![steam(10, "Blue Racer", &["stream-a"])],
        ),
        Pc::new(
            "pc-b",
            &["stream-a", "stream-b"],
            vec![steam(10, "Blue Racer", &["stream-a", "stream-b"])],
        ),
    );
    let home = Home::new(&ends("user"));
    let mut c = viewing(&[&a, &b], &home, &["Blue Racer"]);
    let before = std::fs::read(home.dirs().state_file()).expect("client.json");
    // Cancel with either button leaves the list as it was.
    for back in [true, false] {
        c.app.act(Action::Confirm);
        let (back_c, labels) = asked(c);
        c = back_c;
        let want = [
            "stream-a on pc-a",
            "stream-a on pc-b",
            "stream-b on pc-b",
            "Cancel",
        ];
        assert_eq!(labels, want);
        assert_eq!(focus(&c.app), 0);
        if back {
            c.app.act(Action::Back);
        } else {
            for _ in 0..5 {
                c.app.act(Action::Move(Dir::Down));
            }
            c.app.act(Action::Confirm);
        }
        assert!(c.app.overlay.is_none());
        assert_eq!(on(&c.app).as_deref(), Some("Blue Racer"));
    }
    assert_eq!((a.count(CHECK_ROUTE), b.count(CHECK_ROUTE)), (0, 0));
    let after = std::fs::read(home.dirs().state_file()).expect("client.json");
    assert_eq!(before, after, "nothing is stored for the question");
    c.app.act(Action::Confirm);
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
    c.until("the end of the stream", |a| returned(a, "stream-b"));
    assert_eq!((a.count(START), b.count(START)), (0, 1));
    c.app.act(Action::Confirm);
    let (_, labels) = asked(c);
    let want = [
        "stream-a on pc-b",
        "stream-b on pc-b",
        "stream-a on pc-a",
        "Cancel",
    ];
    assert_eq!(labels, want);
}

/// A PC whose library is still on its way may hold the game too: the press
/// waits for it instead of starting on the PC that was quicker.
#[test]
fn test_a_press_waits_for_the_pcs_that_are_still_asked() {
    covers!("F-CLT-13");
    let game = |s| vec![steam(10, "Blue Racer", &[s])];
    let (a, b) = (
        Pc::new("pc-a", &["stream-a"], game("stream-a")),
        Pc::new("pc-b", &["stream-b"], game("stream-b")),
    );
    b.change(|s| s.lists = false);
    let home = Home::new(&ends("user"));
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("the hosts", |a| lines(a).iter().all(String::is_empty));
    c.open_games();
    c.until("the quicker one", |a| listed(a) == ["Blue Racer"]);
    c.until("the query", |_| b.count(LIBRARY) == 1);
    // What moves the focus takes it back.
    for input in [Action::Move(Dir::Down), Action::Move(Dir::Up)] {
        c.app.act(Action::Confirm);
        c.tick(5);
        let (back, texts) = c.texts();
        c = back;
        in_order(&texts, &["Blue Racer", "Reading the games ..."]);
        c.app.act(input);
        let (back, texts) = c.texts();
        c = back;
        assert!(!texts.contains(&"Reading the games ...".to_owned()));
    }
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    c.tick(5);
    assert!(matches!(c.app.page, Page::Games(_)) && c.app.overlay.is_none());
    b.change(|s| s.lists = true);
    c.until("the question", |a| a.overlay.is_some());
    let (_, labels) = asked(c);
    assert_eq!(labels, ["stream-a on pc-a", "stream-b on pc-b", "Cancel"]);
    assert_eq!((a.count(CHECK_ROUTE), b.count(CHECK_ROUTE)), (0, 0));
}

/// One that gives no list, or goes silent, holds no press up.
#[test]
fn test_a_press_goes_on_without_a_pc_that_does_not_answer() {
    covers!("F-CLT-13", "F-CLT-08");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![steam(10, "Blue Racer", &["stream-a"])],
        ),
        Pc::new("pc-b", &["stream-b"], vec![]),
    );
    b.change(|s| s.lists = false);
    let home = Home::new(&ends("user"));
    let mut c = Client::of(known(&[&a, &b], &home), &home);
    c.until("the hosts", |a| lines(a).iter().all(String::is_empty));
    c.open_games();
    c.until("the quicker one", |a| listed(a) == ["Blue Racer"]);
    c.until("the query", |_| b.count(LIBRARY) == 1);
    c.app.act(Action::Confirm);
    c.tick(5);
    assert!(matches!(c.app.page, Page::Games(_)));
    b.side.set(SILENT);
    c.now += 2_000;
    c.until("the start", |a| matches!(a.page, Page::Session(_)));
    assert_eq!(session_page(&c.app), at("pc-a", "stream-a"));
    c.until("the end of the stream", |a| returned(a, "stream-a"));
    b.change(|s| s.lists = true);
    b.side.set(ANSWERS);
}

#[test]
fn test_the_question_says_that_saves_stay_when_it_is_between_pcs() {
    covers!("F-CLT-13");
    let both = ["stream-a", "stream-b"];
    let (a, b) = (
        Pc::new(
            "pc-a",
            &both,
            vec![
                steam(10, "Blue Racer", &both),
                steam(20, "Red Tower", &["stream-a"]),
            ],
        ),
        Pc::new("pc-b", &both, vec![steam(20, "Red Tower", &["stream-a"])]),
    );
    let home = Home::new("");
    let mut c = viewing(&[&a, &b], &home, &["Blue Racer", "Red Tower"]);
    for (game, said) in [("Blue Racer", false), ("Red Tower", true)] {
        c.select(game);
        c.app.act(Action::Confirm);
        assert!(matches!(c.app.overlay, Some(Overlay::Places(_))));
        let (there, texts) = c.texts();
        c = there;
        let line = "Saves stay on each PC; only Steam Cloud syncs them.";
        assert_eq!(texts.iter().any(|t| t == line), said, "{game}: {texts:?}");
        c.app.act(Action::Back);
    }
}

#[test]
fn test_a_question_longer_than_the_screen_scrolls() {
    covers!("F-CLT-13");
    let all = [
        "stream-a", "stream-b", "stream-c", "stream-d", "stream-e", "stream-f",
    ];
    let game = || vec![steam(10, "Blue Racer", &all)];
    let (a, b) = (Pc::new("pc-a", &all, game()), Pc::new("pc-b", &all, game()));
    let home = Home::new("");
    let mut c = viewing(&[&a, &b], &home, &["Blue Racer"]);
    c.app.act(Action::Confirm);
    let (mut c, labels) = asked(c);
    assert_eq!(labels.len(), 7);
    assert_eq!(labels[0], "stream-a on pc-a");
    for _ in 0..12 {
        c.app.act(Action::Move(Dir::Down));
    }
    let (c, labels) = asked(c);
    assert_eq!(labels.len(), 7);
    assert_eq!(labels[5..], ["stream-f on pc-b", "Cancel"]);
    assert_eq!(focus(&c.app), 12);
}

#[test]
fn test_a_game_in_no_sandbox_starts_nothing_and_says_what_to_do() {
    covers!("F-CLT-13");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![own("m", "Moles", &["stream-a"])],
        ),
        Pc::new("pc-b", &["stream-b"], vec![own("z", "Zebra", &[])]),
    );
    let home = Home::new("");
    let mut c = viewing(&[&a, &b], &home, &["Moles", "Zebra"]);
    c.select("Zebra");
    c.app.act(Action::Confirm);
    c.tick(5);
    assert_eq!(on(&c.app).as_deref(), Some("Zebra"));
    let line = "In no sandbox on pc-b yet. Add it to one there, in podstage's web UI.";
    let (mut c, texts) = c.texts();
    in_order(&texts, &["Zebra", line]);
    let asked = |pc: &Pc| pc.side.host.requests();
    let calls = asked(&a).into_iter().chain(asked(&b));
    let mut calls = calls.filter(|r| r.path.contains("/session/"));
    assert!(calls.next().is_none());
    // It goes with the focus, and once the host gives it a sandbox.
    c.app.act(Action::Move(Dir::Up));
    let (mut c, texts) = c.texts();
    assert!(!texts.contains(&line.to_owned()), "{texts:?}");
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    b.change(|s| s.games = vec![own("z", "Zebra", &["stream-b"])]);
    c.now += 30_000;
    c.until("its sandbox", |a| {
        page(a).games.iter().all(|g| !g.places.is_empty())
    });
    let (mut c, texts) = c.texts();
    assert!(!texts.contains(&line.to_owned()), "{texts:?}");
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
}

#[test]
fn test_a_running_session_is_connected_to_as_it_is() {
    covers!("F-CLT-13", "F-CLT-06");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![own("m", "Moles", &["stream-a"])],
        ),
        Pc::new(
            "pc-b",
            &["stream-b"],
            vec![steam(10, "Blue Racer", &["stream-b"])],
        ),
    );
    a.change(|s| s.running = vec!["stream-a"]);
    b.change(|s| s.running = vec!["stream-b"]);
    let home = Home::new(&ends("user"));
    let mut c = viewing(&[&a, &b], &home, &["Blue Racer", "Moles"]);
    for (pc, game, sandbox) in [(&b, "Blue Racer", "stream-b"), (&a, "Moles", "stream-a")] {
        c.select(game);
        c.app.act(Action::Confirm);
        let (back, texts) = c.texts();
        assert!(!texts.iter().any(|t| t.contains(game)), "{texts:?}");
        c = back;
        c.until("the end of the stream", |a| returned(a, sandbox));
        assert_eq!((pc.count(START), pc.count(STREAM)), (0, 1));
    }
}

/// What blocks a start is on the sandbox's page; nothing is started past it.
#[test]
fn test_a_blocked_sandbox_opens_its_page() {
    covers!("F-CLT-13", "F-CLT-05");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![own("m", "Moles", &["stream-a"])],
        ),
        Pc::new("pc-b", &[], vec![]),
    );
    a.change(|s| {
        s.sandboxes[0]["blockers"] = json!([{"code": "no_login", "detail": "", "answers": []}]);
    });
    let home = Home::new("");
    let mut c = viewing(&[&a, &b], &home, &["Moles"]);
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-a", "stream-a"));
    c.tick(5);
    let (_, texts) = c.texts();
    in_order(&texts, &["stream-a", "blocked", "Steam login"]);
    assert_eq!((a.count(CHECK_ROUTE), a.count(START)), (0, 0));
}

/// A place whose host goes while the question is open takes no press, and
/// one meant for it starts nothing.
#[test]
fn test_a_host_that_goes_under_the_question_is_not_started_on() {
    covers!("F-CLT-13", "F-CLT-08");
    let game = |s| vec![steam(10, "Blue Racer", &[s])];
    let (a, b) = (
        Pc::new("pc-a", &["stream-a"], game("stream-a")),
        Pc::new("pc-b", &["stream-b"], game("stream-b")),
    );
    let home = Home::new(&ends("user"));
    let mut c = viewing(&[&a, &b], &home, &["Blue Racer"]);
    c.app.act(Action::Confirm);
    assert_eq!(focus(&c.app), 0);
    a.side.set(SILENT);
    c.now += 2_000;
    c.until("the silence", |a| lines(a)[0] == "Not reachable");
    let (mut c, labels) = asked(c);
    let same = ["stream-a on pc-a", "stream-b on pc-b", "Cancel"];
    assert_eq!(labels, same, "nothing moves under the thumb");
    assert_eq!(focus(&c.app), 2, "on Cancel");
    c.app.act(Action::Confirm);
    assert!(c.app.overlay.is_none());
    assert_eq!(b.count(CHECK_ROUTE), 0);
    // Only one is left: no question.
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
    c.app.act(Action::Back);
    // The other way round, past the one that is gone.
    a.side.set(ANSWERS);
    c.now += 8_000;
    c.until("the host is back", |a| page(a).games[0].places.len() == 2);
    c.app.act(Action::Confirm);
    a.side.set(SILENT);
    c.now += 2_000;
    c.until("the silence", |a| {
        lines(a).contains(&"Not reachable".to_owned())
    });
    for _ in 0..3 {
        c.app.act(Action::Move(Dir::Up));
    }
    c.app.act(Action::Confirm);
    assert_eq!(session_page(&c.app), at("pc-b", "stream-b"));
    a.side.set(ANSWERS);
}

/// The sandbox lost the game since the list was read: the host refuses, and
/// the next try is one of the sandbox alone.
#[test]
fn test_a_start_refused_for_its_game_is_tried_again_without() {
    covers!("F-CLT-13");
    let side = Side::with("pc-a", &[], |r| match r.path.as_str() {
        LIBRARY => Some(ok(json!({"games": [own("m", "Moles", &["stream-a"])]}))),
        "/api/v1/state" => {
            let mut state = state(vec![], vec![sandbox("stream-a", true, json!([]))]);
            state["host"]["library"] = json!(true);
            Some(ok(state))
        }
        CHECK_ROUTE if r.body.get("game").is_some() => {
            Some(refuse(422, "invalid", json!({"field": "game"})))
        }
        _ => None,
    });
    let other = Side::new("pc-b", &["stream-b"]);
    let home = Home::new(&ends("user"));
    let mut c = client(&[&side, &other], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.open_games();
    c.until("the games", |a| listed(a) == ["Moles"]);
    c.app.act(Action::Confirm);
    c.until("the end of the try", |a| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .is_some_and(|l| l.failed)
    });
    let (mut c, texts) = c.texts();
    in_order(
        &texts,
        &["The host refused: refused by the test", "Try again"],
    );
    assert_eq!(side.host.count(START), 0);
    c.app.act(Action::Confirm);
    c.until("the end of the stream", |a| returned(a, "stream-a"));
    assert_eq!(side.host.last(START).body.get("game"), None);
}

/// Another failure keeps the game for "Try again".
#[test]
fn test_a_failed_start_is_tried_again_with_its_game() {
    covers!("F-CLT-13");
    let (a, b) = (
        Pc::new(
            "pc-a",
            &["stream-a"],
            vec![own("m", "Moles", &["stream-a"])],
        ),
        Pc::new("pc-b", &["stream-b"], vec![]),
    );
    let home = Home::new("echo '{\"event\":\"error\"}'\nexit 3\n");
    let mut c = viewing(&[&a, &b], &home, &["Moles"]);
    c.app.act(Action::Confirm);
    let failed = |a: &App| {
        a.host()
            .local
            .get(&sid("stream-a"))
            .is_some_and(|l| l.failed)
    };
    c.until("the failure", failed);
    c.app.act(Action::Confirm);
    c.until("the next try", |_| a.count(START) == 2);
    assert_eq!(a.side.host.last(START).body["game"], "m");
}
