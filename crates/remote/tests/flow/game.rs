//! The game of a connect: with the start, into a running session, and how a
//! session started for it ends.

use super::*;

const STREAM: &str = "/api/v1/session/stream";

/// What the running session shows.
#[derive(Clone)]
struct Shown {
    game: Value,
    surface: &'static str,
    /// The host takes the game with a ticket.
    takes: bool,
}

fn shown(game: Value) -> Shown {
    Shown {
        game,
        surface: "bigpicture",
        takes: true,
    }
}

fn host(running: bool, shown: Shown) -> FakeHost {
    let (answers, up) = (plain(running), AtomicBool::new(running));
    FakeHost::start(move |r: &Req| {
        if r.path == "/api/v1/session/start" {
            up.store(true, Ordering::Relaxed);
        }
        if r.path != "/api/v1/state" {
            return answers(r);
        }
        let mut entry = session("stream-a");
        entry["game"] = shown.game.clone();
        entry["surface"] = json!(shown.surface);
        let sessions = match up.load(Ordering::Relaxed) {
            true => vec![entry],
            false => vec![],
        };
        let mut state = state(sessions, vec![sandbox("stream-a", true, json!([]))]);
        state["host"]["stream_game"] = json!(shown.takes);
        ok(state)
    })
}

fn into_game(game: &str) -> Request {
    Request {
        game: Some(game.to_owned()),
        ..request(false)
    }
}

fn asks(host: &FakeHost) -> Option<String> {
    let body = host.last(STREAM).body;
    body.get("game").map(|g| g.as_str().unwrap().to_owned())
}

/// A running session gets the game with the ticket, a host that does not
/// take it there is asked as before.
#[test]
fn test_a_running_session_gets_the_game_with_the_ticket() {
    covers!("F-SES-13");
    let play = |takes| {
        let host = host(
            true,
            Shown {
                takes,
                ..shown(Value::Null)
            },
        );
        let (home, mut ui) = (Home::new(&ends("user")), Script::default());
        let end = connect(&host, &home, &into_game("steam:1234"), &mut ui);
        assert_eq!(end, Outcome::Returned);
        assert_eq!(ui.seen, [Status::Connecting, Status::Streaming]);
        asks(&host)
    };
    assert_eq!(play(true).as_deref(), Some("steam:1234"));
    assert_eq!(play(false), None, "an older host");
}

/// A session started for the game has it from its start: the ticket names
/// none.
#[test]
fn test_a_start_carries_the_game_and_its_ticket_does_not() {
    covers!("F-SES-13");
    let host = host(false, shown(Value::Null));
    let (home, mut ui) = (Home::new(&ends("user")), Script::default());
    connect(&host, &home, &into_game("steam:1234"), &mut ui);
    let start = host.last("/api/v1/session/start").body;
    assert_eq!(start["game"], "steam:1234");
    assert_eq!(asks(&host), None);
}

/// Another game keeps the session: it is named, and nothing is asked. The
/// chosen one is joined without a word.
#[test]
fn test_a_running_game_is_named_unless_it_is_the_chosen_one() {
    covers!("F-SES-13");
    let steam = json!({"name": "Game A", "appid": 999, "game": null});
    let own = json!({"name": "Game B", "appid": 2_147_483_649u32, "game": "game-b"});
    for (running, chosen, named) in [
        (&steam, "steam:1234", Some("Game A")),
        (&steam, "steam:999", None),
        (&own, "game-c", Some("Game B")),
        (&own, "game-b", None),
    ] {
        let host = host(true, shown(running.clone()));
        let (home, mut ui) = (Home::new(&ends("user")), Script::default());
        connect(&host, &home, &into_game(chosen), &mut ui);
        let said: Vec<&Status> = ui
            .seen
            .iter()
            .filter(|s| matches!(s, Status::OtherGame(_)))
            .collect();
        let want = named.map(|n| Status::OtherGame(n.to_owned()));
        assert_eq!(said, want.iter().collect::<Vec<_>>(), "{chosen}");
        if let Some(name) = named {
            assert_eq!(asks(&host), None, "{chosen}");
            let text = status_text("en", &into_game(chosen).sandbox, said[0]).0;
            assert_eq!(text, format!("{name} is running."));
        }
    }
}

/// The session a start went into the game with ends with the game: back to
/// the list without an error. Every other end by the host is said.
#[test]
fn test_the_end_of_the_game_it_was_started_for_is_no_error() {
    covers!("F-SES-13");
    let end = |running, game: Option<&str>, surface, takes| {
        let host = host(
            running,
            Shown {
                surface,
                takes,
                ..shown(Value::Null)
            },
        );
        let req = Request {
            game: game.map(str::to_owned),
            ..request(false)
        };
        let (home, mut ui) = (Home::new(&ends("host")), Script::default());
        let end = connect(&host, &home, &req, &mut ui);
        (end, ui.seen.contains(&Status::SessionEnded))
    };
    let game = Some("steam:1234");
    assert_eq!(
        end(false, game, "bigpicture", true),
        (Outcome::Stopped, false)
    );
    for other in [
        end(true, game, "bigpicture", true),
        end(false, None, "bigpicture", true),
        end(false, game, "podstage", true),
        end(false, game, "bigpicture", false),
    ] {
        assert_eq!(other, (Outcome::Ended, true));
    }
}
