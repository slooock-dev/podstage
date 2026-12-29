//! The in-session roles of the binary: hidden outside a session, reached
//! by their command lines.

use std::process::Command;
use std::sync::{PoisonError, RwLock, RwLockReadGuard};

#[path = "insession/helpers.rs"]
mod helpers;

use podstage_testkit::covers;

fn podstage() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_podstage"));
    cmd.env_remove("PS_SESSION");
    cmd
}

/// A process of this user whose environment cannot be read counts as a
/// possible holder of a marked game that records no process tree
/// (`liveness::alive`), so a reconcile beside another test's process posts
/// nothing. The tests here that start processes hold this lock shared; the
/// reconcile test holds it alone.
static PROCS: RwLock<()> = RwLock::new(());

fn procs_shared() -> RwLockReadGuard<'static, ()> {
    PROCS.read().unwrap_or_else(PoisonError::into_inner)
}

fn help(session: Option<&str>) -> String {
    let mut cmd = podstage();
    cmd.arg("--help");
    if let Some(sid) = session {
        cmd.env("PS_SESSION", sid);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The in-session roles are listed only inside a session, and run in
/// either case.
#[test]
fn test_in_session_roles_hidden_outside_a_session() {
    let _procs = procs_shared();
    covers!("F-GRN-01", "F-DOC-07");
    let outside = help(None);
    let inside = help(Some("stream-a"));
    for role in [
        "game-run",
        "saves",
        "healthcheck",
        "perf-probe",
        "touch-pin",
        "launch-when-ready",
    ] {
        assert!(!outside.contains(role), "{role} listed outside:\n{outside}");
        assert!(inside.contains(role), "{role} missing inside:\n{inside}");
    }
    assert!(outside.contains("serve"));
}

/// `launch-when-ready` refuses an id that is no Steam id with exit 2
/// before it looks at Steam.
#[test]
fn test_launch_when_ready_refuses_a_bad_id() {
    let _procs = procs_shared();
    covers!("F-IMG-04");
    let home = tempfile::tempdir().unwrap();
    let out = podstage()
        .args(["launch-when-ready", "12a4"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("bad game id"));
}

/// `podstage game-run <id> [-- chain]` is the one start path: a bad id
/// and a missing games list are refusals with exit 2.
#[test]
fn test_game_run_refusals() {
    let _procs = procs_shared();
    covers!("F-GRN-01", "F-GRN-02");
    let home = tempfile::tempdir().unwrap();
    let out = podstage()
        .args(["game-run", "Not An Id", "--", "/bin/true"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "podstage: no such game: Not An Id\n"
    );
    let out = podstage()
        .args(["game-run", "example-game", "--", "/bin/true"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.starts_with("podstage: cannot read the game list "),
        "{err}"
    );
    let out = podstage().args(["saves", "post"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "clap usage error: {out:?}");
}

/// A vault `<root>/saves/<sandbox>/example-game` with one pair, its lock
/// and the marker of a runner that is gone; returns the vault.
fn marked_vault(root: &std::path::Path, sandbox: &str) -> std::path::PathBuf {
    let vault = root.join("data/saves").join(sandbox).join("example-game");
    let (host, side) = (
        root.join(sandbox).join("host"),
        root.join(sandbox).join("sandbox"),
    );
    for dir in [&vault, &host, &side] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(host.join("a.sav"), "1").unwrap();
    std::fs::write(side.join("a.sav"), "1").unwrap();
    std::fs::write(vault.join("lock"), "").unwrap();
    std::fs::write(
        vault.join("pairs.json"),
        format!(
            "[{{\"host\": \"{}\", \"sandbox\": \"{}\"}}]",
            host.display(),
            side.display()
        ),
    )
    .unwrap();
    let mut gone = Command::new("true").spawn().unwrap();
    let pid = gone.id().to_string();
    gone.wait().unwrap();
    let out = podstage()
        .arg("saves")
        .arg("pre")
        .arg(&vault)
        .args(["--pid", &pid, "--game", "example-game"])
        .env("HOME", root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(marked(&vault));
    vault
}

fn marked(vault: &std::path::Path) -> bool {
    std::fs::read_to_string(vault.join("state.json"))
        .unwrap()
        .contains("\"pid\"")
}

/// Why liveness may hold `vault`'s game for alive: its state, and this
/// user's processes that carry the game marker or cannot be read.
fn liveness_evidence(vault: &std::path::Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let mut out = format!(
        "state.json: {:?}\n",
        std::fs::read_to_string(vault.join("state.json"))
    );
    let own = std::fs::metadata("/proc/self").unwrap().uid();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if entry.metadata().is_ok_and(|m| m.uid() != own) {
            continue;
        }
        let mut read = |file: &str| {
            std::fs::read(entry.path().join(file))
                .map_err(|e| out += &format!("pid {pid}: {file} unreadable: {:?}\n", e.kind()))
                .unwrap_or_default()
        };
        read("status");
        let (environ, cmdline) = (read("environ"), read("cmdline"));
        for var in environ.split(|b| *b == 0) {
            if let Some(value) = var.strip_prefix(b"PODSTAGE_SAVES_GAME=") {
                out += &format!(
                    "pid {pid}: PODSTAGE_SAVES_GAME={} cmdline {:?}\n",
                    String::from_utf8_lossy(value),
                    String::from_utf8_lossy(&cmdline)
                );
            }
        }
    }
    out
}

/// `podstage saves watch` posts the vaults below `PS_SAVES_VAULT` whose
/// game is gone, and no other vault.
#[test]
fn test_saves_watch_posts_the_bound_vaults() {
    let _procs = procs_shared();
    covers!("R-SAV-15");
    let t = tempfile::tempdir().unwrap();
    let (bound, other) = (
        marked_vault(t.path(), "stream-a"),
        marked_vault(t.path(), "stream-b"),
    );
    let mut watcher = podstage()
        .args(["saves", "watch"])
        .env("HOME", t.path())
        .env("PS_SAVES_VAULT", bound.parent().unwrap())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = podstage_testkit::wait::deadline();
    while marked(&bound) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    watcher.kill().unwrap();
    watcher.wait().unwrap();
    assert!(!marked(&bound), "the bound vault was posted");
    assert!(marked(&other), "a vault not bound is left as it is");
}

/// `podstage saves reconcile <roots>` runs on roots anchored on
/// `PS_SAVES_VAULT` only: another vault, or a path through `..`, refuses
/// with nothing written.
#[test]
fn test_saves_reconcile_runs_on_bound_vaults_only() {
    let _alone = PROCS.write().unwrap_or_else(PoisonError::into_inner);
    covers!("R-SAV-16");
    let t = tempfile::tempdir().unwrap();
    let (bound, other) = (
        marked_vault(t.path(), "stream-a"),
        marked_vault(t.path(), "stream-b"),
    );
    let root = bound.parent().unwrap();
    let dotted = root.join("../stream-b/example-game");
    for refused in [other.as_path(), dotted.as_path()] {
        let before = std::fs::read(other.join("state.json")).unwrap();
        let out = podstage()
            .arg("saves")
            .arg("reconcile")
            .arg(refused)
            .env("HOME", t.path())
            .env("PS_SAVES_VAULT", root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("is no vault this session was given"),
            "{out:?}"
        );
        assert_eq!(std::fs::read(other.join("state.json")).unwrap(), before);
    }
    let out = podstage()
        .arg("saves")
        .arg("reconcile")
        .arg(&bound)
        .env("HOME", t.path())
        .env("PS_SAVES_VAULT", root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("post pair 0"),
        "{out:?}\n{}",
        liveness_evidence(&bound)
    );
    assert!(!marked(&bound));
}

/// `podstage saves watch` with no vault, or a vault root with nothing in
/// it, keeps running: the entrypoint starts it once per session, and an
/// early exit would end save sync for the session without a word.
#[test]
fn test_saves_watch_stays_up_with_nothing_to_watch() {
    let _procs = procs_shared();
    covers!("R-SAV-15");
    let t = tempfile::tempdir().unwrap();
    let empty = t.path().join("data/saves/stream-a");
    std::fs::create_dir_all(&empty).unwrap();
    for vaults in [None, Some(empty.as_path())] {
        let mut cmd = podstage();
        cmd.args(["saves", "watch"])
            .env("HOME", t.path())
            .env_remove("PS_SAVES_VAULT")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(root) = vaults {
            cmd.env("PS_SAVES_VAULT", root);
        }
        let mut watcher = cmd.spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let state = watcher.try_wait().unwrap();
        watcher.kill().unwrap();
        watcher.wait().unwrap();
        assert!(state.is_none(), "{vaults:?}: exited with {state:?}");
    }
}
