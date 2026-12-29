//! A change of prefix kind against the save vaults (R-SAV-25, R-SAV-27):
//! refused while a vault is unsettled or a pair lies outside the prefix;
//! the merge takes the chosen sandbox's state rebased onto the shared
//! prefix and moves every snapshot in.

use std::fs;

use podstage_proto::Code;
use podstage_proto::api::PrefixReport;
use podstage_testkit::{Chmod, Tree, covers};
use serde_json::{Value, json};

use crate::support::*;

const SAVES: &str = r#"
[[game.saves]]
host = "/srv/saves/example"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
"#;

const SAVE_DIR: &str = "drive_c/users/steamuser/Saved Games/Example";

/// The session root of example-game's own prefix: `/home/player/...`.
fn session_root(f: &Fix) -> String {
    format!(
        "/home/player/.local/share/Steam/steamapps/compatdata/{}/pfx",
        f.game("example-game").appid()
    )
}

fn vault(f: &Fix, sid: &str) -> std::path::PathBuf {
    f.data().join("saves").join(sid).join("example-game")
}

/// Both sandboxes with a prefix (stream-a's the newer) and a vault each:
/// `running` and the status of pair 0 as given for stream-b.
fn world(running_b: Value, status_b: &str) -> Fix {
    let f = fix(&format!("{EXAMPLE}{SAVES}"));
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    age(&f.p("stream-b", "example-game"));
    let root = session_root(&f);
    for (sid, running, status) in [
        ("stream-a", Value::Null, "synced"),
        ("stream-b", running_b, status_b),
    ] {
        let v = vault(&f, sid);
        let state = json!({
            "last_sync": 981173106.0,
            "pairs": {"0": {
                "identity": ["/srv/saves/example", format!("{root}/{SAVE_DIR}")],
                "manifest": {"save.dat": [1, 981086706000000000u64, sid]},
                "status": status,
                "synced_at": 981173106.0
            }},
            "running": running
        });
        put(
            &v.join("state.json"),
            &serde_json::to_string_pretty(&state).unwrap(),
        );
        put(
            &v.join("pairs.json"),
            &format!(
                "[{{\"host\": \"/srv/saves/example\", \"sandbox\": \"{root}/{SAVE_DIR}\"}}]\n"
            ),
        );
        let snap = v.join(format!(
            "snapshots/2000010{}T000000Z-host-sync",
            if sid == "stream-a" { 1 } else { 2 }
        ));
        put(&snap.join("0/save.dat"), sid);
        put(
            &snap.join("0.json"),
            &json!({"identity": ["/srv/saves/example", format!("{root}/{SAVE_DIR}")]}).to_string(),
        );
    }
    f
}

fn to_shared(f: &Fix) -> podstage_core::error::Result<PrefixReport> {
    to_shared_of(f, "example-game")
}

#[test]
fn test_switch_refused_while_a_vault_is_unsettled() {
    covers!("R-SAV-27", "T-SAV-23");
    for (running, status, code) in [
        (
            json!({"game": "example-game", "pid": 4242, "since": 1.0}),
            "synced",
            Code::SavePending,
        ),
        (Value::Null, "conflict", Code::SaveConflict),
    ] {
        let f = world(running.clone(), status);
        // Lock files may stay; no folder of a prefix or a vault changes.
        let before = [
            Tree::of(&f.data().join("homes")),
            Tree::of(&f.data().join("saves")),
        ];
        let e = to_shared(&f).unwrap_err();
        assert_eq!(e.code, code, "{e:?}");
        assert!(e.detail.contains("stream-b"), "{}", e.detail);
        before[0].assert_same(&Tree::of(&f.data().join("homes")));
        before[1].assert_same(&Tree::of(&f.data().join("saves")));
        assert!(!exists(&f.s("example-game")));
    }
    // A detach with a stale running marker is refused the same way.
    let f = fix("");
    let d = f.root().join("desktop/compatdata/4242");
    f.write_config(&format!(
        "\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\nkind = \"proton\"\n\
         target = \"/srv/games/example/Example.exe\"\ncompat_tool = \"GE-Proton9-20\"\n\
         prefix_mode = \"desktop\"\nprefix_path = \"{}\"\ndesktop_appid = 4242\n",
        d.display()
    ));
    make_prefix(&d, "the desktop's");
    put(
        &vault(&f, "stream-a").join("state.json"),
        "{\"pairs\": {}, \"running\": {\"game\": \"example-game\", \"pid\": 7, \"since\": 1.0}}\n",
    );
    let e = detach_of(&f, "example-game").unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e:?}");
    assert!(!exists(&f.s("example-game")));
}

#[test]
fn test_switch_refused_for_a_pair_outside_the_prefix() {
    covers!("R-SAV-25");
    let outside = r#"
[[game.saves]]
host = "/srv/saves/example"
sandbox = "/home/player/Documents/Example"
"#;
    let f = fix(&format!("{EXAMPLE}{outside}"));
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    let e = to_shared(&f).unwrap_err();
    assert_eq!(e.code, Code::PairOutsidePrefix, "{e:?}");
    assert!(
        e.detail.contains("/home/player/Documents/Example"),
        "{}",
        e.detail
    );
    assert!(exists(&f.p("stream-a", "example-game")));
}

#[test]
fn test_vault_merge_takes_the_chosen_state_and_every_snapshot() {
    covers!("R-SAV-27", "R-SAV-25", "F-SAV-10");
    let f = world(Value::Null, "synced");
    to_shared(&f).unwrap();
    let sv = f.data().join("saves/_shared/example-game");
    let state: Value =
        serde_json::from_str(&fs::read_to_string(sv.join("state.json")).unwrap()).unwrap();
    let new_side = f.s("example-game").join("pfx").join(SAVE_DIR);
    assert_eq!(
        state["pairs"]["0"]["identity"],
        json!(["/srv/saves/example", new_side.to_str().unwrap()])
    );
    assert_eq!(
        state["pairs"]["0"]["manifest"]["save.dat"][2], "stream-a",
        "not the chosen sandbox's state"
    );
    assert!(state.get("running").is_none(), "{state}");
    // Every vault's snapshots, named for the sandbox they came from, their
    // identities on the shared prefix.
    let mut snaps: Vec<String> = fs::read_dir(sv.join("snapshots"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    snaps.sort();
    assert_eq!(
        snaps,
        vec![
            "20000101T000000Z-host-from-stream-a-sync",
            "20000102T000000Z-host-from-stream-b-sync"
        ]
    );
    for (snap, sid) in snaps.iter().zip(["stream-a", "stream-b"]) {
        let dir = sv.join("snapshots").join(snap);
        assert_eq!(fs::read_to_string(dir.join("0/save.dat")).unwrap(), sid);
        let meta: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("0.json")).unwrap()).unwrap();
        assert_eq!(meta["identity"][1], new_side.to_str().unwrap());
    }
    // The old vaults retire: no watcher syncs the old pairs; their state
    // stays as it was.
    for sid in ["stream-a", "stream-b"] {
        let v = vault(&f, sid);
        assert!(
            !exists(&v.join("pairs.json")) && exists(&v.join("pairs.json.retired")),
            "{sid}"
        );
        assert!(exists(&v.join("state.json")));
        assert!(!exists(&v.join("snapshots/20000101T000000Z-host-sync")));
    }
}

#[test]
fn test_an_unreadable_vault_state_refuses_the_switch() {
    covers!("R-SAV-27", "T-SAV-23");
    // The chosen vault (stream-a) and another one, each unreadable once.
    for (sid, text) in [
        ("stream-a", "{not json"),
        ("stream-b", "[]"),
        ("stream-b", ""),
    ] {
        let f = world(Value::Null, "synced");
        let state = vault(&f, sid).join("state.json");
        fs::write(&state, text).unwrap();
        let before = [
            Tree::of(&f.data().join("homes")),
            Tree::of(&f.data().join("saves")),
        ];
        let e = to_shared(&f).unwrap_err();
        assert_eq!(e.code, Code::StoreInvalid, "{sid}: {e:?}");
        assert!(
            e.detail.contains(state.to_str().unwrap()),
            "{sid}: {}",
            e.detail
        );
        before[0].assert_same(&Tree::of(&f.data().join("homes")));
        before[1].assert_same(&Tree::of(&f.data().join("saves")));
        assert!(!exists(&f.s("example-game")));
        assert!(!exists(&f.game_dir("example-game").join("switch.json")));
    }
}

#[test]
fn test_the_vault_step_never_merges_an_unreadable_state() {
    covers!("R-SAV-27", "R-PFX-02");
    // A to_shared stopped after its move: S holds stream-a's prefix, the
    // vaults are not merged yet, and stream-a's state no longer reads.
    let f = world(Value::Null, "synced");
    let a = f.p("stream-a", "example-game");
    fs::create_dir_all(f.game_dir("example-game")).unwrap();
    fs::rename(&a, f.s("example-game")).unwrap();
    let state = vault(&f, "stream-a").join("state.json");
    fs::write(&state, "{not json").unwrap();
    let s = |p: std::path::PathBuf| p.to_str().unwrap().to_owned();
    let root = session_root(&f);
    f.plant(
        "example-game",
        &json!({
            "op": "to_shared", "game": "example-game", "sandbox": "stream-a",
            "source": s(a.clone()), "method": "rename", "step": "vault",
            "stamp": "20270115T080000Z", "replaced": "", "vault_replaced": "",
            "others": {"stream-b": s(f.p("stream-b", "example-game"))},
            "kept": {}, "kept_why": {},
            "vaults": {"stream-a": s(vault(&f, "stream-a")), "stream-b": s(vault(&f, "stream-b"))},
            "roots": {"stream-a": root, "stream-b": root},
            "new_root": s(f.s("example-game").join("pfx")),
            "pin": "GE-Proton9-20", "kind": "proton", "count": 2,
            "at": "2027-01-15T08:00:00+00:00"
        }),
    );
    let saves = Tree::of(&f.data().join("saves"));
    // The same switch, run again, stops at the vault step.
    let e = to_shared(&f).unwrap_err();
    assert!(e.detail.contains(state.to_str().unwrap()), "{e:?}");
    saves.assert_same(&Tree::of(&f.data().join("saves")));
    assert_eq!(f.switch_json("example-game")["step"], "vault");
    assert_eq!(
        f.mode("example-game"),
        podstage_core::config::PrefixMode::Parallel
    );
}

#[test]
fn test_a_vault_folder_that_cannot_be_opened_refuses_the_switch() {
    covers!("R-SAV-27");
    let f = world(Value::Null, "synced");
    let v = vault(&f, "stream-b");
    let closed = Chmod::set(&v, 0o000);
    let got = to_shared(&f);
    drop(closed);
    let e = got.unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid, "{e:?}");
    assert!(e.detail.contains(v.to_str().unwrap()), "{}", e.detail);
    assert!(!exists(&f.game_dir("example-game").join("switch.json")));
    assert!(!exists(&f.s("example-game")));
    assert_eq!(
        marker(&f.p("stream-a", "example-game")).as_deref(),
        Some("from stream-a")
    );
}

/// The payload of every snapshot below `saves/`, each once.
fn payloads(f: &Fix) -> Vec<String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.file_name().is_some_and(|n| n == "save.dat")
                && p.components().any(|c| c.as_os_str() == "snapshots")
            {
                out.push(fs::read_to_string(&p).unwrap());
            }
        }
    }
    let mut out = Vec::new();
    walk(&f.data().join("saves"), &mut out);
    out.sort();
    out.dedup();
    out
}

#[test]
fn test_the_vault_step_writes_the_shared_vault_under_its_lock() {
    covers!("R-SAV-27", "R-SAV-10");
    use podstage_core::fsx::failpoint;
    use podstage_core::saves::vault::Vault;
    use std::cell::RefCell;
    use std::rc::Rc;
    let f = world(Value::Null, "synced");
    let sv = f.data().join("saves/_shared/example-game");
    // Another holder takes the shared vault's lock as the step reaches it.
    let held: Rc<RefCell<Option<fs::File>>> = Rc::default();
    failpoint::set_hook({
        let held = held.clone();
        move |name, path| {
            if name == "vault merge" && held.borrow().is_none() {
                let file = fs::File::create(path.join("lock")).unwrap();
                file.try_lock().unwrap();
                *held.borrow_mut() = Some(file);
            }
        }
    });
    let first = to_shared(&f);
    failpoint::disarm();
    assert!(held.borrow().is_some(), "the vault step took no lock");
    assert_eq!(first.unwrap_err().code, Code::LockBusy);
    // Nothing of the merge is written while the lock is held elsewhere.
    assert_eq!(f.switch_json("example-game")["step"], "vault");
    assert!(!exists(&sv.join("state.json")));
    assert!(!exists(&sv.join("snapshots")));
    for sid in ["stream-a", "stream-b"] {
        assert!(exists(&vault(&f, sid).join("pairs.json")), "{sid}");
    }
    held.borrow_mut().take();
    to_shared(&f).unwrap();
    // Written as the engine writes its vaults: the state as 0.10's
    // `json.dumps` (no final newline), each identity on one line.
    let bytes = fs::read(sv.join("state.json")).unwrap();
    assert!(
        !bytes.ends_with(b"\n"),
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let state = Vault::open(&sv).unwrap().state().unwrap();
    let pair = serde_json::to_value(&state.pairs["0"]).unwrap();
    assert_eq!(pair["manifest"]["save.dat"][2], "stream-a");
    let snap = sv.join("snapshots/20000102T000000Z-host-from-stream-b-sync/0.json");
    let text = fs::read_to_string(snap).unwrap();
    let new_side = f.s("example-game").join("pfx").join(SAVE_DIR);
    assert_eq!(
        text,
        format!(
            r#"{{"identity": ["/srv/saves/example", "{}"]}}"#,
            new_side.display()
        )
    );
}

/// [`world`] for a detach: Example Game in the desktop's prefix, the
/// vaults of both sandboxes, stream-a's state the newer.
fn desktop_world() -> Fix {
    let f = world(Value::Null, "synced");
    let d = f.root().join("desktop/compatdata/4242");
    // A desktop game has no saves of its own; the vaults of the sandboxes
    // stay from before.
    let toml = EXAMPLE.replace(
        "prefix_mode = \"parallel\"",
        &format!(
            "prefix_mode = \"desktop\"\nprefix_path = \"{}\"\ndesktop_appid = 4242",
            d.display()
        ),
    );
    for sid in ["stream-a", "stream-b"] {
        fs::remove_dir_all(f.p(sid, "example-game")).unwrap();
    }
    f.write_config(&toml);
    make_prefix(&d, "the desktop's");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(vault(&f, "stream-b").join("state.json"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    f
}

#[test]
fn test_detach_interrupted_at_every_step_keeps_every_snapshot() {
    covers!("R-SAV-27", "R-PFX-02");
    use podstage_core::fsx::failpoint;
    let want = payloads(&desktop_world());
    assert_eq!(want, vec!["stream-a".to_owned(), "stream-b".to_owned()]);
    let mut n = 1;
    loop {
        let f = desktop_world();
        failpoint::arm(n);
        let first = detach_of(&f, "example-game");
        let fired = !failpoint::pending();
        failpoint::disarm();
        if !fired {
            first.unwrap();
            break;
        }
        let again = detach_of(&f, "example-game");
        assert_eq!(
            (
                f.switch_json("example-game")["step"].as_str(),
                f.mode("example-game")
            ),
            (Some("done"), podstage_core::config::PrefixMode::Shared),
            "step {n}: {first:?}, {again:?}"
        );
        assert_eq!(payloads(&f), want, "step {n}: a snapshot is lost");
        let sv = f.data().join("saves/_shared/example-game/state.json");
        let state: Value = serde_json::from_str(&fs::read_to_string(&sv).unwrap()).unwrap();
        assert_eq!(
            state["pairs"]["0"]["manifest"]["save.dat"][2], "stream-a",
            "step {n}: not the newest vault's state"
        );
        n += 1;
        assert!(n < 400, "the failure never went past the last step");
    }
    assert!(n > 4, "only {n} write steps");
}

#[test]
fn test_vault_merge_interrupted_at_every_step_keeps_every_snapshot() {
    covers!("R-SAV-27", "R-PFX-02");
    use podstage_core::fsx::failpoint;
    let want = payloads(&world(Value::Null, "synced"));
    assert_eq!(want, vec!["stream-a".to_owned(), "stream-b".to_owned()]);
    let mut n = 1;
    loop {
        let f = world(Value::Null, "synced");
        failpoint::arm(n);
        let first = to_shared(&f);
        let fired = !failpoint::pending();
        failpoint::disarm();
        if !fired {
            first.unwrap();
            break;
        }
        // The same switch again, through the entry every surface calls: it
        // finishes the change (one already finished answers NotSwitchable).
        let again = to_shared(&f);
        assert_eq!(
            (
                f.switch_json("example-game")["step"].as_str(),
                f.mode("example-game")
            ),
            (Some("done"), podstage_core::config::PrefixMode::Shared),
            "step {n}: {first:?}, {again:?}"
        );
        assert_eq!(payloads(&f), want, "step {n}: a snapshot is lost");
        let sv = f.data().join("saves/_shared/example-game/state.json");
        let state: Value = serde_json::from_str(&fs::read_to_string(&sv).unwrap()).unwrap();
        assert_eq!(
            state["pairs"]["0"]["manifest"]["save.dat"][2], "stream-a",
            "step {n}: not the chosen sandbox's state"
        );
        n += 1;
        assert!(n < 400, "the failure never went past the last step");
    }
    assert!(n > 4, "only {n} write steps");
}
