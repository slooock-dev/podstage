//! Requests from inside a session (0.11 design 6.10): only `stop` and
//! `resolve`, only with the session's stamp, a resolve only for a game the
//! sandbox shows and after the desktop check; every request removed and
//! answered in `answer.json`.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::session::requests::{self, Answer};
use podstage_proto::session_files::RequestOp;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

use crate::scene::*;
use crate::start::calls_of;

const RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
host_lock = "racer\\.sh --online"
[[game.saves]]
host = "~/.local/share/demo-racer"
"#;

/// stream-a runs in container 1 since 100.
fn running(base: u16, tail: &str, hidden: &str) -> Scene {
    let s = scene(base);
    s.config_with(hidden, "", tail);
    s.running("stream-a", &container_id(1));
    s.plant("stream-a", "a-owner", 100, Some(&container_id(1)));
    s
}

fn request_path(s: &Scene, name: &str) -> PathBuf {
    s.home(name).join(".cache/podstage/request.json")
}

fn answer_path(s: &Scene, name: &str) -> PathBuf {
    s.home(name).join(".cache/podstage/answer.json")
}

fn ask(s: &Scene, text: &str) -> Answer {
    put(&request_path(s, "stream-a"), text.as_bytes());
    let answer = requests::handle(&s.ctx, &sid("stream-a")).unwrap().unwrap();
    assert!(
        !request_path(s, "stream-a").exists(),
        "the request is removed"
    );
    let written: Answer =
        serde_json::from_slice(&fs::read(answer_path(s, "stream-a")).unwrap()).unwrap();
    assert_eq!(written, answer);
    answer
}

fn refused(answer: &Answer, code: Code) {
    assert!(!answer.ok, "{answer:?}");
    assert_eq!(answer.code, Some(code), "{answer:?}");
    assert!(!answer.detail.is_empty());
}

#[test]
fn test_request_with_a_foreign_stamp_is_ignored() {
    covers!("R-SAV-17", "F-SES-04");
    let s = running(43000, "", "");
    // No request: nothing to answer.
    assert!(
        requests::handle(&s.ctx, &sid("stream-a"))
            .unwrap()
            .is_none()
    );
    // The stamp of another start: answered, nothing run.
    let answer = ask(&s, r#"{"op": "stop", "started": 99}"#);
    refused(&answer, Code::Invalid);
    assert_eq!(answer.op, Some(RequestOp::Stop));
    assert_eq!(answer.started, Some(99));
    assert!(calls_of(&s, "stop").is_empty());
    assert!(calls_of(&s, "exec").is_empty());
    assert_eq!(s.record("stream-a").unwrap().started, 100);
    // A sandbox without a session and the runtime session read nothing.
    put(
        &request_path(&s, "stream-b"),
        br#"{"op": "stop", "started": 100}"#,
    );
    assert!(
        requests::handle(&s.ctx, &sid("stream-b"))
            .unwrap()
            .is_none()
    );
    assert!(request_path(&s, "stream-b").exists());
    assert!(requests::handle(&s.ctx, &Sid::RUNTIME).unwrap().is_none());
}

#[test]
fn test_only_stop_and_resolve_are_accepted() {
    covers!("F-SES-04", "R-SAV-18");
    let s = running(43100, RACER, "");
    for op in ["prepare", "cancel", "restore", "sync"] {
        let answer = ask(&s, &format!(r#"{{"op": "{op}", "started": 100}}"#));
        refused(&answer, Code::BadRequest);
        assert_eq!((answer.op, answer.started), (None, None), "{op}");
    }
    // A key the request does not know: refused, the session runs on.
    let answer = ask(&s, r#"{"op": "stop", "started": 100, "token": "x"}"#);
    refused(&answer, Code::BadRequest);
    assert_eq!(answer.op, Some(RequestOp::Stop));
    assert_eq!(answer.started, Some(100));
    for text in ["", "{", "[]", r#"{"op": "stop"}"#] {
        let answer = ask(&s, text);
        refused(&answer, Code::BadRequest);
        assert_eq!((answer.op, answer.started), (None, None), "{text:?}");
    }
    // A link at the name is refused as unparsable and removed itself; its
    // target is not read or touched.
    let outside = s.root().join("outside.json");
    put(&outside, br#"{"op": "stop", "started": 100}"#);
    symlink(&outside, request_path(&s, "stream-a")).unwrap();
    let answer = requests::handle(&s.ctx, &sid("stream-a")).unwrap().unwrap();
    refused(&answer, Code::BadRequest);
    assert!(fs::symlink_metadata(request_path(&s, "stream-a")).is_err());
    assert!(outside.is_file());
    // A resolve needs its game and keep; a stop takes no keep.
    refused(
        &ask(&s, r#"{"op": "resolve", "started": 100}"#),
        Code::BadRequest,
    );
    refused(
        &ask(&s, r#"{"op": "stop", "started": 100, "keep": "host"}"#),
        Code::BadRequest,
    );
    assert!(calls_of(&s, "stop").is_empty());
    assert!(s.record("stream-a").is_some());

    // The stop with the session's stamp: stopped like play.stop.
    let answer = ask(&s, r#"{"op": "stop", "started": 100}"#);
    assert!(answer.ok, "{answer:?}");
    assert_eq!((answer.code, answer.detail.as_str()), (None, ""));
    let id = container_id(1);
    assert_eq!(
        calls_of(&s, "stop"),
        [["stop", "-t", "20", "--", id.as_str()]]
    );
    assert!(s.record("stream-a").is_none());
    // No session: a later request is not read.
    put(
        &request_path(&s, "stream-a"),
        br#"{"op": "stop", "started": 100}"#,
    );
    assert!(
        requests::handle(&s.ctx, &sid("stream-a"))
            .unwrap()
            .is_none()
    );
}

/// The vault of demo-racer in stream-a with one open conflict.
fn conflicted(s: &Scene) -> PathBuf {
    let vault = s.ctx.paths.saves_dir().join("stream-a/demo-racer");
    put(&vault.join("lock"), b"");
    put(
        &vault.join("pairs.json"),
        b"[{\"host\": \"/x\", \"sandbox\": \"/y\"}]\n",
    );
    put(
        &vault.join("state.json"),
        b"{\"pairs\": {\"0\": {\"status\": \"conflict\"}}}",
    );
    vault
}

fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_file() {
            out.push((e.path(), fs::read(e.path()).unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn test_resolve_request_checks_the_desktop_first() {
    covers!("R-SAV-17", "R-SAV-18", "F-SAV-07");
    let s = running(43200, RACER, "");
    let vault = conflicted(&s);
    s.w.run().on("podman", ["exec"]).ok("");
    // The game runs on the desktop: refused before anything reaches the
    // session or the vault.
    s.procs
        .add_complete(2001, "racer.sh")
        .cmdline(["/srv/games/racer/racer.sh", "--online", ""]);
    let before = tree(&vault);
    let resolve = r#"{"op": "resolve", "started": 100, "game": "demo-racer", "keep": "host"}"#;
    let answer = ask(&s, resolve);
    refused(&answer, Code::SaveRefused);
    assert!(
        answer.detail.contains("runs on the desktop (pid 2001)"),
        "{answer:?}"
    );
    assert_eq!(answer.op, Some(RequestOp::Resolve));
    assert_eq!(answer.game.as_ref().map(|g| g.as_str()), Some("demo-racer"));
    assert!(calls_of(&s, "exec").is_empty());
    assert_eq!(tree(&vault), before);

    // The desktop game ended: the engine resolves in the session's own
    // container, by its id.
    s.procs.remove(2001);
    let answer = ask(&s, resolve);
    assert!(answer.ok, "{answer:?}");
    let execs = calls_of(&s, "exec");
    let id = container_id(1);
    assert!(execs.iter().all(|c| c.contains(&id)), "{execs:#?}");
    let last = execs.last().unwrap();
    let tail: Vec<&str> = last[last.len() - 3..].iter().map(String::as_str).collect();
    assert_eq!(tail, ["resolve", vault.to_str().unwrap(), "host"]);
    assert!(s.record("stream-a").is_some(), "a resolve stops nothing");

    // A game the sandbox does not show: not_shown, nothing run.
    let s = running(43300, RACER, "hidden_games = [\"demo-racer\"]");
    conflicted(&s);
    let answer = ask(&s, resolve);
    refused(&answer, Code::NotShown);
    assert!(calls_of(&s, "exec").is_empty());
}

#[test]
fn test_each_save_refusal_answers_the_request_and_the_command_alike() {
    covers!("R-SAV-18", "R-SAV-19", "F-SAV-07");
    use podstage_core::ops::saves;
    use podstage_core::run::Caller;
    use podstage_proto::GameId;
    let no_saves = RACER.split("[[game.saves]]").next().unwrap().to_owned();
    let sync_off = RACER.replace("[[game.saves]]", "save_sync = false\n[[game.saves]]");
    // (case, game entry, an open conflict, the save lock held, the code)
    let cases = [
        ("no saves", no_saves.as_str(), true, false, Code::NoSaves),
        (
            "sync off",
            sync_off.as_str(),
            true,
            false,
            Code::SaveSyncOff,
        ),
        ("lock held", RACER, true, true, Code::LockBusy),
        ("no conflict", RACER, false, false, Code::SaveRefused),
    ];
    let resolve = r#"{"op": "resolve", "started": 100, "game": "demo-racer", "keep": "host"}"#;
    for (i, (case, game, conflict, locked, code)) in cases.into_iter().enumerate() {
        let s = running(43400 + 100 * i as u16, game, "");
        s.w.run().on("podman", ["exec"]).ok("");
        let vault = if conflict {
            conflicted(&s)
        } else {
            let vault = s.ctx.paths.saves_dir().join("stream-a/demo-racer");
            put(&vault.join("lock"), b"");
            put(&vault.join("state.json"), b"{\"pairs\": {}}");
            vault
        };
        let _held = locked.then(|| {
            let at = s.ctx.paths.locks_dir().join("save-demo-racer.lock");
            put(&at, b"");
            let file = fs::File::open(&at).unwrap();
            file.try_lock().unwrap();
            file
        });
        let before = tree(&vault);
        let answer = ask(&s, resolve);
        refused(&answer, code);
        let game = GameId::parse("demo-racer").unwrap();
        let e =
            saves::resolve(&s.ctx, Caller::Local, &sid("stream-a"), &game, "host").expect_err(case);
        assert_eq!(e.code, code, "{case}: {e:?}");
        assert!(calls_of(&s, "exec").is_empty(), "{case}");
        assert_eq!(tree(&vault), before, "{case}");
    }
}
