//! The save commands, the status and the candidates as the surfaces call
//! them (F-SAV-04, F-SAV-07, F-SAV-08, R-SAV-17 to R-SAV-20). A session's
//! engine is answered by the engine of this process through the fake
//! `podman exec`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::ops::saves as ops;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::saves::engine::{self, parse_keep};
use podstage_core::saves::vault::Vault;
use podstage_core::saves::{reconcile, watch};
use podstage_proto::Code;
use podstage_proto::api::{
    SaveAction, SaveCandidatesRequest, SaveCommand, SaveLock, SaveScope, Side, VaultStatus,
};
use podstage_proto::session_files::VaultPair;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::bench::{files, tree};
use crate::plan_rules::host_home;
use crate::support::*;

const RACER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "proton"
target = "/srv/games/racer/racer.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "shared"
host_lock = "racer\\.exe --online"
[[game.saves]]
host = "~/racer"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Racer"
"#;

const SAVES: &str = r#"
[[game.saves]]
host = "~/saves/example"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
"#;

pub fn bytes_below(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push((e.path(), fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

pub fn state(vault: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(vault.join("state.json")).unwrap()).unwrap()
}

/// The fake `podman exec` runs the session's engine command in this
/// process, on the paths as given.
pub fn engine_answers(f: &Fix) {
    let ctx: Ctx = f.ctx();
    f.w.run().on("podman", ["exec"]).answer_with(move |cmd| {
        let a: Vec<String> = cmd
            .args
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let at = a.iter().position(|x| x == "saves").unwrap();
        let done = match a[at + 1].as_str() {
            "reconcile" => Ok(reconcile::explicit(&ctx, &watch::roots(&a[at + 2]), &[]).lines),
            action => Vault::open(Path::new(&a[at + 2])).and_then(|v| match action {
                "resolve" => engine::resolve(&ctx, &v, parse_keep(&a[at + 3])?).map(|o| o.lines),
                _ => engine::restore(&ctx, &v, &a[at + 3]).map(|o| o.lines),
            }),
        };
        match done {
            Ok(lines) => Outcome::Ran {
                status: 0,
                out: lines.join("\n"),
                err: String::new(),
                truncated: false,
            },
            Err(e) => Outcome::Ran {
                status: 1,
                out: String::new(),
                err: e.detail,
                truncated: false,
            },
        }
    });
}

pub fn execs(f: &Fix) -> usize {
    f.w.run()
        .calls()
        .iter()
        .filter(|c| c.args.first().is_some_and(|a| a == "exec"))
        .count()
}

#[test]
fn test_resolve_refused_while_the_game_runs_on_the_desktop() {
    covers!("F-SAV-07", "R-SAV-17", "R-SAV-19");
    let f = fix(RACER);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("demo-racer"));
    let vault = f.data().join("saves/_shared/demo-racer");
    put(&vault.join("lock"), "");
    put(
        &vault.join("pairs.json"),
        "[{\"host\": \"/x\", \"sandbox\": \"/y\"}]\n",
    );
    put(
        &vault.join("state.json"),
        "{\"pairs\": {\"0\": {\"status\": \"conflict\"}}}",
    );
    put(
        &vault.join("snapshots/20270115T080000Z-host-conflict/0/a.sav"),
        "1",
    );
    f.w.procs().add_complete(2001, "racer.exe").cmdline([
        "/srv/games/racer/racer.exe",
        "--online",
        "",
    ]);
    let before = bytes_below(&vault);
    let e = ops::resolve(&ctx, Caller::Local, &a, &game, "host").unwrap_err();
    assert_eq!(e.code, Code::SaveRefused, "{e:?}");
    assert_eq!(
        e.detail,
        "Demo Racer runs on the desktop (pid 2001); quit it first"
    );
    assert_eq!(bytes_below(&vault), before, "nothing written");
    assert_eq!(execs(&f), 0, "nothing run in a session");
    let e = ops::resolve(&ctx, Caller::Local, &a, &game, "both").unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    // Off the desktop, the session stopped: recorded for the next start.
    f.w.procs().remove(2001);
    let cmd = SaveCommand {
        action: SaveAction::Resolve,
        arg: Some("host".into()),
    };
    let said = ops::command(&ctx, Caller::Local, &a, &game, cmd).unwrap();
    assert_eq!(
        said.message,
        "Demo Racer: keeping host, applies at the next session start."
    );
    assert_eq!(state(&vault)["pending_resolution"], "host");
    let e = ops::restore(
        &ctx,
        Caller::Local,
        &a,
        &game,
        "20270115T080000Z-host-conflict",
    )
    .unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (
            Code::SaveRefused,
            "the session is not running; start the session first"
        )
    );
    let e = ops::restore(&ctx, Caller::Local, &a, &game, "20270101T000000Z-host-x").unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    // The prefix lock held by a session: busy, nothing recorded.
    let _held = game_holds(&ctx, &f.s("demo-racer"));
    let e = ops::resolve(&ctx, Caller::Local, &a, &game, "sandbox").unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (Code::LockBusy, "Demo Racer runs in another session")
    );
    assert_eq!(state(&vault)["pending_resolution"], "host");
    drop(_held);
    // No pairs, sync off.
    f.write_config(&RACER.replace("[[game.saves]]", "save_sync = false\n[[game.saves]]"));
    let e = ops::sync(&ctx, Caller::Local, &a, &game).unwrap_err();
    assert_eq!(e.code, Code::SaveSyncOff);
    f.write_config(&RACER[..RACER.find("[[game.saves]]").unwrap()]);
    let e = ops::sync(&ctx, Caller::Local, &a, &game).unwrap_err();
    assert_eq!(e.code, Code::NoSaves);
}

#[test]
fn test_resolve_while_stopped_refuses_under_a_held_prefix_lock() {
    covers!("R-SAV-19");
    let f = fix(RACER);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("demo-racer"));
    let vault = f.data().join("saves/_shared/demo-racer");
    put(&vault.join("lock"), "");
    put(
        &vault.join("pairs.json"),
        "[{\"host\": \"/x\", \"sandbox\": \"/y\"}]\n",
    );
    put(
        &vault.join("state.json"),
        "{\"pairs\": {\"0\": {\"status\": \"conflict\"}}}",
    );
    // A game runs on the shared prefix in some session: the stopped
    // sandbox's resolve records nothing, through the entry every surface
    // calls.
    let held = game_holds(&ctx, &f.s("demo-racer"));
    let before = bytes_below(&vault);
    let e = ops::resolve(&ctx, Caller::Local, &a, &game, "sandbox").unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (Code::LockBusy, "Demo Racer runs in another session")
    );
    assert_eq!(bytes_below(&vault), before, "nothing written");
    assert!(state(&vault).get("pending_resolution").is_none());
    drop(held);
    // Free again: recorded.
    ops::resolve(&ctx, Caller::Local, &a, &game, "sandbox").unwrap();
    assert_eq!(state(&vault)["pending_resolution"], "sandbox");
}

#[test]
fn test_resolve_and_restore_run_in_the_running_session() {
    covers!("F-SAV-07", "R-SAV-18", "R-SAV-20", "F-SAV-04");
    let f = fix(&format!("{EXAMPLE}{SAVES}"));
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    let vault = f.data().join("saves/stream-a/example-game");
    let (host, sandbox) = (f.root().join("bound/host"), f.root().join("bound/sandbox"));
    put(&vault.join("lock"), "");
    let pair = VaultPair {
        host: host.display().to_string(),
        sandbox: sandbox.display().to_string(),
        host_real: Some(host.display().to_string()),
        lock: None,
    };
    fs::write(
        vault.join("pairs.json"),
        serde_json::to_vec(&[pair]).unwrap(),
    )
    .unwrap();
    put(&host.join("a.sav"), "host");
    put(&sandbox.join("a.sav"), "sandbox");
    // A conflict; the runner (no such process) left its marker.
    engine::pre(&ctx, &Vault::open(&vault).unwrap(), "example-game", 4242).unwrap();
    assert_eq!(state(&vault)["pairs"]["0"]["status"], "conflict");
    f.session_runs("stream-a");
    engine_answers(&f);
    let said = ops::resolve(&ctx, Caller::Local, &a, &game, "sandbox").unwrap();
    assert!(
        said.message.contains("pair 0: kept sandbox"),
        "{}",
        said.message
    );
    assert_eq!(files(&host).unwrap(), tree(&[("a.sav", "sandbox")]));
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert_eq!(st.status, VaultStatus::Synced);
    assert!(st.running.is_none(), "the stale marker was posted first");
    let snap = st
        .snapshots
        .iter()
        .find(|s| s.side == Some(Side::Host))
        .unwrap()
        .name
        .clone();
    ops::restore(&ctx, Caller::Local, &a, &game, &snap).unwrap();
    assert_eq!(files(&host).unwrap(), tree(&[("a.sav", "host")]));
    // No open conflict: resolve refuses before anything runs.
    let ran = execs(&f);
    let e = ops::resolve(&ctx, Caller::Local, &a, &game, "host").unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (Code::SaveRefused, "Example Game: no open save conflict")
    );
    assert_eq!(execs(&f), ran);
    // A game running in the session: refused after the reconcile.
    engine::pre(&ctx, &Vault::open(&vault).unwrap(), "example-game", 4242).unwrap();
    f.w.procs()
        .add_complete(700, "game.exe")
        .environ([(podstage_core::saves::liveness::GAME_ENV, "example-game")]);
    let e = ops::sync(&ctx, Caller::Local, &a, &game).unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (
            Code::SaveRefused,
            "Example Game runs in the session; quit it first"
        )
    );
}

#[test]
fn test_status_names_the_session_that_holds_the_save_lock() {
    covers!("F-SAV-04");
    let f = fix(&format!("{EXAMPLE}{SAVES}"));
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert_eq!(st.save_lock, None);
    assert_eq!(
        (st.status, st.scope),
        (VaultStatus::New, SaveScope::Sandbox)
    );
    assert_eq!(st.sandbox, Some(a.clone()));
    assert_eq!(st.pairs[0].host, "~/saves/example");
    assert_eq!(
        (st.pairs[0].missing.as_str(), st.pairs[0].status),
        ("create", VaultStatus::New)
    );
    let file = f.data().join("locks/save-example-game.lock");
    put(&file, "");
    let holder = File::open(&file).unwrap();
    holder.lock().unwrap();
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert_eq!(
        st.save_lock,
        Some(SaveLock { sandbox: None }),
        "held, no record"
    );
    let record = ctx
        .paths
        .share_dir(&sid("stream-b"))
        .join("app/locks/save-example-game.json");
    put(
        &record,
        &json!({"game": "example-game", "session": "stream-b", "since": "2027-01-15T08:00:00+0100", "pid": 77})
            .to_string(),
    );
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert_eq!(
        st.save_lock,
        Some(SaveLock {
            sandbox: Some(sid("stream-b"))
        })
    );
    let e = ops::sync(&ctx, Caller::Local, &a, &game).unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (Code::LockBusy, "Example Game runs in stream-b")
    );
    holder.unlock().unwrap();
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert_eq!(st.save_lock, None, "a record of a free lock names nobody");
    // A vault state that does not read is a problem, never "new".
    put(
        &f.data().join("saves/stream-a/example-game/state.json"),
        "{broken",
    );
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert!(
        st.problems.iter().any(|p| p.contains("state.json")),
        "{:?}",
        st.problems
    );
}

fn stamp(path: &Path, secs: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn test_candidates() {
    covers!("F-SAV-08");
    let f = fix(EXAMPLE);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("example-game"));
    let p = f.p("stream-a", "example-game");
    make_prefix(&p, "own");
    let user = p.join("pfx/drive_c/users/steamuser");
    for (rel, secs) in [
        ("Saved Games/Sample/a.sav", 1_700_000_300),
        ("Documents/Example Game/s1.dat", 1_700_000_100),
        ("Documents/Example Game/sub/s2.dat", 1_700_000_200),
        ("AppData/Local/Temp/x.tmp", 1_700_000_900),
        ("AppData/Roaming/winetricks/x", 1_700_000_900),
        ("AppData/LocalLow/NVIDIA/cache", 1_700_000_900),
    ] {
        put(&user.join(rel), "1234");
        stamp(&user.join(rel), secs);
    }
    fs::create_dir_all(user.join("Documents/Empty")).unwrap();
    let elsewhere = f.root().join("elsewhere");
    put(&elsewhere.join("big.sav"), "x");
    std::os::unix::fs::symlink(&elsewhere, user.join("Documents/Linked")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, user.join("Documents/Example Game/ln")).unwrap();
    let req = SaveCandidatesRequest::default();
    ops::check_candidates(&ctx, &Caller::Local, &a, &game, &req).unwrap();
    let got = ops::candidates(&ctx, &Caller::Local, &a, &game, &req)
        .unwrap()
        .candidates;
    let appid = f.game("example-game").appid();
    let rows: Vec<(&str, u64, u64, Option<u64>)> = got
        .iter()
        .map(|c| (c.rel.as_str(), c.files, c.size, c.newest))
        .collect();
    assert_eq!(
        rows,
        [
            ("Saved Games/Sample", 1, 4, Some(1_700_000_300)),
            ("Documents/Example Game", 2, 8, Some(1_700_000_200))
        ]
    );
    assert_eq!(got[0].side, Side::Sandbox);
    assert_eq!(got[0].shown, format!("compatdata/{appid}/pfx"));
    assert_eq!(
        got[0].sandbox,
        "${PREFIX}/drive_c/users/steamuser/Saved Games/Sample"
    );
    assert_eq!(got[0].host, None);
    // A host prefix named by its drive_c.
    let host_pfx = host_home(&f).join("Games/demo");
    put(
        &host_pfx.join("drive_c/users/me/Documents/Demo/d.sav"),
        "12",
    );
    let req = SaveCandidatesRequest {
        prefix: Some(host_pfx.join("drive_c").display().to_string()),
    };
    let got = ops::candidates(&ctx, &Caller::Local, &a, &game, &req)
        .unwrap()
        .candidates;
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].side, got[0].shown.as_str()),
        (Side::Host, "~/Games/demo")
    );
    assert_eq!(
        got[0].host.as_deref(),
        Some("~/Games/demo/drive_c/users/me/Documents/Demo")
    );
    // No Wine prefix: a field error; outside a device's reach: forbidden.
    let req = SaveCandidatesRequest {
        prefix: Some(elsewhere.display().to_string()),
    };
    let e = ops::check_candidates(&ctx, &Caller::Local, &a, &game, &req).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e:?}");
    let req = SaveCandidatesRequest {
        prefix: Some("/srv/other/prefix".into()),
    };
    let device = Caller::Device(podstage_proto::DeviceId::parse("0a1b2c3d").unwrap());
    let e = ops::check_candidates(&ctx, &device, &a, &game, &req).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e:?}");
}

/// A pair whose session side the session does not have is never
/// "synced", whatever the vault agreed before: the pair and the whole read
/// `problem` with the reason, a pair the session has keeps its word, and
/// reading the status touches neither the vault nor the host folder.
#[test]
fn test_status_of_a_pair_out_of_the_session_is_a_problem() {
    covers!("F-SAV-04", "R-SAV-22");
    let f = fix(r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "native"
target = "/srv/games/racer/racer.sh"
prefix_mode = "none"
[[game.saves]]
host = "~/saves/racer"
sandbox = "~/.local/share/demo-racer"
[[game.saves]]
host = "~/saves/racer-two"
sandbox = "${SANDBOX_HOME}/Saves/Racer"
"#);
    let (ctx, a, game) = (f.ctx(), sid("stream-a"), gid("demo-racer"));
    let home = host_home(&f);
    put(&home.join("saves/racer/slot.sav"), "host");
    let vault = f.data().join("saves/stream-a/demo-racer");
    put(&vault.join("lock"), "");
    put(
        &vault.join("pairs.json"),
        "[{\"host\": \"/x\", \"sandbox\": \"/y\"}, {\"host\": \"/x2\", \"sandbox\": \"/y2\"}]\n",
    );
    put(
        &vault.join("state.json"),
        "{\"pairs\": {\"0\": {\"status\": \"synced\", \"manifest\": {}}, \
         \"1\": {\"status\": \"synced\", \"manifest\": {}}}, \"last_sync\": 1800000000}",
    );
    let (vault_before, host_before) = (bytes_below(&vault), bytes_below(&home.join("saves")));
    let st = ops::status(&ctx, Caller::Local, &a, &game).unwrap();
    assert_eq!(st.status.as_str(), "problem");
    assert_eq!(st.pairs[0].status.as_str(), "problem");
    assert_eq!(st.pairs[1].status, VaultStatus::Synced);
    assert_eq!(
        st.problems,
        [format!(
            "game 'demo-racer', save folder 1: {}/.local/share/demo-racer is not in the \
             session, which has only the sandbox home and the folders it mounts; ~ is the \
             host home; write ${{SANDBOX_HOME}}/.local/share/demo-racer for the sandbox home",
            home.display()
        )]
    );
    assert_eq!(bytes_below(&vault), vault_before);
    assert_eq!(bytes_below(&home.join("saves")), host_before);
}
