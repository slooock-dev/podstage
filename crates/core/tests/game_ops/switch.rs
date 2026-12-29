//! games.prefix: the pre-check, and the appid carry under the switch's
//! guard before it looks at the sandboxes' folders.

use podstage_core::config::PrefixMode;
use podstage_core::ops::games::{self, KEEP_SYNC_QUESTION};
use podstage_proto::Code;
use podstage_proto::api::{self, MoveHow, PrefixChange};
use podstage_testkit::covers;
use serde_json::json;

use crate::common::*;
use crate::world::{RENAMED, at, record, renamed_world, run};

fn change(mode: api::PrefixMode, from: Option<&str>, keep_sync: Option<bool>) -> PrefixChange {
    PrefixChange {
        mode,
        from_sandbox: from.map(sid),
        keep_sync,
    }
}

fn shared(games: &str) -> String {
    games.replace("prefix_mode = \"parallel\"", "prefix_mode = \"shared\"")
}

#[test]
fn test_set_prefix_carries_then_switches() {
    covers!("F-GAC-11", "R-GAM-21");
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    let new = f.game("example-game").appid();
    let id = gid("example-game");
    let req = change(api::PrefixMode::Shared, None, None);
    let r = games::set_prefix(&f.ctx(), local(), &id, req, &Quiet).unwrap();
    let carried = "stream-a: Proton prefix moved to the new shortcut id: Example Game Deluxe";
    assert_eq!(r.notes[0].text, carried, "{r:?}");
    assert_eq!(r.moved.len(), 1, "{r:?}");
    assert_eq!(r.moved[0].sandbox, Some(sid("stream-a")));
    assert_eq!(r.moved[0].how, MoveHow::Rename);
    assert!(
        r.summary.contains(&format!("example-game: {carried}")),
        "{r:?}"
    );
    assert_eq!(marker(&f.s("example-game")).as_deref(), Some("own"));
    assert!(!exists(&at(&f, "stream-a", old)));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    assert_eq!(f.mode("example-game"), PrefixMode::Shared);
    assert_eq!(r.game.prefix_mode, api::PrefixMode::Shared);
}

#[test]
fn test_a_held_carry_refuses_the_switch_and_nothing_moves() {
    covers!("F-GAC-11", "R-GAM-21");
    let (f, old) = renamed_world(EXAMPLE, EXAMPLE);
    make_prefix(&at(&f, "stream-b", old), "own-b");
    run(&f, "stream-b", &["example-game"]).unwrap();
    f.write_config(RENAMED);
    let pfx = at(&f, "stream-b", old).join("pfx");
    f.w.procs()
        .add_complete(2001, "wine64")
        .cmdline(["wine64", "C:\\game.exe"])
        .environ([("WINEPREFIX", pfx.to_str().unwrap())]);
    let req = change(api::PrefixMode::Shared, None, None);
    let e = games::set_prefix(&f.ctx(), local(), &gid("example-game"), req, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::DesktopUsesPrefix, "{e:?}");
    assert!(e.detail.contains("stream-b"), "{}", e.detail);
    assert_eq!(marker(&at(&f, "stream-b", old)).as_deref(), Some("own-b"));
    assert!(!exists(&f.s("example-game")));
    assert!(f.journals("example-game").is_empty());
    assert_eq!(f.mode("example-game"), PrefixMode::Parallel);
}

#[test]
fn test_set_prefix_to_parallel_carries_too() {
    covers!("F-GAC-11", "R-GAM-21");
    let f = fix(&shared(EXAMPLE));
    make_prefix(&f.s("example-game"), "shared");
    run(&f, "stream-a", &["example-game"]).unwrap();
    f.write_config(&shared(RENAMED));
    let new = f.game("example-game").appid();
    let req = change(api::PrefixMode::Parallel, None, None);
    let r = games::set_prefix(&f.ctx(), local(), &gid("example-game"), req, &Quiet).unwrap();
    assert!(r.moved.is_empty(), "{r:?}");
    assert_eq!(record(&f, "stream-a"), json!({"example-game": new}));
    assert_eq!(f.mode("example-game"), PrefixMode::Parallel);
}

#[test]
fn test_check_set_prefix_refuses_before_the_job() {
    covers!("F-GAC-17", "F-GAC-11");
    let with_saves = format!(
        "{EXAMPLE}\n[[game.saves]]\nhost = \"/srv/saves/example\"\n\
         sandbox = \"${{PREFIX}}/drive_c/users/steamuser/Saved Games/Example\"\n"
    );
    let f = fix(&shared(&with_saves));
    let ctx = f.ctx();
    let id = gid("example-game");
    let before = config_text(&f);
    let check = |req: PrefixChange| games::check_set_prefix(&ctx, local(), &id, &req);
    let e = check(change(api::PrefixMode::Desktop, None, None)).unwrap_err();
    assert!(fields(&e).get("mode").is_some(), "{e:?}");
    let e = check(change(
        api::PrefixMode::Parallel,
        Some("stream-a"),
        Some(true),
    ))
    .unwrap_err();
    assert!(fields(&e).get("from_sandbox").is_some(), "{e:?}");
    let e = check(change(api::PrefixMode::Shared, Some("stream-c"), None)).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let e = check(change(api::PrefixMode::Parallel, None, None)).unwrap_err();
    assert_eq!(e.code, Code::KeepSyncNeeded);
    assert_eq!(e.detail, KEEP_SYNC_QUESTION);
    check(change(api::PrefixMode::Parallel, None, Some(false))).unwrap();
    check(change(api::PrefixMode::Shared, Some("stream-b"), None)).unwrap();
    let e = games::check_set_prefix(
        &ctx,
        local(),
        &gid("demo-racer"),
        &change(api::PrefixMode::Shared, None, None),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert_eq!(config_text(&f), before);
}

#[test]
fn test_the_carry_waits_for_the_guard_and_the_refusals() {
    covers!("F-GAC-11", "R-GAM-21");
    // A running session: refused by the switch's guard, nothing carried.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    f.session_runs("stream-a");
    let req = change(api::PrefixMode::Shared, None, None);
    let e = games::set_prefix(&f.ctx(), local(), &gid("example-game"), req, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e:?}");
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": old}));

    // A vault a sync has not settled: refused, nothing carried.
    let (f, old) = renamed_world(EXAMPLE, RENAMED);
    put(
        &f.data().join("saves/stream-b/example-game/state.json"),
        "{\"pairs\": {}, \"running\": {\"game\": \"example-game\", \"pid\": 7, \"since\": 1.0}}\n",
    );
    let req = change(api::PrefixMode::Shared, None, None);
    let e = games::set_prefix(&f.ctx(), local(), &gid("example-game"), req, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SavePending, "{e:?}");
    assert_eq!(marker(&at(&f, "stream-a", old)).as_deref(), Some("own"));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": old}));
}

#[test]
fn test_a_stopped_switch_resumes_without_the_carry() {
    covers!("F-GAC-11", "R-GAM-21");
    // stream-b's prefix at the old appid with its record: a carry would move it.
    let f = fix(EXAMPLE);
    let old = f.game("example-game").appid();
    make_prefix(&at(&f, "stream-b", old), "own-b");
    run(&f, "stream-b", &["example-game"]).unwrap();
    f.write_config(RENAMED);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    let appid = f.game("example-game").appid();
    let root = format!("/home/player/.local/share/Steam/steamapps/compatdata/{appid}/pfx");
    let s = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
    f.plant(
        "example-game",
        &json!({
            "op": "to_shared", "game": "example-game", "sandbox": "stream-a",
            "source": s(f.p("stream-a", "example-game")), "method": "rename", "step": "move",
            "stamp": "20270115T080000Z", "replaced": "", "vault_replaced": "",
            "others": {}, "kept": {}, "kept_why": {},
            "vaults": {"stream-a": s(f.data().join("saves/stream-a/example-game")),
                       "stream-b": s(f.data().join("saves/stream-b/example-game"))},
            "roots": {"stream-a": root, "stream-b": root},
            "new_root": s(f.s("example-game").join("pfx")),
            "pin": "GE-Proton9-20", "kind": "proton", "count": 1,
            "at": "2027-01-15T08:00:00+00:00"
        }),
    );
    let req = change(api::PrefixMode::Shared, None, None);
    let r = games::set_prefix(&f.ctx(), local(), &gid("example-game"), req, &Quiet).unwrap();
    assert!(
        r.notes.iter().all(|n| !n.text.contains("new shortcut id")),
        "{r:?}"
    );
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("from stream-a")
    );
    assert_eq!(marker(&at(&f, "stream-b", old)).as_deref(), Some("own-b"));
    assert_eq!(f.mode("example-game"), PrefixMode::Shared);
}
