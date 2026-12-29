//! The host login lease: each transition on a scripted clock and a
//! scripted process table, and what the start gates make of it. Only the
//! tests that run through the start gates name a feature id.

#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/podman.rs"]
mod fixtures;
#[path = "gates/scene.rs"]
mod scene;
#[path = "support/steam_fixture.rs"]
mod steam_fixture;
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fake_procs::{FakeProcs, Proc};
use podstage_core::error::Result;
use podstage_core::lease::{self, Ended, Lease, State};
use podstage_core::locks;
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx};
use podstage_core::steam::Fact;
use podstage_core::steam::procs;
use podstage_core::sys::Clock;
use podstage_proto::{ApiError, Code, Sid};
use podstage_testkit::covers;
use scene::{Machine, bytes, request};
use support::FakeRunner;

use podstage_proto::api::StartAnswer::CloseSandboxSteam;

const CLIENT: &[u8] = b"/opt/steam/ubuntu12_32/steam";

/// A wall clock that moves only when told.
struct FakeClock {
    now: Mutex<SystemTime>,
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        *self.now.lock().unwrap()
    }

    fn monotonic(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, d: Duration) {
        *self.now.lock().unwrap() += d;
    }
}

/// A temp root with the HOME of `stream-a`, one clock and the process
/// table of the moment.
struct Scene {
    _dir: tempfile::TempDir,
    paths: Paths,
    clock: Arc<FakeClock>,
    sid: Sid,
}

const T0: u64 = 1_765_000_000;

impl Scene {
    fn new() -> Scene {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = Paths::under(&root);
        fs::create_dir_all(root.join("homes/stream-a")).unwrap();
        Scene {
            _dir: dir,
            paths,
            clock: Arc::new(FakeClock {
                now: Mutex::new(UNIX_EPOCH + Duration::from_secs(T0)),
            }),
            sid: Sid::parse("stream-a").unwrap(),
        }
    }

    fn home(&self) -> PathBuf {
        self.paths.data_dir.parent().unwrap().join("homes/stream-a")
    }

    fn at(&self, secs: u64) {
        *self.clock.now.lock().unwrap() = UNIX_EPOCH + Duration::from_secs(T0 + secs);
    }

    /// A context whose `/proc` holds `procs`.
    fn ctx(&self, procs: Vec<Proc>) -> Ctx {
        Ctx {
            paths: self.paths.clone(),
            run: FakeRunner::new(),
            procs: Arc::new(FakeProcs {
                procs,
                listing_fails: false,
            }),
            clock: self.clock.clone(),
        }
    }

    /// The Steam client of the HOME runs (`true`) or nothing does.
    fn steam(&self, runs: bool) -> (Ctx, Fact) {
        let procs = if runs {
            vec![Proc::new(40, &[CLIENT, b"-silent"]).home(bytes(&self.home()))]
        } else {
            Vec::new()
        };
        let ctx = self.ctx(procs);
        let fact = procs::sandbox_steam_open(&ctx, &self.home());
        (ctx, fact)
    }

    /// The process table cannot be read whole.
    fn blind(&self) -> (Ctx, Fact) {
        let ctx = self.ctx(vec![
            Proc::new(41, &[CLIENT])
                .cmdline(podstage_core::sys::ProcRead::Unknown)
                .name(b"steam")
                .environ(podstage_core::sys::ProcRead::Unknown),
        ]);
        let fact = procs::sandbox_steam_open(&ctx, &self.home());
        assert_eq!(fact, Fact::Unknown);
        (ctx, fact)
    }

    fn read(&self, (ctx, fact): (Ctx, Fact)) -> State {
        lease::read(&ctx, &self.sid, fact).unwrap()
    }

    /// A take under the session lock of the sandbox, as the host login
    /// takes it.
    fn take_with(&self, (ctx, fact): (Ctx, Fact)) -> Result<Lease> {
        let _lock = locks::sandbox(&ctx, &self.sid, locks::SESSION_WAIT).unwrap();
        lease::take(&ctx, &self.sid, fact)
    }

    fn take(&self) -> Lease {
        self.take_with(self.steam(false)).unwrap()
    }

    fn file(&self) -> PathBuf {
        lease::path(&self.ctx(Vec::new()), &self.sid)
    }
}

#[test]
fn test_lease_waits_for_its_steam_until_it_runs_out() {
    let scene = Scene::new();
    assert_eq!(scene.read(scene.steam(false)), State::None);
    // A read with no lease creates nothing.
    assert!(!scene.paths.state_dir().exists());
    let lease = scene.take();
    assert_eq!(lease.wait_s, 120);
    assert_eq!(lease.id.len(), 32);
    assert!(lease.id.bytes().all(|b| b.is_ascii_hexdigit()));
    let waiting = State::Waiting {
        id: lease.id.clone(),
        until: T0 + 120,
    };
    assert_eq!(scene.read(scene.steam(false)), waiting);
    // A process table that cannot be read is no sighting.
    scene.at(60);
    assert_eq!(scene.read(scene.blind()), waiting);
    scene.at(119);
    assert_eq!(scene.read(scene.steam(false)), waiting);
    scene.at(120);
    let ran_out = State::Ended {
        id: lease.id.clone(),
        why: Ended::RanOut,
    };
    assert_eq!(scene.read(scene.steam(false)), ran_out);
    // A Steam first seen after the wait does not revive it.
    assert_eq!(scene.read(scene.steam(true)), ran_out);
    scene.at(600);
    assert_eq!(scene.read(scene.steam(false)), ran_out);
}

#[test]
fn test_lease_seen_lives_as_long_as_its_steam() {
    let scene = Scene::new();
    let lease = scene.take();
    scene.at(30);
    let seen = State::Seen {
        id: lease.id.clone(),
    };
    assert_eq!(scene.read(scene.steam(true)), seen);
    // The sighting is stored: past the wait it still lives while Steam runs
    // or may run.
    let stored = fs::read_to_string(scene.file()).unwrap();
    assert!(
        stored.contains(&format!("\"seen\":{}", T0 + 30)),
        "{stored}"
    );
    scene.at(3600);
    assert_eq!(scene.read(scene.steam(true)), seen);
    assert_eq!(scene.read(scene.blind()), seen);
    let exited = State::Ended {
        id: lease.id.clone(),
        why: Ended::Exited,
    };
    assert_eq!(scene.read(scene.steam(false)), exited);
}

#[test]
fn test_take_refused_while_a_lease_lives() {
    let scene = Scene::new();
    let first = scene.take();
    let refused = |runs: bool| {
        let e = scene.take_with(scene.steam(runs)).unwrap_err();
        assert_eq!(e.code, Code::Blocked);
        let blockers = ApiError::from(e).blockers.unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].code, Code::SandboxSteamOpen);
        assert_eq!(blockers[0].answers, []);
    };
    refused(false);
    scene.at(10);
    refused(true);
    scene.at(500);
    refused(true);
    // Its Steam has exited: a new lease replaces it.
    let second = scene.take();
    assert_ne!(second.id, first.id);
    // One that ran out is replaced too.
    scene.at(700);
    let third = scene.take();
    assert_ne!(third.id, second.id);
    assert_eq!(
        scene.read(scene.steam(false)),
        State::Waiting {
            id: third.id,
            until: T0 + 820,
        }
    );
}

#[test]
fn test_end_names_its_lease() {
    let scene = Scene::new();
    let (ctx, _) = scene.steam(false);
    assert!(!lease::end(&ctx, &scene.sid, None).unwrap());
    let lease = scene.take();
    // Another lease's id ends nothing.
    assert!(!lease::end(&ctx, &scene.sid, Some("0123456789abcdef0123456789abcdef")).unwrap());
    assert!(matches!(
        scene.read(scene.steam(false)),
        State::Waiting { .. }
    ));
    assert!(lease::end(&ctx, &scene.sid, Some(&lease.id)).unwrap());
    assert_eq!(scene.read(scene.steam(false)), State::None);
    assert!(!lease::end(&ctx, &scene.sid, Some(&lease.id)).unwrap());
    // Without an id, whatever lease is stored: a start that closed the
    // sandbox Steam.
    scene.take();
    scene.at(5);
    assert!(matches!(scene.read(scene.steam(true)), State::Seen { .. }));
    assert!(lease::end(&ctx, &scene.sid, None).unwrap());
    assert_eq!(scene.read(scene.steam(true)), State::None);
    // The lock file stays; only the lease is gone.
    assert!(scene.file().with_extension("lock").exists());
    assert!(!scene.file().exists());
}

#[test]
fn test_take_holds_the_session_lock() {
    // Design 6.8 gives the host
    // login the session lock.
    let scene = Scene::new();
    let (ctx, fact) = scene.steam(false);
    let e = lease::take(&ctx, &scene.sid, fact).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert!(!scene.file().exists());
    // The lock of another sandbox is not its lock.
    let other = Sid::parse("stream-b").unwrap();
    let held = locks::sandbox(&ctx, &other, locks::SESSION_WAIT).unwrap();
    let e = lease::take(&ctx, &scene.sid, fact).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    drop(held);
    assert!(scene.take_with((ctx, fact)).is_ok());
}

#[test]
fn test_unusable_lease_file_clears() {
    let scene = Scene::new();
    let file = scene.file();
    let other = Some("0123456789abcdef0123456789abcdef");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let (ctx, _) = scene.steam(false);
    let waits_for = |taken: &Lease| {
        matches!(
            scene.read(scene.steam(false)),
            State::Waiting { id, .. } if id == taken.id
        )
    };
    // Content that is no lease.
    fs::write(&file, "{\"lease\": true}").unwrap();
    let e = lease::read(&ctx, &scene.sid, Fact::No).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid);
    // A finish names its lease: a file that cannot be used is not it.
    assert!(!lease::end(&ctx, &scene.sid, other).unwrap());
    assert!(file.exists());
    // A take replaces it.
    let taken = scene.take();
    assert!(waits_for(&taken));
    // An end without an id removes it whatever it holds.
    fs::write(&file, "not json").unwrap();
    assert!(lease::end(&ctx, &scene.sid, None).unwrap());
    assert!(!file.exists());
    // A file that cannot be read at all (a symlink loop) is no lease either.
    symlink(&file, &file).unwrap();
    let e = lease::read(&ctx, &scene.sid, Fact::No).unwrap_err();
    assert_eq!(e.code, Code::Internal);
    assert!(!lease::end(&ctx, &scene.sid, other).unwrap());
    assert!(lease::end(&ctx, &scene.sid, None).unwrap());
    assert!(fs::symlink_metadata(&file).is_err());
    symlink(&file, &file).unwrap();
    let taken = scene.take();
    assert!(waits_for(&taken));
}

/// The gates of a start of `stream-a` on `machine` with `procs` running.
fn gate(machine: &Machine, procs: Vec<Proc>, close: bool) -> Vec<podstage_proto::Blocker> {
    let mut req = request("stream-a");
    req.close_sandbox_steam = close;
    machine.check(procs, Caller::Local, &req)
}

/// A host login of `stream-a` on `machine` takes its lease.
fn take(machine: &Machine) -> Lease {
    let ctx = machine.ctx(Vec::new());
    let sid = Sid::parse("stream-a").unwrap();
    let _lock = locks::sandbox(&ctx, &sid, locks::SESSION_WAIT).unwrap();
    lease::take(&ctx, &sid, Fact::No).unwrap()
}

fn steam_of(home: &Path) -> Vec<Proc> {
    vec![Proc::new(50, &[CLIENT]).home(bytes(home))]
}

#[test]
fn test_waiting_lease_blocks_a_start_that_would_close_the_sandbox_steam() {
    covers!("F-SES-06", "R-SES-05");
    let machine = Machine::new();
    let sid = Sid::parse("stream-a").unwrap();
    let home = machine.home("stream-a");
    take(&machine);
    // Waiting: in the way without an answer, close_sandbox_steam or not.
    for close in [false, true] {
        let blockers = gate(&machine, Vec::new(), close);
        assert_eq!(blockers.len(), 1, "{blockers:?}");
        assert_eq!(blockers[0].code, Code::SandboxSteamOpen);
        assert_eq!(blockers[0].answers, []);
    }
    // Its Steam seen: the close is offered and answers it.
    let blockers = gate(&machine, steam_of(&home), false);
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert_eq!(blockers[0].answers, [CloseSandboxSteam]);
    assert_eq!(gate(&machine, steam_of(&home), true), []);
    // Its Steam has exited: nothing in the way.
    assert_eq!(gate(&machine, Vec::new(), false), []);
    // A lease that cannot be read is in the way as a waiting one, and its
    // detail names what clears it: a new host login replaces it.
    fs::write(lease::path(&machine.ctx(Vec::new()), &sid), "[]").unwrap();
    let blockers = gate(&machine, Vec::new(), true);
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert_eq!(blockers[0].answers, []);
    let detail = &blockers[0].detail;
    assert!(
        detail.contains("a new host login of stream-a replaces it"),
        "{detail}"
    );
    take(&machine);
    let blockers = gate(&machine, Vec::new(), true);
    assert!(
        blockers[0].detail.contains("waits for its Steam"),
        "{blockers:?}"
    );
    assert!(lease::end(&machine.ctx(Vec::new()), &sid, None).unwrap());
    assert_eq!(gate(&machine, Vec::new(), true), []);
}
