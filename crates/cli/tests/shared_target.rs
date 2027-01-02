//! `tools/shared_target.sh`: the cargo target directory that the gate
//! containers of all worktrees share. Runs in the development container.

use std::fs::{self, File, FileTimes};
use std::io::BufRead;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use podstage_testkit::covers;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn script(path: &Path, text: &str) {
    write(path, text);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

const OLD: SystemTime = SystemTime::UNIX_EPOCH;

fn age(path: &Path) {
    let file = File::options().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(OLD)).unwrap();
}

fn aged(path: &Path) -> bool {
    fs::metadata(path).unwrap().modified().unwrap() == OLD
}

/// A checkout with the script, a target folder and a `rustc` that prints
/// what `RUSTC` holds.
struct Scene {
    dir: tempfile::TempDir,
}

const SOURCES: [&str; 3] = ["src/tracked.rs", "src/new.rs", "vendor/src/dep/lib.rs"];
const HOME_FILE: &str = "homes/profile";

impl Scene {
    fn new() -> Scene {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        let tools = tree.join("tools");
        fs::create_dir_all(&tools).unwrap();
        fs::copy(
            root().join("tools/shared_target.sh"),
            tools.join("shared_target.sh"),
        )
        .unwrap();
        script(&tools.join("fetch_vendor.sh"), "#!/bin/sh\n");
        script(
            &dir.path().join("bin/rustc"),
            "#!/bin/sh\necho \"$RUSTC\"\n",
        );
        write(&tree.join(".gitignore"), "/homes/\n/vendor/src/\n");
        for rel in SOURCES.iter().chain([&HOME_FILE]) {
            write(&tree.join(rel), "x");
        }
        for args in [&["init", "-q"][..], &["add", "src/tracked.rs"]] {
            let status = Command::new("git")
                .arg("-C")
                .arg(&tree)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        }
        Scene { dir }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn command(&self, worktree: &str, rustc: &str, run: &[&str]) -> Command {
        let mut cmd = Command::new(self.path("tree/tools/shared_target.sh"));
        let path = std::env::var("PATH").unwrap();
        cmd.args(run)
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            .env("RUSTC", rustc)
            .env("CARGO_TARGET_DIR", self.path("target"))
            .env("PODSTAGE_WORKTREE", worktree);
        cmd
    }

    fn run(&self, worktree: &str, rustc: &str) {
        let out = self.command(worktree, rustc, &["true"]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn age_all(&self) {
        for rel in SOURCES.iter().chain([&HOME_FILE]) {
            age(&self.path("tree").join(rel));
        }
    }
}

/// cargo compares a source's mtime with the output it built from the same
/// container path, so another worktree's output passes for this one's,
/// silently. The sources are touched when the worktree changes.
#[test]
fn test_a_run_after_another_worktree_touches_the_sources() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    let tree = scene.path("tree");
    scene.run("/w/a", "rustc 1");

    scene.age_all();
    scene.run("/w/a", "rustc 1");
    for rel in SOURCES {
        assert!(aged(&tree.join(rel)), "{rel}: the same worktree");
    }

    scene.run("/w/b", "rustc 1");
    for rel in SOURCES {
        assert!(!aged(&tree.join(rel)), "{rel}");
    }
    // What git ignores stays untouched: the main checkout holds homes/.
    assert!(aged(&tree.join(HOME_FILE)));
}

#[test]
fn test_a_toolchain_switch_empties_the_target() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    let built = scene.path("target/debug/artifact");
    scene.run("/w/a", "rustc 1");
    write(&built, "x");
    scene.run("/w/a", "rustc 1");
    assert!(built.exists(), "the same toolchain keeps the target");

    scene.run("/w/a", "rustc 2");
    assert!(!built.exists());
    assert!(scene.path("target").is_dir(), "the volume itself stays");
    write(&built, "x");
    scene.run("/w/a", "rustc 2");
    assert!(built.exists(), "the new stamp is written");
}

/// cargo's lock ends with the compile; the tests then execute what lies in
/// the target, which a second run would replace.
#[test]
fn test_a_second_run_waits_for_the_first() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    let (started, order) = (scene.path("started"), scene.path("order"));
    let first = format!(
        "touch {0}; sleep 2; echo first >>{1}",
        started.display(),
        order.display()
    );
    let mut first = scene
        .command("/w/a", "rustc 1", &["sh", "-c", &first])
        .spawn()
        .unwrap();
    let since = Instant::now();
    while !started.exists() {
        assert!(since.elapsed() < Duration::from_secs(20), "no start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let second = format!("echo second >>{}", order.display());
    let status = scene
        .command("/w/b", "rustc 1", &["sh", "-c", &second])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(first.wait().unwrap().success());
    assert_eq!(fs::read_to_string(&order).unwrap(), "first\nsecond\n");
}

/// A re-fetched tree may carry file times older than the outputs, so the
/// path alone does not say that the sources are the same.
#[test]
fn test_a_changed_vendor_stamp_touches_the_sources() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    let tree = scene.path("tree");
    let stamp = tree.join("vendor/src/dep/.podstage-applied");
    write(&stamp, "rev 1");
    scene.run("/w/a", "rustc 1");
    scene.age_all();
    scene.run("/w/a", "rustc 1");
    assert!(aged(&tree.join(SOURCES[0])), "the same stamp");

    write(&stamp, "rev 2");
    scene.run("/w/a", "rustc 1");
    for rel in SOURCES {
        assert!(!aged(&tree.join(rel)), "{rel}");
    }
}

/// A killed test run leaves folders closed below `tmp`; a wipe that stops on
/// one would stop every run of every worktree.
#[test]
fn test_a_closed_folder_does_not_stop_the_toolchain_wipe() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    scene.run("/w/a", "rustc 1");
    let closed = scene.path("target/tmp/closed");
    write(&closed.join("file"), "x");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let out = scene
        .command("/w/a", "rustc 2", &["true"])
        .output()
        .unwrap();
    // Opened again so that the scene can be removed when the wipe failed.
    let _ = fs::set_permissions(&closed, fs::Permissions::from_mode(0o700));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!closed.exists());
}

/// In the gate `tmp` is a mount (`tools/gate.sh`), which cannot be removed: a
/// wipe that tries fails, and no run starts after a change of toolchain.
#[test]
fn test_a_mounted_tmp_outlasts_the_toolchain_wipe() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    script(
        &scene.path("bin/mountpoint"),
        "#!/bin/sh\n[ \"$2\" = \"$CARGO_TARGET_DIR/tmp\" ]\n",
    );
    scene.run("/w/a", "rustc 1");
    write(&scene.path("target/tmp/mounted"), "x");
    write(&scene.path("target/debug/old"), "x");
    scene.run("/w/a", "rustc 2");
    assert!(scene.path("target/tmp/mounted").exists());
    assert!(!scene.path("target/debug").exists());
}

/// Starts a run that holds the lock for half a minute, its command a shell
/// with a program after the sleep.
fn holder(scene: &Scene) -> std::process::Child {
    let started = scene.path("started");
    let _ = fs::remove_file(&started);
    let hold = format!(
        "touch {}; sleep 30; touch {}",
        started.display(),
        scene.path("after").display()
    );
    let child = scene
        .command("/w/a", "rustc 1", &["sh", "-c", &hold])
        .spawn()
        .unwrap();
    let since = Instant::now();
    while !started.exists() {
        assert!(since.elapsed() < Duration::from_secs(20), "no start");
        std::thread::sleep(Duration::from_millis(20));
    }
    child
}

/// Sends `signal` and expects the run to fail at once.
fn cancel(run: &mut std::process::Child, signal: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_child(run);
    rustix::process::kill_process(pid, signal).unwrap();
    let since = Instant::now();
    loop {
        if let Some(status) = run.try_wait().unwrap() {
            assert!(!status.success(), "{signal:?}: {status}");
            return;
        }
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "{signal:?}: ignored"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `podman run` hands a signal to the container's first process only, and a
/// shell holds SIGINT back while a program runs in its foreground: a
/// cancelled run would go on and keep the lock.
#[test]
fn test_a_waiting_or_running_run_can_be_cancelled_and_frees_the_lock() {
    covers!("F-PKG-08");
    use rustix::process::Signal;
    for signal in [Signal::INT, Signal::TERM] {
        let scene = Scene::new();
        let mut first = holder(&scene);
        let ran = scene.path("ran");
        let mut waiting = scene
            .command("/w/a", "rustc 1", &["touch", ran.to_str().unwrap()])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        std::io::BufReader::new(waiting.stderr.take().unwrap())
            .read_line(&mut said)
            .unwrap();
        assert!(said.starts_with("waiting"), "{said}");
        cancel(&mut waiting, signal);
        assert!(!ran.exists(), "{signal:?}");

        cancel(&mut first, signal);
        let since = Instant::now();
        scene.run("/w/a", "rustc 1");
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "{signal:?}: locked"
        );
        assert!(!scene.path("after").exists(), "{signal:?}: the run went on");
    }
}

/// Without a worktree identity the target belongs to one worktree: nothing
/// to lock out, no other worktree's output to step over.
#[test]
fn test_a_target_of_its_own_is_neither_locked_nor_touched() {
    covers!("F-PKG-08");
    let scene = Scene::new();
    let tree = scene.path("tree");
    scene.run("/w/a", "rustc 1");
    scene.age_all();
    let mut first = holder(&scene);
    let ran = scene.path("ran");
    let mut own = scene.command("", "rustc 1", &["touch", ran.to_str().unwrap()]);
    own.env_remove("PODSTAGE_WORKTREE");
    let since = Instant::now();
    assert!(own.status().unwrap().success());
    assert!(since.elapsed() < Duration::from_secs(20), "it waited");
    assert!(ran.exists());
    for rel in SOURCES {
        assert!(aged(&tree.join(rel)), "{rel}");
    }
    cancel(&mut first, rustix::process::Signal::TERM);
}

/// The arguments `tools/gate.sh` gives `podman run`, with `THELAB_RUN` as
/// given.
fn gate_run(thelab: Option<&str>) -> (PathBuf, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree");
    fs::create_dir_all(tree.join("tools")).unwrap();
    fs::copy(root().join("tools/gate.sh"), tree.join("tools/gate.sh")).unwrap();
    write(&tree.join("containers/dev/Containerfile"), "FROM x\n");
    let status = Command::new("git")
        .args(["init", "-q"])
        .arg(&tree)
        .status()
        .unwrap();
    assert!(status.success());
    let args = dir.path().join("args");
    script(
        &dir.path().join("bin/podman"),
        "#!/bin/sh\n[ \"$1\" != run ] || printf '%s\\n' \"$@\" >\"$ARGS\"\n",
    );
    let path = std::env::var("PATH").unwrap();
    let mut cmd = Command::new(tree.join("tools/gate.sh"));
    cmd.args(["--run", "true"])
        .env(
            "PATH",
            format!("{}:{path}", dir.path().join("bin").display()),
        )
        .env("ARGS", &args)
        .env_remove("THELAB_RUN");
    if let Some(value) = thelab {
        cmd.env("THELAB_RUN", value);
    }
    assert!(cmd.status().unwrap().success());
    let tree = fs::canonicalize(&tree).unwrap();
    let args = fs::read_to_string(&args).unwrap();
    (tree, args.lines().map(str::to_owned).collect())
}

fn has(args: &[String], pair: [&str; 2]) -> bool {
    args.windows(2).any(|w| w == pair)
}

/// What holds on either machine.
fn assert_gate_container(args: &[String]) {
    for env in [
        "CARGO_PROFILE_DEV_DEBUG=line-tables-only",
        "CARGO_PROFILE_TEST_DEBUG=line-tables-only",
    ] {
        assert!(has(args, ["--env", env]), "{env}: {args:?}");
    }
    assert!(has(args, ["--volume", "podstage-dev-cargo:/cargo-home"]));
    for pair in [
        ["--volume", "podstage-vendor-cache:/vendor-cache"],
        ["--env", "PODSTAGE_VENDOR_CACHE=/vendor-cache"],
    ] {
        assert!(has(args, pair), "{pair:?}: {args:?}");
    }
    // `:U` chowns the whole volume before anything is locked, and fails on a
    // file a running build removes meanwhile.
    assert!(!args.iter().any(|a| a.ends_with(":U")), "{args:?}");
    let end = ["tools/shared_target.sh", "true"];
    assert_eq!(args[args.len() - 2..], end);
    assert!(!args.iter().any(|a| a.starts_with("CARGO_BUILD_JOBS")));
}

#[test]
fn test_the_gate_shares_one_target_between_the_worktrees() {
    covers!("F-PKG-08");
    let (tree, args) = gate_run(None);
    assert_gate_container(&args);
    let worktree = format!("PODSTAGE_WORKTREE={}", tree.display());
    for pair in [
        ["--tmpfs", "/cargo-target/tmp:mode=1777,exec"],
        ["--volume", "podstage-dev-target:/cargo-target"],
        ["--env", "CARGO_TARGET_DIR=/cargo-target"],
        ["--env", worktree.as_str()],
    ] {
        assert!(has(&args, pair), "{pair:?}: {args:?}");
    }
    for server in ["sccache", "SCCACHE", "RUSTC_WRAPPER", "CARGO_INCREMENTAL"] {
        assert!(!args.iter().any(|a| a.contains(server)), "{args:?}");
    }
}

/// The build server runs the gates of two worktrees side by side: on the
/// shared volume the second would wait for the first.
#[test]
fn test_on_the_build_server_each_worktree_has_its_own_target() {
    covers!("F-PKG-08");
    let (_, args) = gate_run(Some("1"));
    assert_gate_container(&args);
    for pair in [
        ["--env", "CARGO_TARGET_DIR=/work/target/gate"],
        ["--tmpfs", "/work/target/gate/tmp:mode=1777,exec"],
    ] {
        assert!(has(&args, pair), "{pair:?}: {args:?}");
    }
    for shared in ["podstage-dev-target", "PODSTAGE_WORKTREE"] {
        assert!(!args.iter().any(|a| a.contains(shared)), "{args:?}");
    }
    // One compiler cache for all worktrees. Incremental compilation is
    // never cached.
    for pair in [
        ["--volume", "podstage-sccache:/sccache"],
        ["--env", "RUSTC_WRAPPER=/work/tools/sccache.sh"],
        ["--env", "SCCACHE_DIR=/sccache"],
        ["--env", "SCCACHE_CACHE_SIZE=20G"],
        ["--env", "SCCACHE_IDLE_TIMEOUT=0"],
        ["--env", "CARGO_INCREMENTAL=0"],
        // CMake builds (shaderc) pass the wrapper of cargo by.
        ["--env", "CMAKE_C_COMPILER_LAUNCHER=sccache"],
        ["--env", "CMAKE_CXX_COMPILER_LAUNCHER=sccache"],
    ] {
        assert!(has(&args, pair), "{pair:?}: {args:?}");
    }
}

/// What `tools/sccache.sh` runs for `args`: `sccache` and the compiler are
/// stand-ins that say who they are and which of cargo's settings they see.
fn wrapped(args: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    for name in ["sccache", "rustc", "clippy-driver"] {
        script(
            &dir.path().join(name),
            &format!(
                "#!/bin/sh\necho \"{name} jobs=${{CARGO_BUILD_JOBS:-unset}}\" \
                 \"warnings=${{CARGO_BUILD_WARNINGS:-unset}} $#\"\n"
            ),
        );
    }
    let path = std::env::var("PATH").unwrap();
    let out = Command::new(root().join("tools/sccache.sh"))
        .args(args)
        .current_dir(dir.path())
        .env("PATH", format!("{}:{path}", dir.path().display()))
        .env("CARGO_BUILD_JOBS", "3")
        .env("CARGO_BUILD_WARNINGS", "deny")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// cargo hands `CARGO_BUILD_JOBS` to the compiler and sccache hashes every
/// `CARGO_` variable: a run with 6 jobs would miss all that 3 jobs stored. The
/// same holds for `CARGO_BUILD_WARNINGS`, which only the gate sets.
#[test]
fn test_the_cache_key_does_not_depend_on_cargos_settings() {
    covers!("F-PKG-08");
    let got = wrapped(&["rustc", "--crate-name", "serde"]);
    assert_eq!(got, "sccache jobs=unset warnings=unset 3");
}

/// Clippy's lint arguments and `clippy.toml` are no part of the cache key,
/// and a renamed file of an embedded folder keeps it: a hit would pass old
/// lints or old file names, silently.
#[test]
fn test_clippy_and_embedding_crates_are_not_cached() {
    covers!("F-PKG-08");
    let got = wrapped(&["./clippy-driver", "rustc", "-vV"]);
    assert_eq!(got, "clippy-driver jobs=unset warnings=unset 2");
    let got = wrapped(&["./rustc", "--extern", "include_dir=/x/libinclude_dir.rlib"]);
    assert_eq!(got, "rustc jobs=unset warnings=unset 2");
}

/// cargo names a test's binaries in variables with a hyphen
/// (`CARGO_BIN_EXE_podstage-play`), which `sh` drops from the environment:
/// `env!` of the test then fails to compile.
#[test]
fn test_the_wrapper_keeps_variables_that_are_no_shell_names() {
    covers!("F-PKG-08");
    let dir = tempfile::tempdir().unwrap();
    script(
        &dir.path().join("sccache"),
        "#!/usr/bin/env bash\nprintenv CARGO_BIN_EXE_a-b\n",
    );
    let path = std::env::var("PATH").unwrap();
    let out = Command::new(root().join("tools/sccache.sh"))
        .arg("rustc")
        .env("PATH", format!("{}:{path}", dir.path().display()))
        .env("CARGO_BIN_EXE_a-b", "/x/a-b")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "/x/a-b\n");
}
