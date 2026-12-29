//! The runtime session's attached start (R-RUN-08): the session lock held
//! until the container runs, the run ends, or the 60 s bound passes on the
//! clock; then released while the shell goes on, and the state removed
//! with the start's owner once the shell ends. While it runs, no
//! maintenance step of a sandbox goes ahead.

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::locks;
use podstage_core::podman::argv::Mode;
use podstage_core::run::{Attached, Caller, Cmd, Ctx, Outcome, Runner, Stream};
use podstage_core::sandbox::{self, provision};
use podstage_core::session::lifecycle::{self, RuntimeRun};
use podstage_proto::{Code, Sid};
use podstage_testkit::{PodmanFake, covers};

use crate::runtime::{runtime_home, runtime_record, runtime_start};
use crate::scene::*;

type Attach = dyn Fn(&Cmd) -> Attached + Send + Sync;

/// The scene's runner, with an attached run that `attach` plays.
struct Attaching {
    inner: Arc<dyn Runner>,
    attach: Box<Attach>,
}

impl Runner for Attaching {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        self.inner.run_lines(cmd, on_line)
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        self.inner.spawn_detached(cmd)
    }

    fn run_attached(&self, cmd: &Cmd, _keep: Option<BorrowedFd<'_>>) -> Attached {
        (self.attach)(cmd)
    }
}

fn busy(ctx: &Ctx) -> bool {
    locks::sandbox_busy(ctx, &Sid::RUNTIME)
}

/// Waits until `done`.
fn until(what: &str, done: impl Fn() -> bool) {
    podstage_testkit::wait::until(what, done);
}

/// The scene with an attached run that reports the lock it finds to
/// `seen`, puts the container in podman's table as running when `runs`,
/// then waits for the test's word and exits with `code`. A look at the
/// container waits until the run began, so the looks do not race it.
fn scene_with_shell(base: u16, runs: bool, code: i32) -> (Scene, Receiver<bool>, mpsc::Sender<()>) {
    let mut s = scene(base);
    let (seen_tx, seen) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    let lock_ctx = s.ctx.clone();
    let pod: PodmanFake = s.pod.clone();
    let name = s.ctx.paths.container_name(&Sid::RUNTIME);
    let began = Arc::new(AtomicBool::new(false));
    {
        let (began, pod, name) = (began.clone(), pod.clone(), name.clone());
        let look = ["container", "inspect", "--format", "{{.State.Status}}"];
        s.w.run()
            .on("podman", look.into_iter().chain([name.as_str()]))
            .answer_with(move |_| {
                until("the attached run", || began.load(Ordering::SeqCst));
                match pod.state_of(&name) {
                    Some(state) => ran(0, &format!("{state}\n")),
                    None => ran(125, &format!("no such container {name}")),
                }
            });
    }
    let attach = move |cmd: &Cmd| {
        let args = args_of(cmd);
        assert_eq!(args.last().map(String::as_str), Some("shell"));
        assert!(args.iter().any(|a| a == "-it"), "{args:?}");
        seen_tx.send(busy(&lock_ctx)).unwrap();
        if runs {
            pod.container(&name)
                .id(&container_id(9))
                .image(IMAGE)
                .session("_runtime")
                .add();
        }
        began.store(true, Ordering::SeqCst);
        if code == 0 || runs {
            go_rx.lock().unwrap().recv().unwrap();
        }
        if runs {
            pod.remove_container(&name);
        }
        Attached::Exited(code)
    };
    s.ctx.run = Arc::new(Attaching {
        inner: s.ctx.run.clone(),
        attach: Box::new(attach),
    });
    (s, seen, go)
}

fn start_shell(s: &Scene) -> thread::JoinHandle<Result<RuntimeRun>> {
    start_shell_in(s, runtime_home(s))
}

fn start_shell_in(s: &Scene, home: PathBuf) -> thread::JoinHandle<Result<RuntimeRun>> {
    let (ctx, host) = (s.ctx.clone(), s.host.clone());
    let start = runtime_start(home, Mode::Shell);
    thread::spawn(move || {
        lifecycle::runtime_on(&ctx, Caller::Local, &start, &Lines::default(), &host)
    })
}

/// The looks at the runtime container.
fn looks(s: &Scene) -> usize {
    let name = s.ctx.paths.container_name(&Sid::RUNTIME);
    s.podman_calls()
        .into_iter()
        .filter(|c| c[..2] == ["container", "inspect"] && c.last() == Some(&name))
        .count()
}

fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

#[test]
fn test_attached_start_holds_the_lock_until_the_container_runs() {
    covers!("R-RUN-08", "T-RUN-08", "R-RUN-07");
    let (s, seen, go) = scene_with_shell(42200, true, 0);
    let before = s.ctx.clock.now();
    let shell = start_shell(&s);
    // The run began under the lock, with the reservation written.
    assert!(seen.recv().unwrap(), "the lock is held when the run begins");
    // The container runs: the lock goes while the shell goes on, and the
    // state stays until it ends.
    until("the lock's release", || !busy(&s.ctx));
    assert!(!shell.is_finished());
    assert!(runtime_record(&s).is_some());
    let waited = s.ctx.clock.now().duration_since(before).unwrap();
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    go.send(()).unwrap();
    let ran = shell.join().unwrap().unwrap();
    assert_eq!(ran.exit, Some(0));
    assert_eq!(ran.container, s.ctx.paths.container_name(&Sid::RUNTIME));
    assert!(runtime_record(&s).is_none());
    // One look found it running; none after the lock went.
    assert_eq!(looks(&s), 1);
}

#[test]
fn test_attached_start_releases_the_lock_after_the_bound() {
    covers!("R-RUN-08", "T-RUN-08");
    // The container never runs: the lock goes after 60 s on the clock,
    // one look per 0.1 s, while the shell still runs.
    let (s, seen, go) = scene_with_shell(42300, false, 0);
    let before = s.ctx.clock.now();
    let shell = start_shell(&s);
    assert!(seen.recv().unwrap());
    until("the lock's release", || !busy(&s.ctx));
    assert!(!shell.is_finished());
    assert!(runtime_record(&s).is_some());
    let waited = s.ctx.clock.now().duration_since(before).unwrap();
    assert!(waited >= lifecycle::ATTACHED_WAIT, "{waited:?}");
    assert!(
        waited < lifecycle::ATTACHED_WAIT + Duration::from_secs(1),
        "{waited:?}"
    );
    assert_eq!(looks(&s), 600);
    go.send(()).unwrap();
    assert_eq!(shell.join().unwrap().unwrap().exit, Some(0));
    assert!(runtime_record(&s).is_none());

    // A run that ends early: the lock and the state go at once, with its
    // exit code.
    let (s, seen, _go) = scene_with_shell(42400, false, 3);
    let shell = start_shell(&s);
    assert!(seen.recv().unwrap());
    let ran = shell.join().unwrap().unwrap();
    assert_eq!(ran.exit, Some(3));
    assert!(!busy(&s.ctx));
    assert!(runtime_record(&s).is_none());
}

#[test]
fn test_attached_bound_is_time_with_a_silent_podman() {
    covers!("R-RUN-08");
    // Each look costs podman's answer wait: the bound is time on the
    // clock, not a count of looks, so the lock goes after 60 s whatever
    // podman does.
    let mut s = scene(42700);
    let name = s.ctx.paths.container_name(&Sid::RUNTIME);
    let look = ["container", "inspect", "--format", "{{.State.Status}}"];
    s.w.run()
        .on("podman", look.into_iter().chain([name.as_str()]))
        .no_answer();
    let (began_tx, began) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    s.ctx.run = Arc::new(Attaching {
        inner: s.ctx.run.clone(),
        attach: Box::new(move |_| {
            began_tx.send(()).unwrap();
            go_rx.lock().unwrap().recv().unwrap();
            Attached::Exited(0)
        }),
    });
    let before = s.ctx.clock.now();
    let shell = start_shell(&s);
    // The silent looks pass in no real time: the lock may be gone before
    // the run begins. Nothing moves the clock once the wait ended.
    began.recv().unwrap();
    until("the lock's release", || !busy(&s.ctx));
    assert!(!shell.is_finished());
    let waited = s.ctx.clock.now().duration_since(before).unwrap();
    assert!(waited >= lifecycle::ATTACHED_WAIT, "{waited:?}");
    assert!(
        waited < lifecycle::ATTACHED_WAIT + Duration::from_secs(5),
        "{waited:?}"
    );
    go.send(()).unwrap();
    assert_eq!(shell.join().unwrap().unwrap().exit, Some(0));
}

/// The codes of the maintenance steps of `stream-a` and `stream-b` that
/// need a stopped sandbox: delete, rename, root move, provisioning.
fn maintenance(s: &Scene) -> Vec<(String, Code)> {
    let lines = Lines::default();
    // Outside the folders the system empties; refused before anything is
    // created there.
    let target = PathBuf::from("/srv/podstage-test-root");
    let mut out = Vec::new();
    for name in ["stream-a", "stream-b"] {
        let at = sid(name);
        let mut note = |step: &str, r: Result<()>| {
            let code = r.err().map_or(Code::Internal, |e| e.code);
            out.push((format!("{step} {name}"), code));
        };
        note(
            "delete",
            sandbox::delete(&s.ctx, &at, true, &lines).map(drop),
        );
        note(
            "rename",
            sandbox::rename(&s.ctx, &at, &sid("stream-c")).map(drop),
        );
        note("provision", provision::run(&s.ctx, &at, &lines).map(drop));
    }
    let moved = sandbox::move_root(&s.ctx, &target, &lines).map(drop);
    out.push((
        format!("move root: {moved:?}"),
        moved.err().map_or(Code::Internal, |e| e.code),
    ));
    out
}

#[test]
fn test_maintenance_refuses_while_the_runtime_session_runs_in_a_sandbox_home() {
    covers!("R-SBX-02", "F-RUN-02");
    let (s, seen, go) = scene_with_shell(42500, true, 0);
    let home = s.home("stream-a");
    let shell = start_shell_in(&s, home.clone());
    assert!(seen.recv().unwrap());
    // The container runs and the lock is free: podman's listing is the
    // evidence, as for a start.
    until("the lock's release", || !busy(&s.ctx));
    assert!(!shell.is_finished());
    for (step, code) in maintenance(&s) {
        assert_eq!(code, Code::OtherSession, "{step}");
    }
    assert!(home.is_dir());
    let cfg = config::load(&s.ctx).unwrap();
    assert!(cfg.sandboxes.iter().any(|e| e.name == sid("stream-a")));
    go.send(()).unwrap();
    assert_eq!(shell.join().unwrap().unwrap().exit, Some(0));
    // Ended: the guard passes again.
    sandbox::require_stopped(&s.ctx, &sid("stream-a")).unwrap();
}

#[test]
fn test_attached_start_weighs_the_forwarder_slice() {
    covers!("R-RUN-18");
    let (s, seen, _go) = scene_with_shell(42500, false, 3);
    let shell = start_shell(&s);
    assert!(seen.recv().unwrap());
    shell.join().unwrap().unwrap();
    assert!(
        s.w.run().calls().iter().any(|c| c.program == "systemctl"
            && args_of(c).contains(&"podstageforwarder.slice".to_owned())),
        "{:#?}",
        s.w.run().calls()
    );
}
