//! The save sync of every game at once (F-SAV-13): one entry per vault, the
//! state that applies first, and nothing for games without save sync.

use std::fs;
use std::path::PathBuf;

use podstage_core::ops::saves as ops;
use podstage_core::run::Caller;
use podstage_core::saves::pending;
use podstage_proto::api::{SaveEntry, SaveState};
use podstage_testkit::covers;
use serde_json::{Value, json};

use super::plan_rules::host_home;
use super::support::*;

/// Games by id, each with one pair; `shared` ones on a shared prefix.
fn games(list: &[(&str, bool)]) -> String {
    let mut out = String::new();
    for (id, shared) in list {
        let mode = if *shared { "shared" } else { "parallel" };
        out += &format!(
            "\n[[game]]\nid = \"{id}\"\nname = \"Game {id}\"\nkind = \"proton\"\n\
             target = \"/srv/games/{id}/{id}.exe\"\ncompat_tool = \"GE-Proton9-20\"\n\
             prefix_mode = \"{mode}\"\nhost_lock = \"{id}\\\\.exe --online\"\n\
             [[game.saves]]\nhost = \"~/saves/{id}\"\n\
             sandbox = \"${{PREFIX}}/drive_c/users/steamuser/Saved Games/{id}\"\n"
        );
    }
    out
}

/// The vault `owner/game` in state `status` with `change` made to it.
fn vault(
    f: &Fix,
    owner: &str,
    game: &str,
    status: &str,
    change: impl FnOnce(&mut Value),
) -> PathBuf {
    let dir = f.data().join("saves").join(owner).join(game);
    let mut state = json!({"last_sync": 1_800_000_000.5,
        "pairs": {"0": {"status": status, "manifest": {}}}});
    change(&mut state);
    put(dir.join("lock"), "");
    put(
        dir.join("pairs.json"),
        "[{\"host\": \"/x\", \"sandbox\": \"/y\"}]\n",
    );
    put(dir.join("state.json"), state.to_string());
    dir
}

fn running(state: &mut Value) {
    state["running"] = json!({"game": "x", "pid": 90, "since": 5.0});
}

fn list(f: &Fix) -> Vec<SaveEntry> {
    ops::list(&f.ctx(), Caller::Local).unwrap().saves
}

/// `(game, sandbox, state)` of each entry.
fn short(saves: &[SaveEntry]) -> Vec<(&str, &str, &str)> {
    saves
        .iter()
        .map(|s| {
            let sandbox = s.sandbox.as_ref().map_or("", |sid| sid.as_str());
            (s.game.as_str(), sandbox, s.state.as_str())
        })
        .collect()
}

#[test]
fn test_every_vault_is_listed_once_with_the_state_that_applies_first() {
    covers!("F-SAV-13", "F-SAV-02");
    let all = [
        ("alpha", true),
        ("bravo", true),
        ("charlie", true),
        ("delta", true),
        ("echo", false),
        ("foxtrot", true),
    ];
    let f = fix(&games(&all));
    for (id, _) in all {
        fs::create_dir_all(host_home(&f).join("saves").join(id)).unwrap();
    }
    vault(&f, "_shared", "alpha", "synced", |_| {});
    let snaps = vault(&f, "_shared", "bravo", "synced", running).join("snapshots");
    for name in [
        "20270115T080000Z-host-sync",
        "20270115T090000Z-host-interim",
    ] {
        put(snaps.join(name).join("0/a.sav"), "1");
    }
    vault(&f, "_shared", "charlie", "synced", |_| {});
    vault(&f, "_shared", "delta", "conflict", running);
    vault(&f, "stream-a", "echo", "synced", |_| {});
    let broken = vault(&f, "_shared", "foxtrot", "synced", |_| {});
    put(broken.join("state.json"), "{");
    for (pid, id) in [(2001, "charlie"), (2002, "delta"), (2003, "foxtrot")] {
        f.w.procs().add_complete(pid, id).cmdline([
            format!("/srv/games/{id}/{id}.exe"),
            "--online".into(),
            String::new(),
        ]);
    }
    let saves = list(&f);
    assert_eq!(
        short(&saves),
        [
            // A conflict and a problem stay what they are while the game
            // runs, here or on the desktop.
            ("delta", "", "conflict"),
            ("foxtrot", "", "problem"),
            ("charlie", "", "locked"),
            ("bravo", "", "waiting"),
            // Never synced.
            ("echo", "stream-b", "waiting"),
            ("alpha", "", "synced"),
            ("echo", "stream-a", "synced"),
        ]
    );
    let bravo = &saves[3];
    assert_eq!(
        (bravo.name.as_str(), bravo.last_sync, bravo.snapshots),
        ("Game bravo", Some(1_800_000_000), 2)
    );
    assert_eq!(saves[1].last_sync, None);
}

/// What is not known to be on the host is not said to be.
#[test]
fn test_saves_a_stop_left_in_the_sandbox_wait() {
    covers!("F-SAV-13");
    let f = fix(&games(&[("alpha", true), ("bravo", false)]));
    for id in ["alpha", "bravo"] {
        fs::create_dir_all(host_home(&f).join("saves").join(id)).unwrap();
    }
    vault(&f, "_shared", "alpha", "synced", |_| {});
    for sandbox in ["stream-a", "stream-b"] {
        vault(&f, sandbox, "bravo", "synced", |_| {});
    }
    let states = |f: &Fix| -> Vec<SaveState> { list(f).iter().map(|s| s.state).collect() };
    assert_eq!(states(&f), [SaveState::Synced; 3]);
    let ids = ["alpha".to_owned(), "bravo".to_owned()];
    pending::mark(&f.ctx(), &sid("stream-b"), &ids, "no answer").unwrap();
    assert_eq!(
        short(&list(&f)),
        [
            ("alpha", "", "waiting"),
            ("bravo", "stream-b", "waiting"),
            ("bravo", "stream-a", "synced"),
        ]
    );
    // A record that does not read may name the game.
    fs::write(f.ctx().paths.saves_pending(&sid("stream-a")), "{").unwrap();
    assert_eq!(states(&f), [SaveState::Waiting; 3]);
    // A choice that is not applied yet, and a second pair that never synced.
    let f = fix(&games(&[("alpha", true)]));
    fs::create_dir_all(host_home(&f).join("saves/alpha")).unwrap();
    vault(&f, "_shared", "alpha", "synced", |s| {
        s["pending_resolution"] = json!("host");
    });
    assert_eq!(states(&f), [SaveState::Waiting]);
    vault(&f, "_shared", "alpha", "synced", |_| {});
    assert_eq!(states(&f), [SaveState::Synced]);
    // Processes that do not list are no "not on the desktop".
    f.w.procs().fail_listing(true);
    assert!(ops::list(&f.ctx(), Caller::Local).is_err());
}

#[test]
fn test_without_save_sync_the_list_is_empty_and_looks_at_nothing() {
    covers!("F-SAV-13");
    let text = games(&[("alpha", true)]);
    let none = text.split("[[game.saves]]").next().unwrap().to_owned();
    let off = text.replace("host_lock", "save_sync = false\nhost_lock");
    for config in [String::new(), none, off] {
        let f = fix(&config);
        // No process is looked at.
        f.w.procs().fail_listing(true);
        assert!(list(&f).is_empty());
        assert!(f.w.run().calls().is_empty());
    }
}
