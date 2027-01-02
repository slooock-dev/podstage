//! A start that names a game (`StartRequest.game`).

use std::fs;

use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_proto::Code;
use podstage_testkit::covers;

use super::scene::*;
use super::start::native;

/// Two own games, `example-game` hidden in stream-b.
fn two_games(s: &Scene, a: &str) {
    let root = s.root();
    let games = format!(
        "{}{}",
        native(&root, "example-game", "Example Game", "example"),
        native(&root, "demo-racer", "Demo Racer", "racer")
    );
    s.config_with(a, "hidden_games = [\"example-game\"]", &games);
}

fn with_game(name: &str, game: &str) -> podstage_proto::api::StartRequest {
    let mut req = req(name);
    req.game = Some(game.to_owned());
    req
}

#[test]
fn test_start_with_a_game_runs_it_once_and_keeps_the_autostart() {
    covers!("F-SES-12");
    let s = scene(54800);
    two_games(&s, "autostart_game = \"demo-racer\"");
    s.runs();
    let config = s.ctx.paths.config_file();
    let before = fs::read_to_string(&config).unwrap();
    s.start_req(&with_game("stream-a", "example-game"), &Lines::default())
        .unwrap();
    assert_eq!(s.games_json("stream-a")["autostart"], "example-game");
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
    // A running session is not restarted for another game.
    let e = play::start_gate(&s.ctx, Caller::Local, with_game("stream-a", "demo-racer"));
    assert_eq!(e.unwrap_err().code, Code::Blocked);
}

/// Without the key, and with a Steam game, the start is as before.
#[test]
fn test_start_without_an_own_game_keeps_the_autostart() {
    covers!("F-SES-12");
    let s = scene(55200);
    two_games(&s, "autostart_game = \"demo-racer\"");
    s.runs();
    s.start("stream-a").unwrap();
    assert_eq!(s.games_json("stream-a")["autostart"], "demo-racer");
}

#[test]
fn test_start_refuses_a_game_the_sandbox_does_not_contain() {
    covers!("F-SES-12");
    let s = scene(55600);
    two_games(&s, "");
    s.runs();
    for game in ["example-game", "no-such-game", "steam:1001", ""] {
        let req = with_game("stream-b", game);
        for e in [
            play::start_request(&s.ctx, &Caller::Local, &req).unwrap_err(),
            play::start_check(&s.ctx, Caller::Local, req.clone()).unwrap_err(),
            s.start_req(&req, &Lines::default()).unwrap_err(),
        ] {
            assert_eq!(e.code, Code::Invalid, "{game}: {e}");
            assert!(e.extra["fields"]["game"].is_string(), "{game}: {e}");
        }
    }
    assert!(s.record("stream-b").is_none());
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));
}
