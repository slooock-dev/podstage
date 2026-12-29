//! Starts that succeed: the order of the steps, the one stamp, the
//! variables of the image's options, two sandboxes at once, the scope under
//! a unit, the leave-out read once, and what a running session records.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use podstage_core::locks;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::lifecycle;
use podstage_proto::api::{PlayStatus, SessionStatus};
use podstage_proto::{Blocker, Code};
use podstage_testkit::covers;

use crate::scene::*;

/// Whether a file named `name` lies anywhere below `dir`.
fn has_file(dir: &Path, name: &str) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => has_file(&path, name),
            Ok(_) => e.file_name() == name,
            Err(_) => false,
        }
    })
}

/// A `[[game]]` entry of a native game `id` whose target `games/<dir>/run.sh`
/// is made below `root`.
pub fn native(root: &Path, id: &str, name: &str, dir: &str) -> String {
    let target = root.join("games").join(dir).join("run.sh");
    put(&target, b"#!/bin/sh\n");
    format!(
        "\n[[game]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"native\"\n\
         target = \"{}\"\nprefix_mode = \"none\"\n",
        target.display()
    )
}

pub fn blocker_codes(e: &podstage_core::error::Error) -> Vec<Code> {
    assert_eq!(e.code, Code::Blocked, "{e}");
    let found: Vec<Blocker> = serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    found.iter().map(|b| b.code).collect()
}

#[test]
fn test_start_order() {
    covers!(
        "F-SES-01", "F-RUN-02", "R-RUN-01", "R-RUN-02", "R-RUN-09", "R-SES-01", "T-RUN-02",
        "T-RUN-11", "R-SAV-28"
    );
    let s = bare(52000);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    let game = native(&s.root(), "example-game", "Example Game", "example");
    s.config_with("steam = true", "", &game);
    let state_file = s.state_file("stream-a");
    let home = s.home("stream-a");
    let games = home.join(podstage_proto::session_files::paths::GAMES);
    s.runs_with(move |_| {
        // Everything before the run happened under the session lock, the
        // session files and the shortcuts are written, and the state names
        // the kept games of this start.
        assert!(locks::held_here(Some(&sid("stream-a"))));
        assert!(games.is_file(), "the games list before the run");
        assert!(
            has_file(&home, "shortcuts.vdf"),
            "the shortcuts before the run"
        );
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(state["kept"], serde_json::json!(["example-game"]));
        assert_eq!(state["container"], serde_json::Value::Null);
    });
    let lines = Lines::default();
    let started = s.start_req(&req("stream-a"), &lines).unwrap();
    assert_eq!(started.container, container_id(1));
    let all = lines.all();
    assert!(
        all.iter().any(|l| l.contains("no desktop Steam found")),
        "provisioning ran: {all:?}"
    );
    // The calls: one listing before the reservation, which also names the
    // session of the older install and which the provisioning judges too
    // (T-RUN-02), the arguments, the run, then only the watch's looks.
    let calls = s.podman_calls();
    let at = |word: &str| calls.iter().position(|c| c[0] == word).unwrap();
    let (ps, info, run) = (at("ps"), at("info"), at("run"));
    assert!(ps < info && info < run, "{calls:#?}");
    let before = &calls[..run];
    assert_eq!(
        before.iter().filter(|c| c[0] == "ps").count(),
        1,
        "{calls:#?}"
    );
    let inspects = before.iter().filter(|c| c[..2] == ["container", "inspect"]);
    assert_eq!(inspects.count(), 0, "{calls:#?}");
    let watch = &calls[run + 1..];
    assert_eq!(watch.len(), 5, "{watch:#?}");
    for look in watch {
        assert_eq!(look[..2], ["container", "inspect"]);
        assert_eq!(look.last().unwrap(), &container_id(1));
    }
    let run_cmd =
        s.w.run()
            .calls()
            .into_iter()
            .find(|c| c.program == "podman" && c.args.first().is_some_and(|a| a == "run"));
    assert_eq!(run_cmd.unwrap().timeout, Duration::from_secs(300));
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.container.as_deref(), Some(container_id(1).as_str()));
    // The state the surfaces poll shows it, from one listing of podman.
    let polled = s.podman_calls().len();
    let state = play::state(&s.ctx, Caller::Local, Vec::new()).unwrap();
    let poll = &s.podman_calls()[polled..];
    assert_eq!(poll.iter().filter(|c| c[0] == "ps").count(), 1, "{poll:#?}");
    assert_eq!(state.sessions.len(), 1);
    let session = &state.sessions[0];
    assert_eq!(session.sandbox.as_ref().unwrap().as_str(), "stream-a");
    assert_eq!(session.status, SessionStatus::Running);
    assert_eq!(session.since, Some(started.since));
    assert!(!session.login);
    assert_eq!(state.limits.running, 1);
    assert_eq!(state.sandboxes[0].status, PlayStatus::Running);
    assert_eq!(state.sandboxes[1].status, PlayStatus::Ready);
    assert_eq!(
        lifecycle::status_all(&s.ctx).unwrap()[0]
            .container
            .as_deref(),
        Some(container_id(1).as_str())
    );
}

#[test]
fn test_one_stamp_in_manifest_env_and_state() {
    covers!("R-RUN-03", "T-RUN-10", "R-SES-04", "T-RUN-02");
    let s = scene(52600);
    s.config_with(
        "preview_interval_s = 0\ndynamic_resolution = true",
        "",
        "\n[host]\nperf_metrics = true\n",
    );
    s.runs();
    let check = |since: u64| {
        assert_eq!(s.record("stream-a").unwrap().started, since);
        assert_eq!(s.games_json("stream-a")["started"], since);
        let share = s.ctx.paths.share_dir(&sid("stream-a")).join("session.json");
        let session: serde_json::Value = serde_json::from_slice(&fs::read(share).unwrap()).unwrap();
        assert_eq!(session["started"], since);
        let env = env_of(&s.last_run());
        let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(get("PS_STARTED"), Some(since.to_string()));
        // The preview interval reaches the app command, never the container.
        assert!(!format!("{env:?}").contains("PS_THUMBNAIL"), "{env:?}");
        (env, session["app"]["command"].to_string())
    };
    let first = s.start("stream-a").unwrap();
    assert_eq!(first.since, 1_800_000_000);
    let (env, app) = check(first.since);
    let has = |k: &str, v: &str| env.iter().any(|(key, val)| key == k && val == v);
    assert!(!app.contains("gamescopectl screenshot"), "{app}");
    assert!(has("PS_DYNAMIC_RES", "enabled"));
    assert!(has("PS_PERF_METRICS", "enabled"));
    // One listing before the run, the session of the older install in it:
    // one `ps` and no other look.
    let calls = s.podman_calls();
    let run = calls.iter().position(|c| c[0] == "run").unwrap();
    let before = &calls[..run];
    assert_eq!(before.iter().filter(|c| c[0] == "ps").count(), 1);
    let looks = before.iter().filter(|c| c[0] == "container").count();
    assert_eq!(looks, 0, "{before:#?}");

    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(first.since)).unwrap());
    s.config_with(
        "preview_interval_s = 7\ndynamic_resolution = false",
        "",
        "\n[host]\nperf_metrics = false\n",
    );
    s.w.advance(Duration::from_secs(60));
    let second = s.start("stream-a").unwrap();
    assert!(second.since > first.since);
    let (env, app) = check(second.since);
    let has = |k: &str, v: &str| env.iter().any(|(key, val)| key == k && val == v);
    assert!(app.contains("sleep 7"), "{app}");
    assert!(has("PS_DYNAMIC_RES", "disabled"));
    assert!(!env.iter().any(|(k, _)| k == "PS_PERF_METRICS"));
}

#[test]
fn test_two_sandboxes_start_in_parallel() {
    covers!("F-SES-01", "R-RUN-01");
    let s = scene(53200);
    // Each run waits until the other start reached its run too: a start
    // that held the admission lock through its long part would keep the
    // other one out, and both would wait here until the bound.
    let met = Arc::new((Mutex::new(0u32), Condvar::new()));
    s.runs_with(move |_| {
        let (count, cv) = &*met;
        let mut n = count.lock().unwrap();
        *n += 1;
        cv.notify_all();
        let (n, _) = cv
            .wait_timeout_while(n, Duration::from_secs(20), |n| *n < 2)
            .unwrap();
        assert!(*n >= 2, "the other start never reached podman run");
    });
    thread::scope(|t| {
        let a = t.spawn(|| s.start("stream-a"));
        let b = t.spawn(|| s.start("stream-b"));
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
    });
    let (listed, _) = lifecycle::listing(&s.ctx);
    let names: Vec<&str> = listed.iter().map(|i| i.sid.as_str()).collect();
    assert_eq!(names, ["stream-a", "stream-b"]);
}

#[test]
fn test_two_sandboxes_showing_shared_prefix_games_run_side_by_side() {
    // The prefix and lock folders of a shared prefix are guarded by the
    // prefix lock at launch, never by the rule between sessions.
    covers!("F-SES-01", "R-RUN-01");
    let s = scene(62800);
    let root = s.root();
    let game = |id: &str, name: &str, kind: &str| {
        let target = root.join("games").join(id).join("game.exe");
        put(&target, b"MZ");
        format!(
            "\n[[game]]\nid = \"{id}\"\nname = \"{name}\"\nkind = \"{kind}\"\n\
             target = \"{}\"\ncompat_tool = \"GE-Proton9-20\"\nprefix_mode = \"shared\"\n",
            target.display()
        )
    };
    let racer = game("demo-racer", "Demo Racer", "proton");
    let puzzle = game("demo-puzzle", "Demo Puzzle", "umu");
    s.runs();
    let both = |s: &Scene| {
        let a = s.start("stream-a").unwrap();
        let b = s.start("stream-b").unwrap();
        for name in ["stream-a", "stream-b"] {
            // The prefix folders are recorded as the lock's, the lock
            // folder (bound read-only) not at all.
            let record = s.record(name).unwrap();
            let writes = record.writes.unwrap();
            let ours = |p: &std::path::PathBuf| {
                p.starts_with(s.ctx.paths.locks_dir()) || p.starts_with(s.ctx.paths.games_dir())
            };
            assert!(!writes.iter().any(ours), "{name}: {writes:?}");
            let prefixes = record.prefixes;
            assert!(!prefixes.is_empty(), "{name}");
            assert!(
                prefixes
                    .iter()
                    .all(|p| p.starts_with(s.ctx.paths.games_dir())),
                "{name}: {prefixes:?}"
            );
        }
        assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(a.since)).unwrap());
        assert!(lifecycle::stop(&s.ctx, &sid("stream-b"), Some(b.since)).unwrap());
    };
    // One game both sandboxes show.
    s.config_with("", "", &racer);
    both(&s);
    // Two games, each hidden from the other sandbox.
    s.config_with(
        "hidden_games = [\"demo-puzzle\"]",
        "hidden_games = [\"demo-racer\"]",
        &format!("{racer}{puzzle}"),
    );
    s.w.advance(Duration::from_secs(60));
    both(&s);
}

#[test]
fn test_a_desktop_prefix_inside_another_sessions_writable_mount_refuses() {
    // A plain writable mount writes without the prefix lock: a desktop
    // prefix inside it is a folder two sessions write, in either order.
    covers!("F-SES-01", "F-SES-06", "R-RUN-01");
    let s = scene(51200);
    let root = s.root();
    let games = root.join("Games");
    let prefix = games.join("umu/x");
    fs::create_dir_all(&prefix).unwrap();
    let target = root.join("games/demo-puzzle/game.exe");
    put(&target, b"MZ");
    let puzzle = format!(
        "\n[[game]]\nid = \"demo-puzzle\"\nname = \"Demo Puzzle\"\nkind = \"umu\"\n\
         target = \"{}\"\ncompat_tool = \"GE-Proton9-20\"\nprefix_mode = \"desktop\"\n\
         prefix_path = \"{}\"\n",
        target.display(),
        prefix.display()
    );
    s.config_with(
        &format!(
            "extra_mounts = [\"{}:rw\"]\nhidden_games = [\"demo-puzzle\"]",
            games.display()
        ),
        "",
        &puzzle,
    );
    s.runs();
    let a = s.start("stream-a").unwrap();
    let e = s.start("stream-b").unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::SharedRwPath]);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(a.since)).unwrap());
    // The other order: the prefix is in the running session's record.
    s.w.advance(Duration::from_secs(60));
    let b = s.start("stream-b").unwrap();
    assert!(s.record("stream-b").unwrap().prefixes.contains(&prefix));
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::SharedRwPath]);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-b"), Some(b.since)).unwrap());
}

#[test]
fn test_run_uses_its_own_scope_under_a_unit() {
    covers!("R-RUN-18", "T-RUN-14");
    const SCOPE: [&str; 7] = [
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        "--slice=podstageforwarder.slice",
        "--",
        "podman",
    ];
    let mut s = scene(53800);
    s.ctx.paths.under_unit = true;
    let mut prefix = SCOPE.to_vec();
    prefix.push("run");
    s.runs_on("systemd-run", &prefix, "running", |_| {});
    s.start("stream-a").unwrap();
    let calls = s.w.run().calls();
    let scoped: Vec<_> = calls
        .iter()
        .filter(|c| c.program == "systemd-run")
        .map(args_of)
        .collect();
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0][..7], SCOPE);
    assert_eq!(scoped[0][7], "run");
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));

    // Without systemd-run the run goes plain.
    let mut s = scene(53800);
    s.ctx.paths.under_unit = true;
    s.w.run().on("systemd-run", Vec::<&str>::new()).not_found();
    s.runs();
    s.start("stream-a").unwrap();
    let programs: Vec<String> =
        s.w.run()
            .calls()
            .iter()
            .filter(|c| c.program == "systemd-run" || c.args.first().is_some_and(|a| a == "run"))
            .map(|c| c.program.to_string_lossy().into_owned())
            .collect();
    assert_eq!(programs, ["systemd-run", "podman"]);

    // Outside a unit the run is plain.
    let s = scene(53800);
    s.runs();
    s.start("stream-a").unwrap();
    assert!(s.w.run().calls().iter().all(|c| c.program != "systemd-run"));
}

#[test]
fn test_dropped_game_is_neither_mounted_nor_autostarted() {
    covers!("R-RUN-02", "F-GRN-09", "R-SAV-28");
    let s = scene(54400);
    let root = s.root();
    let racer = root.join("games/racer/racer.exe");
    put(&racer, b"MZ");
    let games = format!(
        "{}\n[[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"proton\"\n\
         target = \"{}\"\ncompat_tool = \"GE-Proton9-20\"\nprefix_mode = \"shared\"\n\
         host_lock = \"racer\\\\.exe --online\"\n",
        native(&root, "example-game", "Example Game", "example"),
        racer.display()
    );
    s.config_with("autostart_game = \"demo-racer\"", "", &games);
    s.procs
        .add_complete(2001, "racer.exe")
        .cmdline([racer.to_str().unwrap(), "--online"]);
    s.runs();
    // Unforced, the desktop process blocks the start before anything.
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::HostLock]);
    assert!(s.record("stream-a").is_none());
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));
    // Forced, the game is left out of everything after the leave-out.
    let mut forced = req("stream-a");
    forced.force = true;
    s.start_req(&forced, &Lines::default()).unwrap();
    let list = s.games_json("stream-a");
    assert_eq!(list["autostart"], "");
    assert_eq!(list["games"][0]["id"], "example-game");
    assert_eq!(list["games"][0]["reason"], "");
    assert_eq!(list["games"][1]["id"], "demo-racer");
    assert_ne!(list["games"][1]["reason"], "");
    assert_eq!(s.record("stream-a").unwrap().kept, ["example-game"]);
    let args = s.last_run();
    let volumes: Vec<&String> = args
        .windows(2)
        .filter(|w| w[0] == "-v")
        .map(|w| &w[1])
        .collect();
    let shared = s.ctx.paths.games_dir().join("demo-racer");
    let mounted = |p: &Path| volumes.iter().any(|v| v.starts_with(p.to_str().unwrap()));
    assert!(mounted(&root.join("games/example")), "{volumes:#?}");
    assert!(!mounted(&root.join("games/racer")), "{volumes:#?}");
    assert!(!mounted(&shared), "{volumes:#?}");
}

#[test]
fn test_a_umu_game_on_a_missing_desktop_prefix_is_left_out() {
    covers!("R-RUN-02", "F-GRN-09");
    // Without the folder, and with it: a Wine prefix as it is, no `pfx/`.
    for (port, there) in [(54800, false), (55100, true)] {
        let s = scene(port);
        let root = s.root();
        let target = root.join("games/quest/quest.exe");
        put(&target, b"MZ");
        let prefix = root.join("desktop/quest-prefix");
        if there {
            fs::create_dir_all(&prefix).unwrap();
        }
        let games = format!(
            "{}\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"umu\"\n\
             target = \"{}\"\nprefix_mode = \"desktop\"\nprefix_path = \"{}\"\n",
            native(&root, "example-game", "Example Game", "example"),
            target.display(),
            prefix.display()
        );
        s.config_with("", "", &games);
        s.runs();
        s.start("stream-a").unwrap();
        let kept = s.record("stream-a").unwrap().kept;
        assert_eq!(kept.contains(&"sample-quest".to_owned()), there, "{kept:?}");
        let reason = s.games_json("stream-a")["games"][1]["reason"].clone();
        assert_eq!(reason == "", there, "{reason}");
    }
}

/// A game whose save pair names a session side the session does not have
/// (`~` is the host home) is left out of the start with the way to write
/// the sandbox home: the launcher shows it unstartable with that reason,
/// never as a game whose saves are in sync. Its host folder stays as it is.
/// With save sync off nothing is bound, and such a pair keeps no game out.
#[test]
fn test_a_save_pair_out_of_the_session_leaves_its_game_out() {
    covers!("R-SAV-22", "R-RUN-02");
    let s = scene(55200);
    let root = s.root();
    let host = root.join("host-saves/racer");
    put(&host.join("slot.sav"), b"host");
    let pair = |host: &Path, game: &str| {
        format!(
            "[[game.saves]]\nhost = \"{}\"\nsandbox = \"~/.local/share/{game}\"\n",
            host.display()
        )
    };
    let games = format!(
        "{}{}{}{}save_sync = false\n{}",
        native(&root, "example-game", "Example Game", "example"),
        native(&root, "demo-racer", "Demo Racer", "racer"),
        pair(&host, "demo-racer"),
        native(&root, "sample-quest", "Sample Quest", "quest"),
        pair(&root.join("host-saves/quest"), "sample-quest"),
    );
    s.config_with("", "", &games);
    s.runs();
    s.start("stream-a").unwrap();
    assert_eq!(
        s.record("stream-a").unwrap().kept,
        ["example-game", "sample-quest"]
    );
    let all = s.games_json("stream-a");
    let racer = all["games"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "demo-racer");
    let listed = racer.unwrap().clone();
    let reason = listed["reason"].as_str().unwrap_or_default().to_owned();
    assert!(
        reason.contains("write ${SANDBOX_HOME}/.local/share/demo-racer for the sandbox home"),
        "{reason}"
    );
    assert_eq!(listed["vault"], "", "{listed}");
    assert_eq!(fs::read(host.join("slot.sav")).unwrap(), b"host");
}

#[test]
fn test_a_running_session_is_judged_by_its_start() {
    // A patch while a session runs applies at its next start.
    covers!("R-RUN-01", "F-RUN-02");
    let s = scene(55000);
    s.config("library_rw = true", "");
    s.runs();
    s.start("stream-a").unwrap();
    let record = s.record("stream-a").unwrap();
    assert!(record.library_rw);
    assert!(
        record
            .writes
            .as_ref()
            .unwrap()
            .contains(&s.home("stream-a"))
    );
    s.config("library_rw = false", "");
    let e = s.start("stream-b").unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::LibraryRwExclusive]);
    let check = play::start_check(&s.ctx, Caller::Local, req("stream-b")).unwrap();
    let codes: Vec<Code> = check.blockers.iter().map(|b| b.code).collect();
    assert_eq!(codes, [Code::LibraryRwExclusive]);
}

#[test]
fn test_folders_another_session_writes_count_for_the_link_check() {
    // What a running session's state names as written counts
    // beside the config, a folder a patch took out of the config too.
    covers!("R-RUN-20");
    let s = scene(62200);
    let root = s.root();
    let shared = root.join("shared");
    let target = root.join("elsewhere");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, shared.join("X")).unwrap();
    let x = shared.join("X");
    s.config(&format!("extra_mounts = [\"{}\"]", x.display()), "");
    s.runs();
    let mounted = |s: &Scene| s.last_run().iter().any(|a| a.contains("shared/X"));
    // Nobody writes `shared`: the link is the user's own.
    let first = s.start("stream-a").unwrap();
    assert!(mounted(&s));
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(first.since)).unwrap());
    // stream-b runs and started writing `shared`.
    s.running("stream-b", &container_id(80));
    s.plant(
        "stream-b",
        "b-owner",
        1_799_999_000,
        Some(&container_id(80)),
    );
    let mut theirs = s.record("stream-b").unwrap();
    theirs.writes = Some(vec![shared.clone()]);
    podstage_core::session::state::save(&s.ctx, &sid("stream-b"), &theirs).unwrap();
    let lines = Lines::default();
    let second = s.start_req(&req("stream-a"), &lines).unwrap();
    assert!(!mounted(&s));
    let want = format!(
        "{} is not mounted: a link inside {} leads through it",
        x.display(),
        shared.display()
    );
    assert!(lines.all().contains(&want), "{:?}", lines.all());
    // A prefix folder it writes under the prefix lock counts the same.
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(second.since)).unwrap());
    theirs.writes = Some(Vec::new());
    theirs.prefixes = vec![shared.clone()];
    podstage_core::session::state::save(&s.ctx, &sid("stream-b"), &theirs).unwrap();
    s.w.advance(Duration::from_secs(60));
    let lines = Lines::default();
    s.start_req(&req("stream-a"), &lines).unwrap();
    assert!(!mounted(&s));
    assert!(lines.all().contains(&want), "{:?}", lines.all());
}
