//! The host login as one job (F-SBX-09, F-SET-06): prepare, the sandbox's
//! Steam as a transient unit of the user manager, its end, and the finish
//! on every way out. No program runs: `systemd-run` is the testkit's
//! runner, and a Steam is a process the test adds to the fake table.

use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use podstage_core::lease;
use podstage_core::run::{Cmd, Ctx, Outcome, Progress};
use podstage_core::sandbox::hostlogin_run;
use podstage_core::steam::Fact;
use podstage_proto::api::LoginState;
use podstage_proto::{Code, Sid};
use podstage_testkit::{FakeProcs, FixedClock, World, covers};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n";

struct Quiet;

impl Progress for Quiet {
    fn step(&self, _line: &str) {}
}

fn sid() -> Sid {
    Sid::parse("stream-a").unwrap()
}

fn home(w: &World) -> PathBuf {
    w.paths().data_dir.join("homes/stream-a")
}

fn lease_file(w: &World) -> PathBuf {
    w.paths().state_dir().join("leases/stream-a.json")
}

/// A desktop session: the user manager holds a Wayland display.
fn desktop(w: &World) {
    w.run()
        .on("systemctl", ["--user", "show-environment"])
        .ok("HOME=/home/player\nLANG=C.UTF-8\nWAYLAND_DISPLAY=wayland-0\n");
}

/// A world with the sandbox `stream-a`, podman idle and a desktop.
fn world() -> World {
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    desktop(&w);
    w
}

fn args(cmd: &Cmd) -> Vec<String> {
    cmd.args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn calls_of(w: &World, program: &str) -> Vec<Cmd> {
    w.run()
        .calls()
        .into_iter()
        .filter(|c| c.program == program)
        .collect()
}

#[test]
fn test_host_login_finishes_on_every_way_out() {
    covers!("F-SBX-09", "F-SET-06");
    type Reply = fn(&World);
    let ok: Result<(), Code> = Ok(());
    let cases: [(&str, Reply, Result<(), Code>); 6] = [
        (
            "steam closed",
            |w| w.run().on("systemd-run", [""; 0]).ok(""),
            ok,
        ),
        (
            "steam exited with a status",
            |w| w.run().on("systemd-run", [""; 0]).ran(1, "", ""),
            ok,
        ),
        (
            "steam missing",
            |w| w.run().on("systemd-run", [""; 0]).ran(203, "", ""),
            Err(Code::UnitFailed),
        ),
        (
            "systemd-run missing",
            |w| w.run().on("systemd-run", [""; 0]).not_found(),
            Err(Code::UnitFailed),
        ),
        (
            "unit not started",
            |w| {
                w.run().on("systemd-run", [""; 0]).ran(
                    1,
                    "",
                    "Failed to start transient service unit: Unit podstage-login-stream-a.service \
                     already exists.\n",
                )
            },
            Err(Code::UnitFailed),
        ),
        // The wait passed without a Steam ever seen: the finish finds the
        // lease run out, and it gates nothing.
        (
            "wait passed",
            |w| w.run().on("systemd-run", [""; 0]).no_answer(),
            Err(Code::LeaseEnded),
        ),
    ];
    for (name, reply, want) in cases {
        let w = world();
        reply(&w);
        let got = hostlogin_run::run(&w.ctx(), &sid(), &Quiet);
        match (&got, want) {
            (Ok(done), Ok(())) => {
                assert_eq!(done.sandbox, sid(), "{name}");
                assert_eq!(done.login, LoginState::None, "{name}");
            }
            (Err(e), Err(code)) => assert_eq!(e.code, code, "{name}: {e}"),
            _ => panic!("{name}: {got:?}"),
        }
        // The finish ran: the lease is gone, or gates nothing.
        let state = lease::read(&w.ctx(), &sid(), Fact::No).unwrap();
        assert!(!state.lives(), "{name}: {state:?}");
        if want != Err(Code::LeaseEnded) {
            assert!(!lease_file(&w).exists(), "{name}");
        }
        let run = calls_of(&w, "systemd-run");
        assert_eq!(run.len(), 1, "{name}");
        let home = home(&w);
        let home = home.to_str().unwrap();
        let argv = args(&run[0]);
        assert_eq!(
            argv[..6],
            [
                "--user",
                "--collect",
                "--wait",
                "--quiet",
                "--unit=podstage-login-stream-a",
                "--description=podstage host login of stream-a",
            ],
            "{name}"
        );
        assert!(argv.contains(&format!("--setenv=HOME={home}")), "{argv:?}");
        assert!(
            argv.contains(&format!("--setenv=XDG_DATA_HOME={home}/.local/share")),
            "{argv:?}"
        );
        assert_eq!(argv[argv.len() - 2..], ["--", "steam"], "{name}");
        assert_eq!(run[0].timeout, hostlogin_run::WAIT, "{name}");
    }

    // The job thread unwinds while Steam runs: the finish still runs.
    let w = world();
    w.run()
        .on("systemd-run", [""; 0])
        .answer_with(|_| panic!("the job ends here"));
    let ctx = w.ctx();
    let unwound = panic::catch_unwind(AssertUnwindSafe(|| {
        hostlogin_run::run(&ctx, &sid(), &Quiet)
    }));
    assert!(unwound.is_err());
    assert!(!lease_file(&w).exists());

    // Refused before the prepare: no lease is taken and no unit started.
    let w = World::new();
    w.config(CONFIG);
    let env = ["--user", "show-environment"];
    w.run().on("systemctl", env).once().no_answer();
    w.run()
        .on("systemctl", env)
        .ok("HOME=/home/player\nDISPLAY=\n");
    let e = hostlogin_run::display(&w.ctx()).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    let e = hostlogin_run::run(&w.ctx(), &sid(), &Quiet).unwrap_err();
    assert_eq!(e.code, Code::NoDisplay, "{e}");
    let e = hostlogin_run::check(&w.ctx(), &sid()).unwrap_err();
    assert_eq!(e.code, Code::NoDisplay, "{e}");
    let programs: Vec<String> = w
        .run()
        .calls()
        .iter()
        .map(|c| c.program.to_string_lossy().into_owned())
        .collect();
    assert!(programs.iter().all(|p| p == "systemctl"), "{programs:?}");
    assert!(!lease_file(&w).exists());
    assert!(!home(&w).exists());
}

/// A unit that did not start, then a finish that fails too: the job's
/// answer and the log name the finish's reason, so the lease it left is
/// explained.
#[test]
fn test_a_failed_finish_after_a_failed_start_is_named() {
    covers!("F-SBX-09");
    let w = world();
    let config = w.paths().config_file();
    w.run().on("systemd-run", [""; 0]).answer_with(move |_| {
        // The finish reads the config first: it fails now.
        fs::write(&config, "schema = [").unwrap();
        Outcome::Ran {
            status: 1,
            out: String::new(),
            err: "Failed to start transient service unit: Access denied\n".to_owned(),
            truncated: false,
        }
    });
    let e = hostlogin_run::run(&w.ctx(), &sid(), &Quiet).unwrap_err();
    assert_eq!(e.code, Code::UnitFailed, "{e}");
    assert!(e.detail.contains("Access denied"), "{e}");
    assert!(e.detail.contains("the finish failed too"), "{e}");
    assert!(e.detail.contains("config"), "{e}");
    // The lease is still there, waiting out its time.
    assert!(lease_file(&w).exists());
}

/// A login longer than the lease's wait: the job records its Steam's
/// sighting while it waits, so the finish still holds the lease.
#[test]
fn test_host_login_keeps_its_lease_while_steam_runs() {
    covers!("F-SBX-09");
    let w = world();
    let procs = Arc::new(FakeProcs::new());
    let clock = Arc::new(FixedClock::new());
    let ctx = Ctx {
        procs: procs.clone(),
        clock: clock.clone(),
        ..w.ctx()
    };
    let (home, lease) = (home(&w), lease_file(&w));
    w.run().on("systemd-run", [""; 0]).answer_with(move |_| {
        procs
            .add_complete(40, "steam")
            .cmdline(["/usr/lib/steam/steam"])
            .environ([("HOME", home.to_str().unwrap())]);
        let seen = until_seen(&lease);
        procs.remove(40);
        clock.advance(Duration::from_secs(600));
        assert!(seen, "the lease never recorded its Steam");
        Outcome::Ran {
            status: 0,
            out: String::new(),
            err: String::new(),
            truncated: false,
        }
    });
    let done = hostlogin_run::run(&ctx, &sid(), &Quiet).unwrap();
    assert_eq!(done.sandbox, sid());
    assert!(!lease_file(&w).exists());
}

/// Whether the lease file at `path` records a sighting in time.
fn until_seen(path: &Path) -> bool {
    let deadline = podstage_testkit::wait::deadline();
    while Instant::now() < deadline {
        let seen = fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| v["seen"].is_u64());
        if seen {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn test_host_login_refused_while_the_sandbox_runs() {
    covers!("F-SBX-09", "R-SBX-11");
    // The session of the sandbox runs.
    let w = World::new();
    w.config(CONFIG);
    desktop(&w);
    let p = w.run().podman();
    p.image("img1").add();
    p.container("podstage-session-stream-a")
        .id("aaa")
        .image("img1")
        .session("stream-a")
        .add();
    let e = hostlogin_run::check(&w.ctx(), &sid()).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e}");
    let e = hostlogin_run::run(&w.ctx(), &sid(), &Quiet).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e}");
    assert!(calls_of(&w, "systemd-run").is_empty());
    assert!(!lease_file(&w).exists());

    // Its Steam is open on the host: a blocker, and the job is blocked.
    let w = world();
    fs::create_dir_all(home(&w)).unwrap();
    w.procs()
        .add_complete(40, "steam")
        .cmdline(["/usr/lib/steam/steam"])
        .environ([("HOME", home(&w).to_str().unwrap())]);
    let blockers = hostlogin_run::check(&w.ctx(), &sid()).unwrap();
    assert_eq!(blockers[0].code, Code::SandboxSteamOpen, "{blockers:?}");
    let e = hostlogin_run::run(&w.ctx(), &sid(), &Quiet).unwrap_err();
    assert_eq!(e.code, Code::Blocked, "{e}");
    assert!(calls_of(&w, "systemd-run").is_empty());
}
