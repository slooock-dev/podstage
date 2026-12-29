//! What lives beside the shared prefix: its deletion, the Proton pin and
//! its build record, the seed of a sandbox's own prefix.

use std::fs;
use std::sync::mpsc;
use std::time::Duration;

use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::locks::{self, Mode};
use podstage_core::ops::games;
use podstage_core::prefix::{lock, pin, seed};
use podstage_core::run::Caller;
use podstage_core::sandbox::overlay;
use podstage_proto::Code;
use podstage_proto::api::{GameDelete, GameDeleted};
use podstage_testkit::{Chmod, covers};

use crate::support::*;

fn shared(games: &str) -> String {
    games.replace("\"parallel\"", "\"shared\"")
}

/// The delete of `game` with its shared prefix, as every surface runs it.
fn delete(f: &Fix, game: &str) -> Result<GameDeleted> {
    let req = GameDelete {
        delete_prefix: true,
    };
    games::delete(&f.ctx(), Caller::Local, &gid(game), req)
}

#[test]
fn test_delete_prefix_under_both_locks() {
    covers!("R-PLK-07", "R-PFX-04", "F-GAM-12");
    let f = fix(&shared(EXAMPLE));
    let s = f.s("example-game");
    let sv = f.data().join("saves/_shared/example-game");
    make_prefix(&s, "shared");
    put(&sv.join("state.json"), "{}\n");
    put(&f.game_dir("example-game").join("backups.json"), "[]\n");
    let config_file = f.w.paths().config_file();
    let written = fs::read(&config_file).unwrap();
    let kept = || {
        assert_eq!(marker(&s).as_deref(), Some("shared"));
        assert!(exists(&sv.join("state.json")));
        assert_eq!(
            fs::read(&config_file).unwrap(),
            written,
            "the entry changed"
        );
    };
    // The global lock held by another holder (a session start): refused.
    let ctx = f.ctx();
    let (tx, rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let guard = locks::global(&ctx, Mode::Shared, Duration::from_secs(1)).unwrap();
        tx.send(()).unwrap();
        done_rx.recv().unwrap();
        drop(guard);
    });
    rx.recv().unwrap();
    let e = delete(&f, "example-game").unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e:?}");
    done_tx.send(()).unwrap();
    holder.join().unwrap();
    kept();
    // The prefix lock held (a game runs on it): refused.
    let held = game_holds(&f.ctx(), &s);
    let e = delete(&f, "example-game").unwrap_err();
    assert_eq!(e.code, Code::LockBusy, "{e:?}");
    drop(held);
    kept();
    // A change that stopped half way: refused.
    f.plant(
        "example-game",
        &serde_json::json!({"op": "to_parallel", "game": "example-game", "step": "nowhere"}),
    );
    let e = delete(&f, "example-game").unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
    fs::remove_file(f.game_dir("example-game").join("switch.json")).unwrap();
    kept();
    // A session that shows the game, and one of 0.10.
    let busy = fix(&shared(EXAMPLE));
    make_prefix(&busy.s("example-game"), "shared");
    busy.session_runs("stream-b");
    let e = delete(&busy, "example-game").unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e:?}");
    assert!(e.detail.contains("stream-b"), "{}", e.detail);
    let old = fix(&shared(EXAMPLE));
    make_prefix(&old.s("example-game"), "shared");
    old.old_session_runs();
    assert_eq!(
        delete(&old, "example-game").unwrap_err().code,
        Code::OtherSession
    );
    assert!(exists(&busy.s("example-game")) && exists(&old.s("example-game")));
    // Free: the entry and both folders go; the list stays, so does the
    // lock.
    let gone = delete(&f, "example-game").unwrap();
    assert!(
        gone.prefix_deleted && gone.prefix_error.is_empty(),
        "{gone:?}"
    );
    assert!(!exists(&s) && !exists(&sv));
    assert!(exists(&f.game_dir("example-game").join("backups.json")));
    assert!(
        config::load(&f.ctx())
            .unwrap()
            .games
            .iter()
            .all(|g| g.id.as_str() != "example-game")
    );
    assert!(exists(&lock::path(&f.ctx(), &s)));
    assert_eq!(lock::probe(&f.ctx(), &s), lock::Probe::Free);
    // Without a shared prefix nothing of it is deleted, nothing fails.
    let bare = fix(&shared(EXAMPLE));
    let gone = delete(&bare, "example-game").unwrap();
    assert!(
        !gone.prefix_deleted && gone.prefix_error.is_empty(),
        "{gone:?}"
    );
}

#[test]
fn test_delete_prefix_removes_a_folder_without_owner_write() {
    covers!("R-PFX-01", "R-GAM-22");
    let f = fix(&shared(EXAMPLE));
    let s = f.s("example-game");
    make_prefix(&s, "shared");
    let locked = s.join("pfx/drive_c/locked");
    put(&locked.join("inside.txt"), "wine's");
    let closed = Chmod::set(&locked, 0o555);
    let got = delete(&f, "example-game");
    drop(closed);
    let gone = got.unwrap();
    assert!(
        gone.prefix_deleted && gone.prefix_error.is_empty(),
        "{gone:?}"
    );
    assert!(!exists(&s));
    assert!(
        config::load(&f.ctx())
            .unwrap()
            .games
            .iter()
            .all(|g| g.id.as_str() != "example-game")
    );
}

#[test]
fn test_pin_never_changes_on_a_save_of_a_shared_game() {
    covers!("F-SRC-07");
    let f = fix(&format!("{}{}", shared(EXAMPLE), QUEST));
    let ctx = f.ctx();
    let raw = |id: &str| {
        config::load(&ctx)
            .unwrap()
            .games
            .into_iter()
            .find(|g| g.id.as_str() == id)
            .unwrap()
    };
    let before = raw("example-game");
    // Saved again shared, with another tool or none: the save's value holds.
    let mut new = before.clone();
    new.compat_tool = "proton_experimental".into();
    assert_eq!(pin::on_save(&ctx, Some(&before), &new).unwrap(), None);
    new.compat_tool.clear();
    assert_eq!(pin::on_save(&ctx, Some(&before), &new).unwrap(), None);
    // Becoming shared without a tool: pinned to the host's default, here
    // without a host Steam.
    let parallel = raw("sample-quest");
    let mut became = parallel.clone();
    became.prefix_mode = config::PrefixMode::Shared;
    became.compat_tool.clear();
    let pinned = pin::on_save(&ctx, Some(&parallel), &became).unwrap();
    assert_eq!(pinned.as_deref(), Some("proton_experimental"));
    assert_eq!(
        pin::on_save(&ctx, None, &became).unwrap().as_deref(),
        Some("proton_experimental")
    );
    // With a tool named, with drift allowed, or still parallel: nothing.
    let mut named = became.clone();
    named.compat_tool = "GE-Proton9-20".into();
    assert_eq!(pin::on_save(&ctx, Some(&parallel), &named).unwrap(), None);
    let mut drift_ok = became.clone();
    drift_ok.proton_drift_ok = true;
    assert_eq!(
        pin::on_save(&ctx, Some(&parallel), &drift_ok).unwrap(),
        None
    );
    let mut still = parallel.clone();
    still.compat_tool.clear();
    assert_eq!(pin::on_save(&ctx, Some(&parallel), &still).unwrap(), None);
    // A switch that commits a shared game keeps the tool it names.
    assert_eq!(f.game("example-game").compat_tool, "GE-Proton9-20");
    assert!(!pin::wants_pin(true, config::GameKind::Proton, false));
    assert!(!pin::wants_pin(false, config::GameKind::Umu, true));
    assert!(pin::wants_pin(false, config::GameKind::Umu, false));
}

#[test]
fn test_proton_build_change_is_marked_until_dismissed() {
    covers!("F-SRC-07");
    let f = fix(&shared(QUEST));
    let host = f.w.host_steam().proton_experimental();
    let steamapps = host.steam().join("steamapps");
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let (a, b) = (&cfg.sandboxes[0], &cfg.sandboxes[1]);
    let game = f.game("sample-quest");
    let g = gid("sample-quest");
    // No record yet: nothing to compare.
    assert_eq!(
        pin::drift(&ctx, a, &f.home("stream-a"), &game).unwrap(),
        None
    );
    pin::record(
        &ctx,
        &g,
        "stream-a",
        "proton_experimental",
        "1700000000 proton-fixture",
    )
    .unwrap();
    assert_eq!(
        pin::drift(&ctx, a, &f.home("stream-a"), &game).unwrap(),
        None
    );
    // stream-b's overlay holds an older build.
    let upper = overlay::dirs(&ctx, &f.home("stream-b"), &steamapps).upper;
    put(
        &upper.join("common/Proton - Experimental/version"),
        "1690000000 proton-older\n",
    );
    let said = pin::drift(&ctx, b, &f.home("stream-b"), &game)
        .unwrap()
        .unwrap();
    assert!(
        said.contains("proton-fixture") && said.contains("proton-older"),
        "{said}"
    );
    assert!(said.contains("stream-a"), "{said}");
    let mark = pin::change(&ctx, &game).unwrap().unwrap();
    assert_eq!(
        (mark.from.as_str(), mark.to.as_str()),
        ("1700000000 proton-fixture", "1690000000 proton-older")
    );
    assert!(mark.older && !mark.dismissed);
    // Sticky until dismissed; the same change is not marked again then.
    assert!(
        pin::drift(&ctx, b, &f.home("stream-b"), &game)
            .unwrap()
            .is_some()
    );
    pin::clear_change(&ctx, &g).unwrap();
    assert_eq!(pin::change(&ctx, &game).unwrap(), None);
    assert_eq!(
        pin::drift(&ctx, b, &f.home("stream-b"), &game).unwrap(),
        None
    );
    // A newer build in the sandbox that ran it last is Steam's update.
    let upper_a = overlay::dirs(&ctx, &f.home("stream-a"), &steamapps).upper;
    put(
        &upper_a.join("common/Proton - Experimental/version"),
        "1710000000 proton-newer\n",
    );
    assert_eq!(
        pin::drift(&ctx, a, &f.home("stream-a"), &game).unwrap(),
        None
    );
    // The record and the mark are the contract's files.
    let build: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(f.game_dir("sample-quest").join("proton-build")).unwrap(),
    )
    .unwrap();
    assert_eq!(build["sandbox"], "stream-a");
    assert!(exists(&f.game_dir("sample-quest").join("proton-change")));
}

#[test]
fn test_seed_copies_the_template_only_into_a_folder_without_a_prefix() {
    covers!("R-PFX-06", "F-SAV-10");
    let f = fix(EXAMPLE);
    let game = f.game("example-game");
    let a = f.p("stream-a", "example-game");
    // No template: starts empty, and no folder is made for it.
    let _ = fs::remove_dir_all(a.parent().unwrap());
    let said = seed::run(&f.ctx(), &game, &sid("stream-a")).unwrap();
    assert!(said.contains("starts empty"), "{said}");
    assert!(!exists(a.parent().unwrap()));
    make_prefix(&f.s("example-game"), "template");
    // Steam made the folder empty: seeded through a temp copy.
    fs::create_dir_all(&a).unwrap();
    put(
        &a.with_file_name(".podstage-seed-20270101T000000Z")
            .join("pfx/half"),
        "x",
    );
    let said = seed::run(&f.ctx(), &game, &sid("stream-a")).unwrap();
    assert!(
        said.contains("removed the unfinished seed copy") && said.contains("seeded"),
        "{said}"
    );
    assert_eq!(marker(&a).as_deref(), Some("template"));
    assert_eq!(marker(&f.s("example-game")).as_deref(), Some("template"));
    let left: Vec<_> = fs::read_dir(a.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".podstage-seed-")
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");
    // A prefix is there: nothing.
    make_prefix(&a, "its own");
    assert_eq!(seed::run(&f.ctx(), &game, &sid("stream-a")).unwrap(), "");
    assert_eq!(marker(&a).as_deref(), Some("its own"));
    // Files but no prefix: left as they are.
    let b = f.p("stream-b", "example-game");
    put(&b.join("notes.txt"), "mine");
    let said = seed::run(&f.ctx(), &game, &sid("stream-b")).unwrap();
    assert!(said.contains("holds files but no prefix"), "{said}");
    assert!(!exists(&b.join("pfx")));
    fs::remove_dir_all(&b).unwrap();
    // A listed backup path is never seeded.
    put(
        &f.game_dir("example-game").join("backups.json"),
        &format!(
            "[{{\"path\": \"{}\", \"sandbox\": \"stream-b\", \"why\": \"not chosen\", \"size\": 1, \"measured\": \"\"}}]\n",
            b.display()
        ),
    );
    let said = seed::run(&f.ctx(), &game, &sid("stream-b")).unwrap();
    assert!(said.contains("listed as a backup"), "{said}");
    assert!(!exists(&b.join("pfx")));
    // A game on the template: not seeded.
    fs::remove_file(f.game_dir("example-game").join("backups.json")).unwrap();
    let held = game_holds(&f.ctx(), &f.s("example-game"));
    let said = seed::run(&f.ctx(), &game, &sid("stream-b")).unwrap();
    assert!(said.contains("not seeded"), "{said}");
    drop(held);
    let said = seed::run(&f.ctx(), &game, &sid("stream-b")).unwrap();
    assert!(said.contains("seeded"), "{said}");
    assert_eq!(marker(&b).as_deref(), Some("template"));
}

/// sample-quest on its shared prefix, last run with the fixture build in
/// stream-a; stream-b's overlay holds an older build.
fn drifted() -> Fix {
    let f = fix(&shared(QUEST));
    let host = f.w.host_steam().proton_experimental();
    let steamapps = host.steam().join("steamapps");
    let ctx = f.ctx();
    pin::record(
        &ctx,
        &gid("sample-quest"),
        "stream-a",
        "proton_experimental",
        "1700000000 proton-fixture",
    )
    .unwrap();
    let upper = overlay::dirs(&ctx, &f.home("stream-b"), &steamapps).upper;
    put(
        &upper.join("common/Proton - Experimental/version"),
        "1690000000 proton-older\n",
    );
    f
}

#[test]
fn test_an_unreadable_proton_change_is_never_written_over() {
    covers!("F-SRC-07");
    let f = drifted();
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let game = f.game("sample-quest");
    let mark = f.game_dir("sample-quest").join("proton-change");
    for text in ["{broken", "", "[]"] {
        fs::write(&mark, text).unwrap();
        // The start warns, naming the file, and marks nothing.
        let said = pin::drift(&ctx, &cfg.sandboxes[1], &f.home("stream-b"), &game)
            .unwrap()
            .unwrap();
        assert!(said.contains(mark.to_str().unwrap()), "{said}");
        assert_eq!(fs::read_to_string(&mark).unwrap(), text);
        assert_eq!(pin::change(&ctx, &game).unwrap(), None);
        // A dismissal refuses, naming the file, and writes nothing.
        let e = pin::clear_change(&ctx, &gid("sample-quest")).unwrap_err();
        assert_eq!(e.code, Code::StoreInvalid, "{e:?}");
        assert!(e.detail.contains(mark.to_str().unwrap()), "{}", e.detail);
        assert_eq!(fs::read_to_string(&mark).unwrap(), text);
    }
}

#[test]
fn test_a_held_game_folder_lock_marks_nothing_and_never_refuses_a_start() {
    covers!("F-SRC-07", "R-PLK-07");
    let f = drifted();
    let ctx = f.ctx();
    let cfg = config::load(&ctx).unwrap();
    let game = f.game("sample-quest");
    let mark = f.game_dir("sample-quest").join("proton-change");
    // A session that binds the game folder holds its flock.
    let held = fs::File::open(f.game_dir("sample-quest")).unwrap();
    held.lock().unwrap();
    let said = pin::drift(&ctx, &cfg.sandboxes[1], &f.home("stream-b"), &game).unwrap();
    assert!(
        said.as_deref().is_some_and(|s| s.contains("proton-older")),
        "{said:?}"
    );
    assert!(
        !exists(&mark),
        "a change was marked without the folder lock"
    );
    // A dismissal refuses with busy and changes nothing.
    held.unlock().unwrap();
    assert!(
        pin::drift(&ctx, &cfg.sandboxes[1], &f.home("stream-b"), &game)
            .unwrap()
            .is_some()
    );
    let marked = fs::read_to_string(&mark).unwrap();
    held.lock().unwrap();
    let e = pin::clear_change(&ctx, &gid("sample-quest")).unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e:?}");
    assert_eq!(fs::read_to_string(&mark).unwrap(), marked);
    held.unlock().unwrap();
    // A dismissed change is not shown again while the lock is held.
    pin::clear_change(&ctx, &gid("sample-quest")).unwrap();
    held.lock().unwrap();
    assert_eq!(
        pin::drift(&ctx, &cfg.sandboxes[1], &f.home("stream-b"), &game).unwrap(),
        None
    );
    held.unlock().unwrap();
}

#[test]
fn test_a_parallel_game_without_its_seed_is_missing_it() {
    covers!("R-PFX-06");
    let f = fix(EXAMPLE);
    let game = f.game("example-game");
    let a = f.p("stream-a", "example-game");
    let missing = || seed::missing(&f.ctx(), &game, &sid("stream-a"));
    // No template: nothing to miss.
    assert!(!missing());
    make_prefix(&f.s("example-game"), "template");
    // The template holds a prefix, the own folder none: run so, Steam
    // would fill an empty prefix there that no later seed replaces.
    assert!(missing());
    fs::create_dir_all(&a).unwrap();
    assert!(missing());
    // A game on the template holds the seed: still missing.
    let held = game_holds(&f.ctx(), &f.s("example-game"));
    let said = seed::run(&f.ctx(), &game, &sid("stream-a")).unwrap();
    assert!(said.contains("not seeded"), "{said}");
    assert!(missing());
    drop(held);
    seed::run(&f.ctx(), &game, &sid("stream-a")).unwrap();
    assert!(!missing());
    // A link planted as the own folder is no prefix.
    fs::remove_dir_all(&a).unwrap();
    std::os::unix::fs::symlink(f.s("example-game"), &a).unwrap();
    assert!(missing());
    // A game that is not parallel misses nothing.
    let s = fix(&shared(EXAMPLE));
    make_prefix(&s.s("example-game"), "template");
    let game = s.game("example-game");
    assert!(!seed::missing(&s.ctx(), &game, &sid("stream-a")));
}
