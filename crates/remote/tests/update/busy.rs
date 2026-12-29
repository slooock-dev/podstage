//! The trial run against a busy package (ETXTBSY): while another thread
//! forks, the child holds the package's write descriptor until its exec,
//! and the start meets a busy executable. That is never a reason to
//! decline; a package that does not run still is. Part of the `update`
//! test binary.

use std::io;
use std::sync::atomic::{AtomicU32, Ordering};

use podstage_core::error::Result;
use podstage_core::run::{Cmd, Outcome, Runner, Stream, SystemRunner};
use podstage_remote::state::ClientState;
use podstage_remote::update::{self, Install, UpdateError};
use podstage_testkit::covers;

use super::{NEXT, OWN, Placed, fetch, hello, package};

/// [`SystemRunner`] whose first `busy` starts meet a busy executable.
struct BusyFirst {
    busy: AtomicU32,
    starts: AtomicU32,
}

impl BusyFirst {
    fn new(busy: u32) -> BusyFirst {
        BusyFirst {
            busy: AtomicU32::new(busy),
            starts: AtomicU32::new(0),
        }
    }

    fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }

    /// Faked busy starts not met yet. A real one (another test thread's
    /// fork) can add a start, so only the all-busy test counts starts.
    fn left(&self) -> u32 {
        self.busy.load(Ordering::SeqCst)
    }
}

impl Runner for BusyFirst {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        SystemRunner.run_lines(cmd, on_line)
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        SystemRunner.spawn_detached(cmd)
    }

    fn run_started(&self, cmd: &Cmd) -> io::Result<Outcome> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        // One trial run at a time: no other start reads between the two.
        let busy = self.busy.load(Ordering::SeqCst);
        if busy > 0 {
            self.busy.store(busy - 1, Ordering::SeqCst);
            return Err(io::ErrorKind::ExecutableFileBusy.into());
        }
        SystemRunner.run_started(cmd)
    }
}

fn install<'a>(placed: &'a Placed, runner: &'a BusyFirst) -> Install<'a> {
    Install {
        dir: &placed.data,
        state_path: placed.state_path(),
        runner,
        link: update::hard_link,
    }
}

#[test]
fn test_a_busy_package_is_started_again_and_installed() {
    covers!("F-UPD-02", "T-CLT-01");
    let placed = Placed::new(&package("old", OWN, 0));
    let new = package("new", NEXT, 0);
    let runner = BusyFirst::new(2);
    let mut state = ClientState::default();
    let done = update::apply(
        &install(&placed, &runner),
        &hello(NEXT, 2, Some(&new)),
        &mut state,
        &mut fetch(new.clone()),
    );
    assert_eq!(done, Ok(placed.file(podstage_remote::launchsh::NAME)));
    assert_eq!(runner.left(), 0, "started again after both");
    assert!(state.declined_versions.is_empty());
    assert_eq!(state.pending_version, NEXT);
}

#[test]
fn test_a_package_busy_at_every_start_is_not_declined() {
    covers!("F-UPD-02", "T-CLT-01");
    let old = package("old", OWN, 0);
    let placed = Placed::new(&old);
    let new = package("new", NEXT, 0);
    let runner = BusyFirst::new(u32::MAX);
    let mut state = ClientState::default();
    let err = update::apply(
        &install(&placed, &runner),
        &hello(NEXT, 2, Some(&new)),
        &mut state,
        &mut fetch(new.clone()),
    )
    .expect_err("given up for this start");
    assert!(matches!(err, UpdateError::Busy(_)), "{err}");
    assert_eq!(runner.starts(), update::BUSY_TRIES);
    assert!(state.declined_versions.is_empty());
    assert!(
        ClientState::load(placed.state_path())
            .declined_versions
            .is_empty()
    );
    assert!(!placed.file(update::NEW).exists());
    assert_eq!(
        std::fs::read(placed.file(update::CURRENT)).expect("read"),
        old
    );
    // Offered again at the next start.
    let offered = update::decide(OWN, 2, &hello(NEXT, 2, Some(&new)), &state);
    assert_eq!(offered, update::Decision::Offer);
}

#[test]
fn test_a_package_that_does_not_run_is_still_declined() {
    covers!("F-UPD-02", "T-CLT-01");
    let placed = Placed::new(&package("old", OWN, 0));
    // No interpreter line: the kernel cannot execute it (ENOEXEC).
    let new = b"not a program\n".to_vec();
    let runner = BusyFirst::new(1);
    let mut state = ClientState::default();
    let err = update::apply(
        &install(&placed, &runner),
        &hello(NEXT, 2, Some(&new)),
        &mut state,
        &mut fetch(new.clone()),
    )
    .expect_err("declined");
    assert!(matches!(err, UpdateError::Check(_)), "{err}");
    assert_eq!(runner.left(), 0, "once busy, then refused");
    assert_eq!(state.declined_versions, vec![NEXT.to_owned()]);
    assert_eq!(
        ClientState::load(placed.state_path()).declined_versions,
        vec![NEXT.to_owned()]
    );
}
