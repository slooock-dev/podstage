//! The game runner, its save engine roles and the healthcheck: the runner
//! runs as a process of this test binary under a temporary session, with
//! real locks, real signals and real games (shell scripts).

#[path = "runner/support.rs"]
mod support;

#[path = "runner/claims.rs"]
mod claims;
#[path = "runner/health.rs"]
mod health;
#[path = "runner/launch.rs"]
mod launch;
#[path = "runner/locks.rs"]
mod locks;
#[path = "runner/saves.rs"]
mod saves;
#[path = "runner/start.rs"]
mod start;

use std::path::{Path, PathBuf};

use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::runner::{self, Inside, SavesRun};
use podstage_proto::GameId;

use support::{ENGINE_ENV, FDS_ENV, RUNNER_ENV, STRAY_ENV};

/// The runner of [`support::Scene::runner`]: a real system context whose
/// HOME is the scene's sandbox HOME.
#[test]
#[ignore = "a process of the runner tests"]
fn runner_helper() {
    let Ok(spec) = std::env::var(RUNNER_ENV) else {
        return;
    };
    let lines: Vec<&str> = spec.split('\n').collect();
    let root = PathBuf::from(lines[0]);
    let mut paths = Paths::under(&root);
    paths.home = Some(PathBuf::from(lines[1]));
    let inside = Inside {
        share: PathBuf::from(lines[2]),
        pv_rw: None,
        pv_ro: None,
        libraries: Vec::new(),
        root: PathBuf::from("/"),
        session: podstage_proto::Sid::parse(lines[3]).ok(),
        vaults: lines[4]
            .split(':')
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .collect(),
        data: Some(lines[5]).filter(|l| !l.is_empty()).map(PathBuf::from),
    };
    let id = GameId::parse(lines[6]).unwrap();
    let tail: Vec<String> = lines[7..].iter().map(|s| (*s).to_owned()).collect();
    // As `podstage game-run` does before the runner.
    podstage_core::sys::adopt_orphans().unwrap();
    if let Ok(stray) = std::env::var(STRAY_ENV) {
        // No O_CLOEXEC: only the runner's sweep keeps it from the game.
        let fd =
            rustix::fs::open(stray, rustix::fs::OFlags::RDONLY, rustix::fs::Mode::empty()).unwrap();
        std::mem::forget(fd);
    }
    std::process::exit(runner::run(&Ctx::system(paths), &inside, &id, &tail));
}

/// The real save engine as the staged binary runs it: `saves <run> ...`.
#[test]
#[ignore = "a process of the runner tests"]
fn engine_helper() {
    let Ok(spec) = std::env::var(ENGINE_ENV) else {
        return;
    };
    let args: Vec<&str> = spec.lines().collect();
    let run = match args.as_slice() {
        ["saves", "pre", vault, "--pid", pid, "--game", game] => SavesRun::Pre {
            vault: PathBuf::from(vault),
            pid: pid.parse().unwrap(),
            game: (*game).to_owned(),
        },
        ["saves", "post", vault] => SavesRun::Post {
            vault: PathBuf::from(vault),
        },
        other => panic!("not an engine run: {other:?}"),
    };
    let ctx = Ctx::system(Paths::under(Path::new("/nonexistent")));
    std::process::exit(runner::saves(&ctx, &run));
}

/// A game that writes the descriptors it holds, `<fd> <target>` per line,
/// to the file in [`FDS_ENV`].
#[test]
#[ignore = "a process of the runner tests"]
fn fds_helper() {
    let Ok(out) = std::env::var(FDS_ENV) else {
        return;
    };
    // Read the names first: the listing's own descriptor is one of them.
    let names: Vec<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let mut text = String::new();
    for name in names {
        if let Ok(target) = std::fs::read_link(format!("/proc/self/fd/{name}")) {
            text.push_str(&format!("{name} {}\n", target.display()));
        }
    }
    std::fs::write(out, text).unwrap();
    std::process::exit(0);
}
