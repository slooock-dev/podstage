//! podstage changes its own version: what the job and the watcher do, and
//! what every failure and every power cut leaves.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use podstage_core::fsx::failpoint;
use podstage_core::setup::selfupdate::{self, Block, Failure, WATCH_ARG};
use podstage_proto::Code;
use podstage_testkit::{covers, put};

mod refusals;
mod scene;
mod stays;

use scene::{NEW, NEW_BYTES, OLD, OWN, Scene, failed, previous};

#[test]
fn test_an_update_ends_with_the_new_version_and_the_old_file_kept() {
    covers!("F-UPD-05");
    let s = Scene::new();
    let before = s.stores();
    let info = s.check();
    assert!(info.install, "{info:?}");
    assert_eq!(info.why, None);
    assert_eq!(s.install().unwrap(), NEW);
    // The job changed nothing the service runs on.
    assert_eq!(s.runs(), Some(s.own()));
    assert_eq!(s.named(), s.own());
    assert_eq!(fs::read(s.new_file()).unwrap(), NEW_BYTES);
    let state = selfupdate::state(&s.ctx.paths).unwrap();
    assert_eq!(state.running.as_deref(), Some(NEW));
    s.watch().unwrap();
    assert_eq!(s.runs(), Some(s.new_file()));
    assert_eq!(s.named(), s.new_file());
    assert!(s.menu().contains(&s.new_file().display().to_string()));
    assert!(s.own().is_file(), "the version before is kept");
    assert_eq!(previous(&s).as_deref(), Some(OWN));
    assert_eq!(failed(&s), None);
    assert_eq!(s.stores(), before);
    s.tidy("after the update");
    // One start of the new version, by the watcher.
    assert_eq!(s.pc().starts, [s.new_file()]);
}

/// The watcher is the running version's file, which the new one cannot
/// change, and it runs nothing of the new version itself.
#[test]
fn test_the_watcher_runs_the_old_file_and_nothing_of_the_new_one() {
    covers!("F-UPD-06");
    let s = Scene::new();
    s.install().unwrap();
    let calls = s.world.run().calls();
    let handed: Vec<_> = calls
        .iter()
        .filter(|c| c.program == "systemd-run")
        .collect();
    assert_eq!(handed.len(), 1);
    let line = handed[0].display();
    assert!(
        line.ends_with(&format!("-- {} {WATCH_ARG}", s.own().display())),
        "{line}"
    );
    // A killed one starts again however often, unless its file is gone: a
    // unit that goes on then is in the way of the next update.
    for property in [
        "Restart=on-failure",
        "StartLimitIntervalSec=0",
        "RestartPreventExitStatus=203",
    ] {
        assert!(line.contains(&format!("--property={property} ")), "{line}");
    }
    assert!(line.contains("--unit=podstage-update "), "{line}");
    assert!(!line.contains(NEW), "{line}");
    let job = calls.len();
    s.watch().unwrap();
    // The job asked the new file two things before; the watcher none.
    for call in s.world.run().calls().iter().skip(job) {
        let program = Path::new(&call.program);
        assert!(!program.starts_with(s.folder()), "{}", call.display());
    }
}

#[test]
fn test_a_version_that_does_not_answer_goes_and_everything_comes_back() {
    covers!("F-UPD-06");
    for says in [None, Some(OWN), Some("999.0.9")] {
        let s = Scene::new();
        let before = s.stores();
        s.install().unwrap();
        {
            let mut now = s.pc();
            match says {
                Some(says) => drop(now.versions.insert(s.new_file(), says.to_owned())),
                None => drop(now.silent.insert(s.new_file())),
            }
        }
        let start = s.ctx.clock.monotonic();
        // What the new version does to the stores before it falls silent.
        let (config, devices) = (
            s.ctx.paths.config_file(),
            s.ctx.paths.state_dir().join("web/devices.json"),
        );
        let requests = s.ctx.paths.state_dir().join("web/requests.json");
        selfupdate::watch(&s.ctx, &|| {
            if s.runs() == Some(s.new_file()) {
                fs::write(&config, "schema = 99\n").unwrap();
                fs::write(&devices, "{\"schema\":99}").unwrap();
                put(&requests, b"new");
            }
            s.asked()
        })
        .unwrap();
        let waited = s.ctx.clock.monotonic() - start;
        assert!(waited >= Duration::from_secs(120), "{waited:?}");
        assert!(waited < Duration::from_secs(150), "{waited:?}");
        assert_eq!(s.runs(), Some(s.own()), "{says:?}");
        assert_eq!(s.stores(), before, "{says:?}");
        assert!(!requests.exists());
        s.untouched("after the way back");
        assert_eq!(
            failed(&s),
            Some((NEW.to_owned(), Failure::NoAnswer.sentence().to_owned()))
        );
        assert_eq!(previous(&s), None);
        // Not offered again; the next version is.
        let info = s.check();
        assert!(!info.install);
        assert_eq!(info.why.as_deref(), Some(Block::Failed.sentence()));
        let err = s.install().unwrap_err();
        assert_eq!(err.code, Code::UpdateBlocked, "{err}");
    }
}

/// A service that crashes after its first answer is no service.
#[test]
fn test_one_answer_is_not_enough() {
    covers!("F-UPD-06");
    let s = Scene::new();
    s.install().unwrap();
    let asked = Mutex::new(0);
    selfupdate::watch(&s.ctx, &|| {
        let mut asked = asked.lock().unwrap();
        *asked += 1;
        (*asked % 2 == 1).then(|| NEW.to_owned())
    })
    .unwrap();
    assert_eq!(s.runs(), Some(s.own()));
    s.untouched("after the way back");
}

/// A change of the version, and whether the other version answers.
#[derive(Debug, Clone, Copy)]
enum Change {
    Update { works: bool },
    Back { works: bool },
}

const CHANGES: [Change; 4] = [
    Change::Update { works: true },
    Change::Update { works: false },
    Change::Back { works: true },
    Change::Back { works: false },
];

impl Change {
    fn works(self) -> bool {
        matches!(
            self,
            Change::Update { works: true } | Change::Back { works: true }
        )
    }

    /// The PC before the press, and the file of the other version.
    fn scene(self) -> (Scene, PathBuf) {
        let (s, other) = match self {
            Change::Update { .. } => {
                let s = Scene::new();
                let other = s.new_file();
                (s, other)
            }
            Change::Back { .. } => {
                let s = Scene::updated();
                let other = s.older();
                (s, other)
            }
        };
        if !self.works() {
            s.pc().silent.insert(other.clone());
        }
        (s, other)
    }

    fn press(self, s: &Scene) {
        match self {
            Change::Update { .. } => s.install(),
            Change::Back { .. } => s.back(),
        }
        .unwrap();
    }

    /// The PC runs the other version, for good.
    fn done(self, s: &Scene, other: &Path, what: &str) {
        assert_eq!(s.named(), other, "{what}");
        assert!(s.menu().contains(&other.display().to_string()), "{what}");
        // A way back removes it last: cut before, it is the kept one.
        let (kept, file) = (previous(s), s.own().is_file());
        let good = match self {
            Change::Update { .. } => file && kept.as_deref() == Some(OWN),
            Change::Back { .. } => !file || kept.as_deref() == Some(OWN),
        };
        assert!(good, "{what}: {kept:?} is kept, its file is there: {file}");
        assert_eq!(failed(s), None, "{what}");
        s.tidy(what);
    }

    /// The PC runs the version it ran before the press, and has what it had.
    fn undone(self, s: &Scene, what: &str) {
        s.untouched(what);
        if let Change::Back { .. } = self {
            assert!(s.older().is_file(), "{what}: the kept file went");
            assert_eq!(previous(s).as_deref(), Some(OLD), "{what}");
        } else {
            assert_eq!(previous(s), None, "{what}");
        }
    }
}

/// Runs `work` and ends it at its `n`-th step; false when it has fewer.
fn cut_at(n: u32, work: impl FnOnce()) -> bool {
    failpoint::cut(n);
    let ran = catch_unwind(AssertUnwindSafe(work));
    let cut = !failpoint::pending();
    failpoint::disarm();
    assert_eq!(ran.is_err(), cut, "step {n}");
    cut
}

/// The power goes at every single step of job and watcher: at each write,
/// before each program, before each rename and removal. The PC then starts
/// one of the two versions, whole, with its settings and devices, and that
/// start leaves nothing lying around.
#[test]
fn test_a_power_cut_at_any_step_leaves_one_of_the_two_versions() {
    covers!("F-UPD-06");
    for change in CHANGES {
        let (mut before, mut after) = (0, 0);
        for n in 1.. {
            let (s, other) = change.scene();
            let stores = s.stores();
            let cut = cut_at(n, || {
                change.press(&s);
                s.watch().unwrap();
            });
            if !cut {
                break;
            }
            // Unwinding removed the download, the power does not.
            let record = s.record();
            if record["run"]["stage"] == "preparing" && record["run"]["back"] == false {
                put(s.work().join("half.AppImage"), b"half");
            }
            let version = s.power_back();
            let what = format!("{change:?} cut at step {n}, {version} runs");
            assert_eq!(s.stores(), stores, "{what}");
            if version == OWN {
                before += 1;
                change.undone(&s, &what);
                // A cut says nothing about the version.
                let info = s.check();
                let silent = failed(&s).is_some_and(|f| f.1 == Failure::NoAnswer.sentence());
                assert!(info.install || silent, "{what}: {info:?}");
            } else {
                after += 1;
                assert!(change.works(), "{what}: a version that never answered");
                change.done(&s, &other, &what);
            }
        }
        println!("{change:?}: {before} cuts start the version before, {after} the other one");
        assert!(before > 15, "{change:?}: {before}");
        assert_eq!(after > 3, change.works(), "{change:?}: {after}");
    }
}

/// The watcher is killed at every step instead, and its unit starts it
/// again.
#[test]
fn test_a_killed_watcher_goes_on_where_it_was() {
    covers!("F-UPD-06");
    for change in CHANGES {
        for n in 1.. {
            let (s, other) = change.scene();
            let stores = s.stores();
            change.press(&s);
            if !cut_at(n, || s.watch().unwrap()) {
                assert!(n > 15, "{change:?}: only {n} steps");
                break;
            }
            s.watch().unwrap();
            let what = format!("{change:?} killed at step {n}");
            assert_eq!(s.stores(), stores, "{what}");
            if change.works() {
                assert_eq!(s.runs(), Some(other.clone()), "{what}");
                change.done(&s, &other, &what);
            } else {
                assert_eq!(s.runs(), Some(s.own()), "{what}");
                change.undone(&s, &what);
                assert!(failed(&s).is_some(), "{what}");
            }
        }
    }
}

/// A step that fails, a full disk or a user manager that refuses, ends with
/// one of the two versions as well, running.
#[test]
fn test_a_step_that_fails_leaves_a_version_that_runs() {
    covers!("F-UPD-06");
    for change in CHANGES {
        for n in 1.. {
            let (s, other) = change.scene();
            let stores = s.stores();
            change.press(&s);
            failpoint::arm(n);
            let first = s.watch();
            let met = !failpoint::pending();
            failpoint::disarm();
            if !met {
                break;
            }
            if first.is_err() {
                // The unit starts it again.
                s.watch().unwrap();
            }
            let what = format!("{change:?} failed at step {n}");
            assert_eq!(s.stores(), stores, "{what}");
            let runs = s.runs().expect(&what);
            assert_eq!(runs, s.named(), "{what}");
            assert!(runs == s.own() || runs == other, "{what}");
            assert!(runs.is_file(), "{what}: {} is gone", runs.display());
            // What a failed removal left goes with the next start.
            selfupdate::settle(&s.ctx_of(&runs));
            let running = selfupdate::state(&s.ctx.paths).and_then(|u| u.running);
            assert_eq!(running, None, "{what}");
        }
    }
}

/// What the version before changes once it runs again is not undone by a
/// watcher that was ended right after that start.
#[test]
fn test_the_copies_come_back_once() {
    covers!("F-UPD-06");
    let change = Change::Update { works: false };
    let mut met = 0;
    for n in 1.. {
        let (s, _) = change.scene();
        change.press(&s);
        if !cut_at(n, || s.watch().unwrap()) {
            break;
        }
        if s.pc().starts.len() < 2 {
            continue;
        }
        met += 1;
        assert_eq!(s.runs(), Some(s.own()), "cut at {n}");
        podstage_core::config::update(&s.ctx, |c| {
            c.host.name = Some("renamed since".to_owned());
            Ok(())
        })
        .unwrap();
        s.power_back();
        let config = s.stores().0;
        assert!(config.contains("renamed since"), "cut at {n}: {config}");
    }
    assert!(met > 1, "{met}");
}
