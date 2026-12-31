//! The Steam steps of a start (R-SES-01): the sandbox's Steam on the
//! desktop closed or refused, the desktop Steam with the sandbox's account
//! refused after a close, its take-overs left out by the answer, or
//! blocked when it started after the gates; the host login lease ended
//! once the start owns the HOME, kept by a start that is refused; an
//! explicit Big Picture start of a sandbox without Steam.

use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_core::auth::rights::Grant;
use podstage_core::auth::{devices, invite};
use podstage_core::lease;
use podstage_core::locks;
use podstage_core::run::{Caller, Cmd, Outcome};
use podstage_core::sandbox::hostlogin;
use podstage_core::session::lifecycle;
use podstage_core::steam::Fact;
use podstage_proto::Code;
use podstage_proto::api::{DeviceRight, Surface};
use podstage_testkit::{FakeProcs, Lines, covers};

use super::scene::*;
use super::start::blocker_codes;

const SHUTDOWN: [&str; 1] = ["-shutdown"];
const SANDBOX_STEAM: u32 = 3001;
const DESKTOP_STEAM: u32 = 3002;

/// A Steam helper of the own user whose HOME is `home`.
fn helper(procs: &FakeProcs, pid: u32, home: &Path) {
    procs
        .add_complete(pid, "steamwebhelper")
        .home(home.to_str().unwrap());
}

fn home_of(cmd: &Cmd) -> Option<PathBuf> {
    cmd.env
        .iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v))
}

/// A start of `name` with the launcher surface.
fn launcher(name: &str) -> podstage_proto::api::StartRequest {
    let mut r = req(name);
    r.surface = Some(Surface::Podstage);
    r
}

fn ran_ok() -> Outcome {
    Outcome::Ran {
        status: 0,
        out: String::new(),
        err: String::new(),
        truncated: false,
    }
}

fn no_run(s: &Scene) -> bool {
    s.podman_calls().iter().all(|c| c[0] != "run")
}

/// A host login lease of `name`, taken under its session lock.
fn lease_of(s: &Scene, name: &str) {
    let guard = locks::sandbox(&s.ctx, &sid(name), Duration::ZERO).unwrap();
    lease::take(&s.ctx, &sid(name), Fact::No).unwrap();
    drop(guard);
}

fn leased(s: &Scene, name: &str) -> bool {
    lease::path(&s.ctx, &sid(name)).exists()
}

/// stream-a with Steam (launcher surface by request), its Steam open on
/// the desktop.
fn sandbox_steam_open(base: u16) -> Scene {
    let s = scene(base);
    s.config("steam = true", "");
    s.runs();
    helper(&s.procs, SANDBOX_STEAM, &s.home("stream-a"));
    s
}

#[test]
fn test_the_sandbox_steam_is_closed_or_the_start_refused() {
    covers!("R-SES-01");
    let mut answered = launcher("stream-a");
    answered.close_sandbox_steam = true;

    // It stays open: refused before the container, the state removed.
    let s = sandbox_steam_open(20000);
    s.w.run().on("steam", SHUTDOWN).answer(ran_ok());
    let e = s.start_req(&answered, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamCloseFailed, "{e}");
    assert!(s.record("stream-a").is_none());
    assert!(no_run(&s));

    // It closes on the shutdown, which names the sandbox's HOME.
    let s = sandbox_steam_open(20000);
    let (procs, home) = (s.procs.clone(), s.home("stream-a"));
    s.w.run()
        .on("steam", SHUTDOWN)
        .answer_with(move |cmd: &Cmd| {
            assert_eq!(home_of(cmd).as_deref(), Some(home.as_path()));
            assert_eq!(cmd.timeout, Duration::from_secs(30));
            procs.remove(SANDBOX_STEAM);
            ran_ok()
        });
    s.start_req(&answered, &Lines::default()).unwrap();
    assert!(s.record("stream-a").is_some());
}

#[test]
fn test_the_host_login_lease_ends_once_the_start_owns_the_home() {
    covers!("R-SES-01");
    // A lease that ran out ends with a start that closes nothing.
    let s = scene(20600);
    s.runs();
    lease_of(&s, "stream-a");
    s.w.advance(lease::WAIT + Duration::from_secs(1));
    assert!(leased(&s, "stream-a"));
    s.start("stream-a").unwrap();
    assert!(!leased(&s, "stream-a"));

    // A lease whose Steam runs ends once that Steam is closed.
    let mut answered = launcher("stream-a");
    answered.close_sandbox_steam = true;
    let s = sandbox_steam_open(20600);
    lease_of(&s, "stream-a");
    let procs = s.procs.clone();
    s.w.run().on("steam", SHUTDOWN).answer_with(move |_| {
        procs.remove(SANDBOX_STEAM);
        ran_ok()
    });
    s.start_req(&answered, &Lines::default()).unwrap();
    assert!(!leased(&s, "stream-a"));

    // A close that fails refuses the start and leaves the lease: the host
    // login goes on.
    let s = sandbox_steam_open(20600);
    lease_of(&s, "stream-a");
    s.w.run().on("steam", SHUTDOWN).answer(ran_ok());
    let e = s.start_req(&answered, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamCloseFailed, "{e}");
    assert!(leased(&s, "stream-a"));
}

/// A Big Picture scene: stream-a logged in as `player_one`, the desktop
/// Steam's login the same account, a game in the desktop's prefix
/// (`example-game`) and a native one (`demo-racer`); `host` goes into the
/// `[host]` table. Nothing runs yet.
fn taken_over(base: u16, host: &str) -> Scene {
    let s = bare(base);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    s.w.host_steam().logged_in("player_one");
    let root = s.root();
    let target = root.join("games/example/Example.exe");
    put(&target, b"MZ");
    let home = s.ctx.paths.home.clone().unwrap();
    std::fs::create_dir_all(home.join("desktop/compatdata/4242/pfx")).unwrap();
    let racer = root.join("games/racer/run.sh");
    put(&racer, b"#!/bin/sh\n");
    let tail = format!(
        "\n[host]\n{host}\n\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
         kind = \"proton\"\ntarget = \"{}\"\nprefix_mode = \"desktop\"\n\
         prefix_path = \"~/desktop/compatdata/4242\"\n\n\
         [[game]]\nid = \"demo-racer\"\nname = \"Demo Racer\"\nkind = \"native\"\n\
         target = \"{}\"\nprefix_mode = \"none\"\n",
        target.display(),
        racer.display()
    );
    s.config_with("steam = true", "", &tail);
    s.runs();
    s
}

/// The desktop's Steam helper: its HOME is the desktop user's.
fn desktop_steam(s: &Scene) {
    let home = s.ctx.paths.home.clone().unwrap();
    helper(&s.procs, DESKTOP_STEAM, &home);
}

#[test]
fn test_a_desktop_steam_on_the_account_refuses_even_forced_after_a_close() {
    covers!("R-SES-01");
    // Nothing in the way: the take-over is kept.
    let s = taken_over(21200, "close_desktop_steam = true");
    s.start("stream-a").unwrap();
    let kept = s.record("stream-a").unwrap().kept;
    assert!(kept.contains(&"example-game".to_owned()), "{kept:?}");

    // The desktop Steam with the sandbox's account does not close. The
    // shutdown and the refusal are the host login's.
    let s = taken_over(21200, "close_desktop_steam = true");
    desktop_steam(&s);
    s.w.run().on("steam", SHUTDOWN).answer_with(|cmd: &Cmd| {
        assert_eq!(cmd.timeout, Duration::from_secs(30));
        assert!(home_of(cmd).is_none(), "the desktop's own environment");
        ran_ok()
    });
    let mut forced = req("stream-a");
    forced.force = true;
    let e = s.start_req(&forced, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::DesktopSteamCloseFailed, "{e}");
    assert_eq!(
        e.to_string(),
        hostlogin::desktop_steam_close_failed().to_string()
    );
    assert!(s.record("stream-a").is_none());
    assert!(no_run(&s));
}

#[test]
fn test_the_answer_leaves_the_take_overs_out() {
    covers!("R-SES-01");
    let s = taken_over(21800, "close_desktop_steam = false");
    desktop_steam(&s);
    // Unanswered, the gates block.
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::DesktopSteamAccount]);
    // Answered, the start leaves the take-over out of the state, the games
    // list and the mounts, and keeps the rest.
    let mut answered = req("stream-a");
    answered.leave_out_taken_over = true;
    s.start_req(&answered, &Lines::default()).unwrap();
    assert_eq!(s.record("stream-a").unwrap().kept, ["demo-racer"]);
    let list = s.games_json("stream-a");
    let row = |id: &str| {
        list["games"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == id)
            .unwrap()
            .clone()
    };
    assert_ne!(row("example-game")["reason"], "");
    assert_eq!(row("demo-racer")["reason"], "");
    let prefix = s.ctx.paths.home.clone().unwrap().join("desktop/compatdata");
    let args = s.last_run();
    assert!(
        args.iter().all(|a| !a.contains(prefix.to_str().unwrap())),
        "{args:#?}"
    );
}

#[test]
fn test_a_desktop_steam_started_after_the_gates_blocks() {
    covers!("R-SES-01");
    // The gates see no desktop Steam; it opens while the start closes the
    // sandbox's own.
    let s = taken_over(22400, "close_desktop_steam = false");
    helper(&s.procs, SANDBOX_STEAM, &s.home("stream-a"));
    let procs = s.procs.clone();
    let desktop_home = s.ctx.paths.home.clone().unwrap();
    s.w.run().on("steam", SHUTDOWN).answer_with(move |_| {
        procs.remove(SANDBOX_STEAM);
        helper(&procs, DESKTOP_STEAM, &desktop_home);
        ran_ok()
    });
    let mut answered = req("stream-a");
    answered.close_sandbox_steam = true;
    let e = s.start_req(&answered, &Lines::default()).unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::DesktopSteamAccount]);
    let found: Vec<podstage_proto::Blocker> =
        serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    assert!(!found[0].answers.is_empty(), "{found:?}");
    assert!(s.record("stream-a").is_none());
    assert!(no_run(&s));
}

#[test]
fn test_big_picture_without_steam_is_refused() {
    covers!("R-SES-01");
    let s = scene(23000);
    s.runs();
    let mut asked = req("stream-a");
    asked.surface = Some(Surface::Bigpicture);
    let e = s.start_req(&asked, &Lines::default()).unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::SteamOff]);
    assert!(s.record("stream-a").is_none());
    // Without a surface the launcher starts.
    s.start("stream-a").unwrap();
}

/// A device that only plays.
fn tablet(s: &Scene) -> devices::Device {
    let inv = invite::create(&s.ctx, None, Grant::of(DeviceRight::Play)).unwrap();
    let token = invite::redeem(&s.ctx, inv.code.as_str(), "tablet").unwrap();
    devices::verify(&s.ctx, token.as_str()).unwrap().unwrap()
}

/// The answer to close the desktop's Steam, of a device lowered while its
/// start waited for the session lock, is none; what the host set closes it
/// for every device.
#[test]
fn test_a_device_of_play_closes_the_desktop_steam_by_the_setting_only() {
    covers!("F-SES-08", "F-DEV-16");
    for (host, closes) in [
        ("close_desktop_steam = false", false),
        (
            "close_desktop_steam = true\nclose_desktop_steam_remote = true",
            true,
        ),
    ] {
        let s = taken_over(23600, host);
        desktop_steam(&s);
        let procs = s.procs.clone();
        s.w.run().on("steam", SHUTDOWN).answer_with(move |_| {
            procs.remove(DESKTOP_STEAM);
            ran_ok()
        });
        let caller = Caller::Device(tablet(&s).id);
        let mut asked = req("stream-a");
        asked.confirm_desktop_steam = true;
        let started = lifecycle::start_on(&s.ctx, caller, &asked, &Lines::default(), &s.host);
        if closes {
            started.unwrap();
        } else {
            assert_eq!(
                blocker_codes(&started.unwrap_err()),
                [Code::DesktopSteamAccount]
            );
            assert!(no_run(&s));
        }
    }
}

/// The surface a person asks for becomes the sandbox's; one a device that
/// only plays asks for runs its session and changes no setting. "Always
/// close the desktop Steam" from a device lowered while its start waited
/// for the session lock is no answer.
#[test]
fn test_a_device_of_play_stores_nothing_with_its_start() {
    covers!("F-SES-08", "F-DEV-16");
    let s = scene(23300);
    s.config("steam = true\n", "");
    let tablet = tablet(&s);
    let start = |asked: &podstage_proto::api::StartRequest| {
        s.runs();
        let caller = Caller::Device(tablet.id.clone());
        lifecycle::start_on(&s.ctx, caller, asked, &Lines::default(), &s.host).unwrap();
        lifecycle::stop(&s.ctx, &sid("stream-a"), None).unwrap();
    };
    let before = std::fs::read(s.ctx.paths.config_file()).unwrap();
    let mut asked = launcher("stream-a");
    asked.always_close_desktop_steam = true;
    start(&asked);
    assert_eq!(std::fs::read(s.ctx.paths.config_file()).unwrap(), before);
    devices::set_right(&s.ctx, "tablet", DeviceRight::Manage).unwrap();
    start(&asked);
    let after = std::fs::read_to_string(s.ctx.paths.config_file()).unwrap();
    assert!(after.contains("surface = \"podstage\""), "{after}");
    assert!(
        after.contains("close_desktop_steam_remote = true"),
        "{after}"
    );
}
