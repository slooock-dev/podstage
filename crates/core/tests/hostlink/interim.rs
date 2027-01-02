//! The host's part of the interim sync (F-SAV-05): which vaults it hands to
//! the session's engine, and that nothing runs for a session without a game
//! that left a process behind.

use std::fs;
use std::path::PathBuf;

use podstage_core::saves::reconcile::SESSION_BIN;
use podstage_core::session::interim;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;
use podstage_testkit::fake_run::failed;
use serde_json::{Value, json};

use super::scene::*;
use super::start::calls_of;

const GAMES: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
host_lock = "racer\\.sh --online"
[[game.saves]]
host = "~/.local/share/demo-racer"

[[game]]
id = "example-game"
name = "Example Game"
kind = "native"
target = "/srv/games/example/start.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/.local/share/example-game"
"#;

const KEPT: [&str; 2] = ["demo-racer", "example-game"];

/// stream-a runs in container 1 and kept both games.
fn running(base: u16) -> Scene {
    let s = scene(base);
    s.config_with("", "", GAMES);
    s.running("stream-a", &container_id(1));
    s.plant_kept("stream-a", "a-owner", 100, Some(&container_id(1)), &KEPT);
    s
}

fn vault(s: &Scene, game: &str) -> PathBuf {
    s.ctx.paths.saves_dir().join("stream-a").join(game)
}

/// The vault of `game` with the marker of a run whose runner returned, with
/// `change` made to it.
fn left(s: &Scene, game: &str, change: impl FnOnce(&mut Value)) {
    let mut marker = json!({"game": game, "pid": 90, "since": 1.0, "ns": "pid:[1]",
        "start": "5", "tree": [{"pid": 95, "start": "9"}]});
    change(&mut marker);
    let state = json!({"pairs": {}, "running": marker});
    let dir = vault(s, game);
    put(dir.join("lock"), b"");
    put(dir.join("pairs.json"), b"[]\n");
    put(dir.join("state.json"), state.to_string().as_bytes());
}

fn sync(s: &Scene) -> Vec<String> {
    interim::sync(&s.ctx, &sid("stream-a")).unwrap()
}

/// The vaults of the one engine run so far, by game.
fn asked(s: &Scene) -> Vec<String> {
    let calls = calls_of(s, "exec");
    let [call] = calls.as_slice() else {
        panic!("not one engine run: {calls:#?}");
    };
    assert!(call.contains(&container_id(1)), "{call:?}");
    let at = call.iter().position(|a| a == SESSION_BIN).unwrap();
    assert_eq!(call[at + 1..at + 3], ["saves", "interim"]);
    assert_eq!(call.len(), at + 4, "{call:?}");
    let root = vault(s, "");
    call[at + 3]
        .split(':')
        .map(|v| {
            let dir = PathBuf::from(v);
            let name = dir.strip_prefix(&root).unwrap();
            name.to_str().unwrap().to_owned()
        })
        .collect()
}

#[test]
fn test_only_a_game_that_left_a_process_behind_is_asked_for() {
    covers!("R-SAV-34", "F-SAV-05");
    let s = running(43800);
    s.w.run()
        .on("podman", ["exec"])
        .ok("2027-01-15T08:00:00Z interim pair 0: sandbox -> host\n");
    // No vault yet, a game that runs, one whose tree did not read, and one
    // whose interim sync broke off: no program runs.
    let before = s.podman_calls().len();
    assert!(sync(&s).is_empty());
    left(&s, "demo-racer", |m| {
        m.as_object_mut().unwrap().remove("tree");
    });
    left(&s, "example-game", |m| m["tree"] = Value::Null);
    assert!(sync(&s).is_empty());
    left(&s, "demo-racer", |m| m["failed_at"] = json!(5.0));
    assert!(sync(&s).is_empty());
    fs::write(vault(&s, "example-game").join("state.json"), "{").unwrap();
    assert!(sync(&s).is_empty());
    assert_eq!(s.podman_calls().len(), before);
    // Another sandbox's session, no session and the runtime session.
    left(&s, "demo-racer", |_| {});
    for other in [sid("stream-b"), Sid::RUNTIME] {
        assert!(interim::sync(&s.ctx, &other).unwrap().is_empty());
    }
    assert_eq!(s.podman_calls().len(), before);

    let lines = sync(&s);
    assert_eq!(
        lines,
        ["2027-01-15T08:00:00Z interim pair 0: sandbox -> host"]
    );
    assert_eq!(asked(&s), ["demo-racer"]);
}

/// The host lock: code in the session cannot see the desktop's game, and
/// would write its save folder under it, silently.
#[test]
fn test_a_game_that_runs_on_the_desktop_is_left_out() {
    covers!("R-SAV-34", "F-SAV-05", "R-SAV-17");
    let s = running(43900);
    s.w.run().on("podman", ["exec"]).ok("");
    left(&s, "demo-racer", |_| {});
    s.procs
        .add_complete(2001, "racer.sh")
        .cmdline(["/srv/games/racer/racer.sh", "--online", ""]);
    assert!(sync(&s).is_empty());
    assert!(calls_of(&s, "exec").is_empty());
    // The other game is not held by it.
    left(&s, "example-game", |_| {});
    sync(&s);
    assert_eq!(asked(&s), ["example-game"]);

    // Processes that do not list are no "no desktop game".
    let s = running(44300);
    s.w.run().on("podman", ["exec"]).ok("");
    left(&s, "demo-racer", |_| {});
    s.procs.fail_listing(true);
    assert!(interim::sync(&s.ctx, &sid("stream-a")).is_err());
    assert!(calls_of(&s, "exec").is_empty());
    s.procs.fail_listing(false);
    sync(&s);
    assert_eq!(asked(&s), ["demo-racer"]);
}

#[test]
fn test_a_game_whose_sync_was_switched_off_is_left_out() {
    covers!("R-SAV-34", "F-SAV-05", "F-SAV-03");
    let s = running(44100);
    s.w.run().on("podman", ["exec"]).ok("");
    left(&s, "demo-racer", |_| {});
    let off = GAMES.replace(
        "prefix_mode = \"none\"",
        "prefix_mode = \"none\"\nsave_sync = false",
    );
    s.config_with("", "", &off);
    assert!(sync(&s).is_empty());
    assert!(calls_of(&s, "exec").is_empty());
}

#[test]
fn test_a_failed_engine_run_is_an_error() {
    covers!("R-SAV-34", "F-SAV-05");
    let s = running(44200);
    s.w.run()
        .on("podman", ["exec"])
        .answer(failed(1, "podstage saves interim: no space left"));
    left(&s, "demo-racer", |_| {});
    let e = interim::sync(&s.ctx, &sid("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert!(e.detail.contains("no space left"), "{e:?}");
}
