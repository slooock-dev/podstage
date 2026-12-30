//! One test's private world: a temporary root, a fake runner, a fake
//! process table and a clock that only the test moves.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::sys::Clock;
use podstage_proto::Sid;
use tempfile::TempDir;

use crate::fake_procs::FakeProcs;
use crate::fake_run::FakeRun;
use crate::safe::Jail;
use crate::steam_fix::{HostSteamFix, SandboxFix};
use crate::tree::Tree;
use crate::{fail, lock, must};

/// Wall time of a fresh [`FixedClock`]: Unix time 1800000000, 2027-01-15 08:00:00 UTC.
pub const START: Duration = Duration::from_secs(1_800_000_000);

/// A [`Clock`] that stands still. `sleep` moves it by the time asked for
/// and returns at once, so a wait takes no time; [`FixedClock::advance`]
/// moves it from the test.
pub struct FixedClock {
    base: Instant,
    /// Wall time since the epoch at the start.
    start: Duration,
    offset: std::sync::Mutex<Duration>,
    /// Wall time past the monotonic offset: what a suspend adds.
    asleep: std::sync::Mutex<Duration>,
    /// Wall time taken back: a wall clock set back.
    back: std::sync::Mutex<Duration>,
}

impl FixedClock {
    /// A clock at [`START`].
    pub fn new() -> FixedClock {
        FixedClock::at(START.as_secs())
    }

    /// A clock whose wall time starts at Unix time `secs`.
    pub fn at(secs: u64) -> FixedClock {
        FixedClock {
            base: Instant::now(),
            start: Duration::from_secs(secs),
            offset: std::sync::Mutex::new(Duration::ZERO),
            asleep: std::sync::Mutex::new(Duration::ZERO),
            back: std::sync::Mutex::new(Duration::ZERO),
        }
    }

    pub fn advance(&self, d: Duration) {
        *lock(&self.offset) += d;
    }

    /// A suspend of `d`: the wall clock moves, the monotonic one stands
    /// (Linux's `CLOCK_MONOTONIC`, behind `Instant`, does not count sleep).
    pub fn suspend(&self, d: Duration) {
        *lock(&self.asleep) += d;
    }

    /// The wall clock set back by `d` (a person, NTP); the monotonic one
    /// stands. A wall clock set forward reads as a [`FixedClock::suspend`].
    pub fn set_wall_back(&self, d: Duration) {
        *lock(&self.back) += d;
    }

    /// The wall clock set to Unix time `secs`, forward as a
    /// [`FixedClock::suspend`], back as a [`FixedClock::set_wall_back`];
    /// the monotonic one stands.
    pub fn set_wall(&self, secs: u64) {
        let to = UNIX_EPOCH + Duration::from_secs(secs);
        match to.duration_since(self.now()) {
            Ok(ahead) => self.suspend(ahead),
            Err(behind) => self.set_wall_back(behind.duration()),
        }
    }
}

impl Default for FixedClock {
    fn default() -> FixedClock {
        FixedClock::new()
    }
}

impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        UNIX_EPOCH + self.start + *lock(&self.offset) + *lock(&self.asleep) - *lock(&self.back)
    }

    fn monotonic(&self) -> Instant {
        self.base + *lock(&self.offset)
    }

    fn sleep(&self, d: Duration) {
        self.advance(d);
    }
}

/// Everything a test needs, under one temporary folder that is removed when
/// the world drops. Nothing here reads the environment or the real home:
/// [`Paths`] come from [`Paths::under`], so every path the core can name
/// lies below [`World::root`]. (The folder itself is made by `tempfile`,
/// which honours `TMPDIR`.)
pub struct World {
    dir: Option<TempDir>,
    root: PathBuf,
    jail: Jail,
    sandboxes: Mutex<BTreeSet<String>>,
    host_steam_made: Mutex<bool>,
    run: Arc<FakeRun>,
    procs: Arc<FakeProcs>,
    clock: Arc<FixedClock>,
}

impl World {
    pub fn new() -> World {
        let dir = must(
            tempfile::Builder::new().prefix("podstage-").tempdir(),
            "create the temporary root",
        );
        // Canonical: a root behind a symlink would make "under the root" depend on spelling.
        let root = must(dir.path().canonicalize(), "resolve the temporary root");
        must(
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)),
            "restrict the temporary root",
        );
        let clock = Arc::new(FixedClock::new());
        let run = Arc::new(FakeRun::new());
        run.set_clock(clock.clone());
        World {
            dir: Some(dir),
            jail: Jail::new(&root),
            sandboxes: Mutex::new(BTreeSet::new()),
            host_steam_made: Mutex::new(false),
            root,
            run,
            procs: Arc::new(FakeProcs::new()),
            clock,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn paths(&self) -> Paths {
        Paths::under(&self.root)
    }

    /// The context of a core call: the world's paths, runner, process
    /// table and clock. Every call gives handles to the same fakes.
    pub fn ctx(&self) -> Ctx {
        Ctx {
            paths: self.paths(),
            run: self.run.clone(),
            procs: self.procs.clone(),
            clock: self.clock.clone(),
        }
    }

    /// Declares what programs answer, and reads the calls made.
    pub fn run(&self) -> &FakeRun {
        &self.run
    }

    /// Replaces the runner with a prepared one. Fails the test once a
    /// context was made: that context keeps the old runner, and the record
    /// of its undeclared calls would not reach the drop check.
    pub fn set_run(&mut self, run: FakeRun) {
        if Arc::strong_count(&self.run) > 1 {
            fail("set_run after ctx(): an earlier context still holds the old runner");
        }
        run.set_clock(self.clock.clone());
        self.run = Arc::new(run);
    }

    pub fn procs(&self) -> &FakeProcs {
        &self.procs
    }

    pub fn clock(&self) -> &FixedClock {
        &self.clock
    }

    pub fn advance(&self, d: Duration) {
        self.clock.advance(d);
    }

    /// See [`FixedClock::suspend`].
    pub fn suspend(&self, d: Duration) {
        self.clock.suspend(d);
    }

    /// See [`FixedClock::set_wall_back`].
    pub fn set_wall_back(&self, d: Duration) {
        self.clock.set_wall_back(d);
    }

    /// Writes `toml` as the config file, creating its folder.
    pub fn config(&self, toml: &str) {
        let file = self.paths().config_file();
        self.jail.write(&file, toml);
    }

    /// The sandbox `name` (a valid sandbox name, else the test fails): its
    /// HOME below `<data>/homes`, the folder the config's default
    /// `sandbox_root` names. The config is not touched. A name asked for
    /// twice fails the test: the second call would reset the files of the
    /// first.
    pub fn sandbox(&self, name: &str) -> SandboxFix {
        if let Err(e) = Sid::parse(name) {
            fail(format!("sandbox name {name:?} is refused: {e}"));
        }
        if !lock(&self.sandboxes).insert(name.to_owned()) {
            fail(format!("the sandbox {name:?} was made twice in one world"));
        }
        SandboxFix::new(
            self.jail.clone(),
            self.paths().data_dir.join("homes").join(name),
        )
    }

    /// The host's Steam below the world's home, `~/.local/share/Steam`.
    /// Asked for twice the test fails, like `sandbox(name)` twice: keep the
    /// handle.
    pub fn host_steam(&self) -> HostSteamFix {
        if std::mem::replace(&mut *lock(&self.host_steam_made), true) {
            fail("the host Steam was made twice in one world; keep the handle");
        }
        let home = self.paths().home.unwrap_or_else(|| self.root.join("home"));
        HostSteamFix::new(
            self.jail.clone(),
            home.join(".local/share/Steam"),
            self.root.join("libraries"),
        )
    }

    /// The tree below `path`; a relative path is taken from the root.
    pub fn tree(&self, path: &Path) -> Tree {
        Tree::of(&self.root.join(path))
    }
}

impl Default for World {
    fn default() -> World {
        World::new()
    }
}

impl Drop for World {
    /// A test may leave a folder without write permission, which would stop
    /// the removal: open it up first.
    ///
    /// Then the test fails when a call nobody declared, or a process fact
    /// nobody set, was met on any thread (the panic of such a read ends
    /// only its own thread): unless the test is already failing.
    fn drop(&mut self) {
        open_up(&self.root);
        drop(self.dir.take());
        if std::thread::panicking() {
            return;
        }
        self.run.assert_no_undeclared();
        self.procs.assert_no_unset_reads();
    }
}

fn open_up(dir: &Path) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            open_up(&entry.path());
        }
    }
}
