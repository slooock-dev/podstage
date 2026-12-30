//! The host login and the desktop Steam: the close, its refusal, the
//! account rule, the gates `steam_off` and `busy`, the stored answer, the
//! pre-check and the local-only rule of the operations. The process table
//! changes with the scripted clock; nothing sleeps.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::UNIX_EPOCH;

use podstage_core::error::Error;
use podstage_core::lease;
use podstage_core::locks;
use podstage_core::ops::sandboxes as ops;
use podstage_core::run::{Caller, Ctx, Outcome};
use podstage_core::sandbox::hostlogin;
use podstage_core::sys::{Clock, ProcRead, ProcStat, Procs};
use podstage_proto::api::{HostLoginFinish, HostLoginPrepare, StartAnswer};
use podstage_proto::{Blocker, Code};
use podstage_testkit::{FakeProcs, FixedClock, Lines, covers, golden};

use super::scene::{HOST_STEAM, STEAMAPPS, Scene, put, sid, steam_of};
use crate::fixtures::PS;
use podstage_testkit::fake_run::ran;

const SHUTDOWN: &[&str] = &["steam", "-shutdown"];
const ID_A: &str = "76561190000000001";
const ID_B: &str = "76561190000000002";

/// A game in the desktop Steam's prefix: the sandbox takes it over.
const TAKEN_OVER: &str = "[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
                          kind = \"proton\"\ntarget = \"/srv/games/example/Example.exe\"\n\
                          prefix_mode = \"desktop\"\n\
                          prefix_path = \"~/desktop/compatdata/4242\"\n";

/// The desktop's Steam helper: its HOME is no sandbox's.
fn desktop(procs: &FakeProcs) {
    procs
        .add_argv(30, &[b"/opt/steam/ubuntu12_64/steamwebhelper"])
        .home("/srv/desktop-user");
}

/// A `/proc` that `script` answers from the seconds the scene's clock moved
/// since the context was made and the number of the listing: `None` is a
/// listing that fails.
struct Timeline {
    clock: Arc<FixedClock>,
    start: u64,
    listings: AtomicUsize,
    now: Mutex<Arc<FakeProcs>>,
    script: Box<dyn Fn(u64, usize) -> Option<FakeProcs> + Send + Sync>,
}

impl Timeline {
    fn table(&self) -> Arc<FakeProcs> {
        self.now.lock().unwrap().clone()
    }
}

impl Procs for Timeline {
    fn pids(&self) -> podstage_core::error::Result<Vec<u32>> {
        let n = self.listings.fetch_add(1, Ordering::SeqCst) + 1;
        let secs = |t: std::time::SystemTime| t.duration_since(UNIX_EPOCH).unwrap().as_secs();
        let elapsed = secs(self.clock.now()) - self.start;
        let Some(table) = (self.script)(elapsed, n) else {
            return Err(Error::new(Code::Internal, "cannot list the scripted /proc"));
        };
        *self.now.lock().unwrap() = Arc::new(table);
        self.table().pids()
    }
    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        self.table().stat(pid)
    }
    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.table().cmdline(pid)
    }
    fn environ(&self, pid: u32) -> ProcRead<Vec<(Vec<u8>, Vec<u8>)>> {
        self.table().environ(pid)
    }
    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        self.table().pid_ns(pid)
    }
    fn inner_pid(&self, pid: u32) -> ProcRead<u32> {
        self.table().inner_pid(pid)
    }
    fn uid(&self, pid: u32) -> ProcRead<u32> {
        self.table().uid(pid)
    }
    fn own_uid(&self) -> u32 {
        self.table().own_uid()
    }
}

/// A context over `script` (see [`Timeline`]).
fn timeline(
    s: &Scene,
    script: impl Fn(u64, usize) -> Option<FakeProcs> + Send + Sync + 'static,
) -> Ctx {
    let start = s.clock.now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    Ctx {
        procs: Arc::new(Timeline {
            clock: s.clock.clone(),
            start,
            listings: AtomicUsize::new(0),
            now: Mutex::new(Arc::new(FakeProcs::new())),
            script: Box::new(script),
        }),
        ..s.ctx()
    }
}

/// Seconds the scene's clock moved since `since`.
fn moved(s: &Scene, since: u64) -> u64 {
    s.clock.now().duration_since(UNIX_EPOCH).unwrap().as_secs() - since
}

fn now(s: &Scene) -> u64 {
    moved(s, 0)
}

/// `loginusers.vdf` with `id` as the account in use, below the Steam root
/// `root`, and `others` listed after it, none the most recent.
fn logged_in(root: &std::path::Path, id: &str, recent: bool, others: &[&str]) {
    let entry = |id: &str, recent: bool| {
        format!(
            "\t\"{id}\"\n\t{{\n\t\t\"AccountName\"\t\t\"player-{}\"\n\t\t\"MostRecent\"\t\t\"{}\"\n\t}}\n",
            &id[id.len() - 1..],
            u8::from(recent)
        )
    };
    let mut users = entry(id, recent);
    for other in others {
        users.push_str(&entry(other, false));
    }
    put(
        root.join("config/loginusers.vdf"),
        format!("\"users\"\n{{\n{users}}}\n").as_bytes(),
    );
}

/// A bootstrapped sandbox whose config adds `rest`.
fn world(rest: &str) -> Scene {
    let s = Scene::planted(&golden::path("provision").join("fresh"));
    s.config(&[], rest);
    s
}

fn blockers(e: &Error) -> Vec<(Code, Vec<StartAnswer>)> {
    assert_eq!(e.code, Code::Blocked, "{e}");
    let found: Vec<Blocker> = serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    found.into_iter().map(|b| (b.code, b.answers)).collect()
}

fn codes(found: &[Blocker]) -> Vec<Code> {
    found.iter().map(|b| b.code).collect()
}

fn local() -> HostLoginPrepare {
    HostLoginPrepare::default()
}

#[test]
fn test_desktop_steam_closed_only_when_allowed_and_running() {
    covers!("R-SBX-11");
    // Runs and the setting allows it: one shutdown, polled until the
    // process is gone (3 s), then provisioning.
    let s = world("");
    let at = now(&s);
    let ctx = timeline(&s, move |t, _| {
        Some(if t < 3 {
            FakeProcs::of(desktop)
        } else {
            FakeProcs::new()
        })
    });
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    s.idle();
    s.idle();
    let lines = Lines::default();
    hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &lines).unwrap();
    s.fake.finish();
    assert_eq!(moved(&s, at), 3, "the poll ends once the process is gone");
    assert!(
        lines
            .take()
            .iter()
            .any(|l| l.starts_with("closing the desktop Steam"))
    );

    // A session that started during the close: podman is asked again
    // after it, before any provisioning and before the lease.
    let s = world("");
    let rels = ["sessions", "data"];
    let before = s.listing(&rels);
    let ctx = timeline(&s, move |t, _| {
        Some(if t < 3 {
            FakeProcs::of(desktop)
        } else {
            FakeProcs::new()
        })
    });
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    s.running();
    let e =
        hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::SessionRunning, "{e}");
    assert_eq!(s.listing(&rels), before);
    assert!(!lease::path(&s.ctx(), &sid()).exists());

    // The setting off: never closed (the scripted runner refuses a call it
    // was not given).
    let s = world("[host]\nclose_desktop_steam = false\n");
    let ctx = s.ctx_with(FakeProcs::of(desktop));
    s.idle();
    s.idle();
    s.idle();
    hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap();
    s.fake.finish();

    // Not running: nothing to close.
    let s = world("");
    s.idle();
    s.idle();
    s.idle();
    hostlogin::prepare(
        &s.ctx(),
        &sid(),
        &Caller::Local,
        &local(),
        &Lines::default(),
    )
    .unwrap();
    s.fake.finish();

    // Whether it runs cannot be told (the listing fails from the close's
    // first look on, for 2 s): it may run, so it is closed and polled.
    let s = world("");
    let at = now(&s);
    let ctx = timeline(&s, move |t, n| (n < 2 || t >= 2).then(FakeProcs::new));
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    s.idle();
    s.idle();
    hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap();
    s.fake.finish();
    assert_eq!(moved(&s, at), 2);
}

/// A session that started during the close, on a HOME where Steam never
/// ran (a first login): no provisioning asks podman there, so the check
/// after the close alone finds it. No lease, no first-login step.
#[test]
fn test_session_started_during_the_close_refuses_a_first_login() {
    covers!("R-SBX-11");
    let s = Scene::new();
    s.config(&[], "");
    let ctx = timeline(&s, move |t, _| {
        Some(if t < 3 {
            FakeProcs::of(desktop)
        } else {
            FakeProcs::new()
        })
    });
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    s.running();
    let lines = Lines::default();
    let e = hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &lines).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::SessionRunning, "{e}");
    assert!(!lease::path(&s.ctx(), &sid()).exists());
    assert!(!lines.take().iter().any(|l| l.starts_with("first login")));
}

#[test]
fn test_desktop_steam_that_stays_refuses_the_login() {
    covers!("R-SBX-11");
    // The sandbox takes a game over and the desktop Steam runs with its
    // account: a close that fails refuses, before any provisioning and
    // before a lease.
    let s = world(TAKEN_OVER);
    logged_in(&s.at(HOST_STEAM), ID_A, true, &[]);
    logged_in(&s.home().join(".local/share/Steam"), ID_A, true, &[]);
    let rels = ["sessions", "data"];
    let before = s.listing(&rels);
    let at = now(&s);
    let ctx = s.ctx_with(FakeProcs::of(desktop));
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    let e =
        hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::DesktopSteamCloseFailed, "{e}");
    assert_eq!(
        e.to_string(),
        hostlogin::desktop_steam_close_failed().to_string()
    );
    assert_eq!(moved(&s, at), 20, "polled 20 times a second apart");
    assert_eq!(s.listing(&rels), before, "nothing provisioned, no lease");
    assert!(!lease::path(&s.ctx(), &sid()).exists());

    // The close off: the account is a gate without answers, nothing closed.
    let s = world(&format!(
        "[host]\nclose_desktop_steam = false\n{TAKEN_OVER}"
    ));
    logged_in(&s.at(HOST_STEAM), ID_A, true, &[]);
    logged_in(&s.home().join(".local/share/Steam"), ID_A, true, &[]);
    let ctx = s.ctx_with(FakeProcs::of(desktop));
    s.idle();
    let found = hostlogin::check(&ctx, &sid(), &Caller::Local, &local()).unwrap();
    assert_eq!(codes(&found), [Code::DesktopSteamAccount]);
    assert!(found[0].answers.is_empty());
    s.idle();
    let e =
        hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap_err();
    assert_eq!(blockers(&e), [(Code::DesktopSteamAccount, vec![])]);
    s.fake.finish();
    assert!(!lease::path(&s.ctx(), &sid()).exists());
}

/// The account rule of the start gates: the sandbox's account in use when
/// its file names one, else every named one.
#[test]
fn test_same_account_follows_the_start_gates() {
    covers!("R-SBX-11");
    let s = world(&format!(
        "[host]\nclose_desktop_steam = false\n{TAKEN_OVER}"
    ));
    let ctx = s.ctx_with(FakeProcs::of(desktop));
    let sandbox = s.home().join(".local/share/Steam");
    logged_in(&s.at(HOST_STEAM), ID_B, true, &[]);
    let check = || {
        s.idle();
        let found = hostlogin::check(&ctx, &sid(), &Caller::Local, &local()).unwrap();
        s.fake.finish();
        codes(&found)
    };
    // In use: ID_A; ID_B is listed too. Not the same account.
    logged_in(&sandbox, ID_A, true, &[ID_B]);
    assert_eq!(check(), []);
    // None in use: every named account counts, ID_B among them.
    logged_in(&sandbox, ID_A, false, &[ID_B]);
    assert_eq!(check(), [Code::DesktopSteamAccount]);
}

#[test]
fn test_steam_off_and_busy_gates() {
    covers!("R-SBX-11");
    // A sandbox without Steam: steam_off alone, whatever else holds.
    let s = world("");
    let cfg = s.paths.config_file();
    let mut text = fs::read_to_string(&cfg).unwrap();
    text.push_str("steam = false\n");
    fs::write(&cfg, text).unwrap();
    let open = s.ctx_with(FakeProcs::of(|p| {
        steam_of(p, &s.home());
        desktop(p);
    }));
    let device = podstage_testkit::device();
    s.idle();
    let found = hostlogin::check(&open, &sid(), &device, &local()).unwrap();
    assert_eq!(codes(&found), [Code::SteamOff]);
    s.idle();
    let e =
        hostlogin::prepare(&open, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap_err();
    assert_eq!(blockers(&e), [(Code::SteamOff, vec![])]);
    s.fake.finish();

    // Another call holds the sandbox's session lock: busy, last; the
    // prepare itself waits for the lock and answers busy.
    let s = world("");
    let (held, release) = (mpsc::channel(), mpsc::channel::<()>());
    let other = s.ctx();
    let holder = thread::spawn(move || {
        let _lock = locks::sandbox(&other, &sid(), locks::SESSION_WAIT).unwrap();
        held.0.send(()).unwrap();
        release.1.recv().unwrap();
    });
    held.1.recv().unwrap();
    let open = s.ctx_with(FakeProcs::of(|p| steam_of(p, &s.home())));
    s.idle();
    let found = hostlogin::check(&open, &sid(), &Caller::Local, &local()).unwrap();
    assert_eq!(codes(&found), [Code::SandboxSteamOpen, Code::Busy]);
    s.fake.finish();
    let e = hostlogin::prepare(
        &s.ctx(),
        &sid(),
        &Caller::Local,
        &local(),
        &Lines::default(),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e}");
    release.0.send(()).unwrap();
    holder.join().unwrap();
}

/// "Always close the desktop Steam" is stored once the gates passed, as
/// at a start: a gate that blocks stores nothing, a refusal after the
/// gates (a desktop Steam that stays) keeps what was stored.
#[test]
fn test_always_close_is_stored_once_the_gates_pass() {
    covers!("R-SBX-11");
    let always = HostLoginPrepare {
        confirm_desktop_steam: false,
        always_close_desktop_steam: true,
    };
    let stored = |s: &Scene| {
        fs::read_to_string(s.paths.config_file())
            .unwrap()
            .contains("close_desktop_steam_remote = true")
    };
    let s = world("");
    let open = s.ctx_with(FakeProcs::of(|p| steam_of(p, &s.home())));
    s.idle();
    let e =
        hostlogin::prepare(&open, &sid(), &Caller::Local, &always, &Lines::default()).unwrap_err();
    assert_eq!(blockers(&e), [(Code::SandboxSteamOpen, vec![])]);
    s.fake.finish();
    assert!(!stored(&s));
    s.idle();
    s.idle();
    s.idle();
    hostlogin::prepare(&s.ctx(), &sid(), &Caller::Local, &always, &Lines::default()).unwrap();
    s.fake.finish();
    assert!(stored(&s));

    // The desktop Steam with the sandbox's account stays: the prepare is
    // refused after the store, the answer stays stored.
    let s = world(TAKEN_OVER);
    logged_in(&s.at(HOST_STEAM), ID_A, true, &[]);
    logged_in(&s.home().join(".local/share/Steam"), ID_A, true, &[]);
    let ctx = s.ctx_with(FakeProcs::of(desktop));
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    let e =
        hostlogin::prepare(&ctx, &sid(), &Caller::Local, &always, &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::DesktopSteamCloseFailed, "{e}");
    assert!(stored(&s));
}

/// The sandbox's Steam opened while the desktop Steam closed: the
/// provisioning finds it, and the prepare ends blocked with
/// `sandbox_steam_open` without answers, as its gate does. No lease,
/// nothing written.
#[test]
fn test_sandbox_steam_opened_during_the_prepare_blocks_it() {
    covers!("R-SBX-11", "F-SBX-09");
    let s = world("");
    let home = s.home();
    let ctx = timeline(&s, move |t, _| {
        Some(if t < 1 {
            FakeProcs::of(desktop)
        } else {
            FakeProcs::of(|p| steam_of(p, &home))
        })
    });
    let rels = ["sessions", "data"];
    let before = s.listing(&rels);
    s.idle();
    s.fake.expect(SHUTDOWN, ran(0, ""));
    s.idle();
    s.idle();
    let e =
        hostlogin::prepare(&ctx, &sid(), &Caller::Local, &local(), &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(blockers(&e), [(Code::SandboxSteamOpen, vec![])]);
    assert_eq!(s.listing(&rels), before);
    assert!(!lease::path(&s.ctx(), &sid()).exists());
}

/// The operations of the host login answer only a caller at the host:
/// the prepare closes the desktop Steam and its answer starts a program
/// on the desktop. Refused before anything is read or asked.
#[test]
fn test_host_login_operations_are_local_only() {
    covers!("F-SBX-09");
    let s = world("");
    let rels = ["sessions", "data", "config"];
    let before = s.listing(&rels);
    let ctx = s.ctx_with(FakeProcs::of(desktop));
    let device = podstage_testkit::device;
    let lines = Lines::default();
    let refusals = [
        ops::host_login_check(&ctx, device(), &sid(), &local()).map(drop),
        ops::host_login_prepare(&ctx, device(), &sid(), local(), &lines).map(drop),
        ops::host_login_finish(
            &ctx,
            device(),
            &sid(),
            HostLoginFinish {
                lease: "0".repeat(32),
            },
            &lines,
        )
        .map(drop),
    ];
    for refusal in refusals {
        assert_eq!(refusal.unwrap_err().code, Code::LocalOnly);
    }
    s.fake.finish();
    assert_eq!(s.listing(&rels), before);
    assert!(lines.take().is_empty());
}

/// The pre-check the service runs before it starts the prepare job: the
/// refusals of a running session come at once, then the gates.
#[test]
fn test_pre_check_answers_before_the_job() {
    covers!("R-SBX-11", "F-SBX-09");
    let s = world("");
    let open = s.ctx_with(FakeProcs::of(|p| steam_of(p, &s.home())));
    for (podman, want) in [
        (Scene::running as fn(&Scene), Code::SessionRunning),
        (Scene::foreign, Code::OtherSession),
    ] {
        podman(&s);
        let e = ops::host_login_check(&open, Caller::Local, &sid(), &local()).unwrap_err();
        assert_eq!(e.code, want, "{e}");
    }
    s.fake.expect(PS, Outcome::NoAnswer);
    let e = ops::host_login_check(&open, Caller::Local, &sid(), &local()).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    s.idle();
    let found = ops::host_login_check(&open, Caller::Local, &sid(), &local()).unwrap();
    assert_eq!(codes(&found), [Code::SandboxSteamOpen]);
    s.fake.finish();
    assert!(
        !s.at(STEAMAPPS).join("compatdata").exists(),
        "nothing written"
    );
}
