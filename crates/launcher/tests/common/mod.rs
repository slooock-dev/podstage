//! A sandbox HOME with a games list, stubs that stand in for the runner, and
//! waits with a deadline.

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use podstage_core::run::{Runner, SystemRunner};
use podstage_core::sys::SystemProcs;
use podstage_launcher::app::{Launcher, Setup};
use podstage_launcher::procs::Times;
use podstage_sdlui::Action;
use podstage_testkit::FakeProcs;
use serde_json::{Value, json};

pub const STARTED: u64 = 1_700_000_000;

pub struct Scene {
    pub dir: tempfile::TempDir,
}

impl Scene {
    pub fn new() -> Scene {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(dir.path().join("home/.local/share/podstage/launchers"))
            .expect("data folder");
        fs::create_dir_all(dir.path().join("share")).expect("share");
        Scene { dir }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    pub fn share(&self) -> PathBuf {
        self.dir.path().join("share")
    }

    pub fn file(&self, rel: &str) -> PathBuf {
        self.home().join(rel)
    }

    pub fn write(&self, rel: &str, content: &str) {
        let path = self.file(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, content).expect("write");
    }

    /// The stub of game `id`, a `sh` script in the runner's place.
    pub fn stub(&self, id: &str, body: &str) {
        let path = self.file(&format!(".local/share/podstage/launchers/{id}.sh"));
        podstage_testkit::script(&path, format!("#!/bin/sh\n{body}"));
    }

    /// A game that runs on for a few seconds.
    pub fn sleeper(&self, id: &str) {
        self.stub(id, ": > \"$0.ran\"\nexec sleep 5\n");
    }

    /// Waits until the sleeper runs: its temp dir must outlive its start.
    pub fn await_sleeper(&self, id: &str) {
        let ran = self.file(&format!(".local/share/podstage/launchers/{id}.sh.ran"));
        wait_for("the stub", || ran.exists());
    }

    /// `games.json` with `games` as (id, name).
    pub fn games(&self, started: u64, autostart: &str, games: &[(&str, &str)]) {
        let records: Vec<Value> = games
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name, "kind": "native" }))
            .collect();
        let doc = json!({
            "version": 1, "sandbox": "stream-a", "started": started,
            "language": "en", "guide_hold_ms": 2000, "autostart": autostart,
            "games": records,
        });
        self.write(".local/share/podstage/games.json", &doc.to_string());
    }

    pub fn setup(&self) -> Setup {
        Setup {
            home: self.home(),
            share: self.share(),
            runner: Arc::new(SystemRunner),
            procs: Arc::new(SystemProcs::new()),
            windows: Box::new(BTreeSet::new),
            lang: None,
            times: Times {
                grace: Duration::from_secs(2),
                kill_wait: Duration::from_secs(2),
                post_wait: Duration::from_secs(10),
            },
        }
    }

    pub fn launcher(&self) -> Launcher {
        Launcher::new(self.setup())
    }

    /// A launcher that started its first game and saw it end, half a second
    /// later by its own clock. A runner's line counts only in the first
    /// seconds of a start: a clock that moves while the test waits passes
    /// them on a slow machine, and the note stays empty.
    pub fn play_to_end(&self) -> Launcher {
        let runner: Arc<dyn Runner> = Arc::new(SystemRunner);
        let mut l = Launcher::new(Setup {
            runner: runner.clone(),
            procs: Arc::new(FakeProcs::new()),
            ..self.setup()
        });
        let idle = Arc::strong_count(&runner);
        l.on(Action::Confirm);
        // The game's thread holds the runner until it left what was said.
        wait_for("the end of the game", || Arc::strong_count(&runner) == idle);
        l.tick(500);
        assert!(l.top().is_none(), "the end is not seen");
        l
    }
}

/// Polls `done` until it holds.
pub fn wait_for(what: &str, done: impl FnMut() -> bool) {
    podstage_testkit::wait::until(what, done);
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}
