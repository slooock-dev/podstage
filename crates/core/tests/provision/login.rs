//! The host login: prepare and finish around the Steam the app starts on
//! the desktop, and their refusals. Nothing here starts a program: the
//! core hands the Steam command to its caller.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use podstage_core::error::Error;
use podstage_core::lease::{self, State};
use podstage_core::locks;
use podstage_core::run::{Caller, Outcome};
use podstage_core::sandbox::{hostlogin, provision};
use podstage_core::steam::Fact;
use podstage_core::sys::Clock;
use podstage_proto::api::{
    HostLoginDone, HostLoginFinish, HostLoginLaunch, HostLoginPrepare, LoginState, StartAnswer,
};
use podstage_proto::{Code, Sid};
use podstage_testkit::{FakeProcs, Lines, covers, golden};

use super::scene::{self, HOST_STEAM, Scene, desktop_steam, sid, steam_of};
use crate::fixtures::PS;

/// Whether Steam ran in the scene's HOME once.
fn bootstrapped(s: &Scene) -> bool {
    s.home().join(".local/share/Steam/steamapps").exists()
}

/// A prepare at the host with podman idle; the launch it answers is the
/// sandbox's Steam with only the HOME and XDG folders repointed. podman
/// is asked at the start, again after the desktop Steam close, and by the
/// provisioning once Steam ran in the HOME.
pub fn prepare(s: &Scene, lines: &Lines) -> HostLoginLaunch {
    s.idle();
    s.idle();
    if bootstrapped(s) {
        s.idle();
    }
    let req = HostLoginPrepare::default();
    let launch = hostlogin::prepare(&s.ctx(), &sid(), &Caller::Local, &req, lines).unwrap();
    s.fake.finish();
    let home = s.home();
    assert_eq!(launch.argv, ["steam"]);
    let env: Vec<(&str, String)> = launch
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    let at = |rel: &str| home.join(rel).to_str().unwrap().to_owned();
    assert_eq!(
        env,
        [
            ("HOME", at("")),
            ("XDG_CACHE_HOME", at(".cache")),
            ("XDG_CONFIG_HOME", at(".config")),
            ("XDG_DATA_HOME", at(".local/share")),
            ("XDG_STATE_HOME", at(".local/state")),
        ]
        .map(|(k, v)| (k, v.trim_end_matches('/').to_owned()))
    );
    assert_eq!(launch.lease.len(), 32);
    assert_eq!(launch.lease_wait_s, 120);
    launch
}

/// A finish of `lease` with podman idle: asked by the finish, and again
/// by the provisioning once Steam ran in the HOME.
pub fn finish(s: &Scene, lease: &str, lines: &Lines) -> HostLoginDone {
    s.idle();
    if bootstrapped(s) {
        s.idle();
    }
    let req = HostLoginFinish {
        lease: lease.to_owned(),
    };
    let done = hostlogin::finish(&s.ctx(), &sid(), &req, lines).unwrap();
    s.fake.finish();
    assert_eq!(done.sandbox, sid());
    done
}

fn codes(blockers: &[podstage_proto::Blocker]) -> Vec<(Code, Vec<StartAnswer>)> {
    blockers
        .iter()
        .map(|b| (b.code, b.answers.clone()))
        .collect()
}

fn blocked(e: Error) -> Vec<(Code, Vec<StartAnswer>)> {
    assert_eq!(e.code, Code::Blocked, "{e}");
    let found: Vec<podstage_proto::Blocker> =
        serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    codes(&found)
}

#[test]
fn test_host_login_refused_while_a_foreign_session_runs() {
    covers!("R-SBX-11", "F-SBX-09", "F-SBX-12");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    // A link that leads the launcher to the desktop install: the prepare
    // drops it, but only past its guards.
    fs::create_dir_all(s.home().join(".steam")).unwrap();
    symlink(s.at(HOST_STEAM), s.home().join(".steam/steam")).unwrap();
    let rels = ["sessions", "data", "config"];
    let before = s.listing(&rels);
    let always = HostLoginPrepare {
        confirm_desktop_steam: false,
        always_close_desktop_steam: true,
    };
    let lines = Lines::default();
    let device = podstage_testkit::device();
    // Steam of the sandbox open and the desktop Steam running: no gate is
    // asked while a session may use the HOME.
    let busy = s.ctx_with(FakeProcs::of(|p| {
        steam_of(p, &s.home());
        desktop_steam(p);
    }));
    for (podman, want) in [
        (Scene::foreign as fn(&Scene), Code::OtherSession),
        (Scene::running, Code::SessionRunning),
    ] {
        podman(&s);
        let e = hostlogin::check(&busy, &sid(), &device, &always).unwrap_err();
        assert_eq!(e.code, want, "{e}");
        podman(&s);
        let e = hostlogin::prepare(&busy, &sid(), &device, &always, &lines).unwrap_err();
        assert_eq!(e.code, want, "{e}");
    }
    s.fake.expect(PS, Outcome::NoAnswer);
    let e = hostlogin::prepare(&busy, &sid(), &device, &always, &lines).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    s.fake.finish();
    // Nothing written: no lease, no stored answer, no link dropped, and no
    // desktop Steam closed (the scripted runner refuses any other call).
    assert_eq!(s.listing(&rels), before);
    assert!(lines.take().is_empty());

    // The gates, in their order, once nothing runs.
    s.idle();
    let found = hostlogin::check(&busy, &sid(), &device, &HostLoginPrepare::default()).unwrap();
    let answers = vec![
        StartAnswer::ConfirmDesktopSteam,
        StartAnswer::AlwaysCloseDesktopSteam,
    ];
    assert_eq!(
        codes(&found),
        [
            (Code::SandboxSteamOpen, vec![]),
            (Code::DesktopSteam, answers)
        ]
    );
    s.idle();
    let e = hostlogin::prepare(&busy, &sid(), &Caller::Local, &always, &lines).unwrap_err();
    assert_eq!(blocked(e), [(Code::SandboxSteamOpen, vec![])]);
    s.fake.finish();
    assert_eq!(s.listing(&rels), before);

    // A lease file that cannot be read does not block the login that
    // replaces it.
    scene::put(lease::path(&s.ctx(), &sid()), b"{not a lease");
    let launch = prepare(&s, &lines);
    assert!(
        !s.home().join(".steam/steam").exists(),
        "the foreign link is dropped"
    );
    // A second prepare while the lease waits: blocked without answers.
    s.idle();
    let e = hostlogin::prepare(&s.ctx(), &sid(), &Caller::Local, &always, &lines).unwrap_err();
    assert_eq!(blocked(e), [(Code::SandboxSteamOpen, vec![])]);
    s.fake.finish();

    // The finish refuses the same way and keeps the lease.
    let req = HostLoginFinish {
        lease: launch.lease.clone(),
    };
    for (podman, want) in [
        (Scene::foreign as fn(&Scene), Code::OtherSession),
        (Scene::running, Code::SessionRunning),
    ] {
        podman(&s);
        let e = hostlogin::finish(&s.ctx(), &sid(), &req, &lines).unwrap_err();
        assert_eq!(e.code, want, "{e}");
    }
    s.fake.finish();
    let waiting = lease::read(&s.ctx(), &sid(), Fact::No).unwrap();
    assert!(matches!(waiting, State::Waiting { ref id, .. } if *id == launch.lease));
    // While its Steam runs the finish fails and the lease lives on.
    s.idle();
    let open = s.ctx_with(FakeProcs::of(|p| steam_of(p, &s.home())));
    let e = hostlogin::finish(&open, &sid(), &req, &lines).unwrap_err();
    assert_eq!(e.code, Code::SandboxSteamOpen, "{e}");
    s.fake.finish();
    // Its Steam has exited: the finish takes the lease and provisions.
    let done = finish(&s, &launch.lease, &lines);
    assert_eq!(
        (done.login, done.provisioned),
        (LoginState::Bootstrapped, true)
    );
    s.idle();
    let e = hostlogin::finish(&s.ctx(), &sid(), &req, &lines).unwrap_err();
    assert_eq!(e.code, Code::LeaseEnded, "{e}");
    s.fake.finish();
    // The answer to close the desktop Steam always was never stored.
    assert!(
        !fs::read_to_string(s.paths.config_file())
            .unwrap()
            .contains("remote")
    );
}

#[test]
fn test_service_start_sweeps_leases_that_gate_nothing() {
    covers!("F-SBX-09");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    let ctx = s.ctx();
    {
        let _lock = locks::sandbox(&ctx, &sid(), locks::SESSION_WAIT).unwrap();
        lease::take(&ctx, &sid(), Fact::No).unwrap();
    }
    // The lease of a sandbox that is gone goes; a waiting one stays.
    let gone = Sid::parse("stream-b").unwrap();
    fs::copy(lease::path(&ctx, &sid()), lease::path(&ctx, &gone)).unwrap();
    assert_eq!(hostlogin::sweep_leases(&ctx).unwrap(), [gone]);
    assert!(lease::path(&ctx, &sid()).exists());
    // Run out: gone.
    s.clock.sleep(lease::WAIT + Duration::from_secs(1));
    assert_eq!(hostlogin::sweep_leases(&ctx).unwrap(), [sid()]);
    // A file that cannot be used: gone, it would gate every start.
    scene::put(lease::path(&ctx, &sid()), b"{not a lease");
    assert_eq!(hostlogin::sweep_leases(&ctx).unwrap(), [sid()]);
    assert!(hostlogin::sweep_leases(&ctx).unwrap().is_empty());
    // Lock files stay.
    let dir = lease::path(&ctx, &sid()).with_file_name("");
    assert!(dir.join("stream-a.lock").exists());

    // A sandbox whose session lock another call holds is skipped; its
    // lease file stays for the next sweep.
    scene::put(lease::path(&ctx, &sid()), b"{not a lease");
    let (held, release) = (mpsc::channel(), mpsc::channel::<()>());
    let other = ctx.clone();
    let holder = thread::spawn(move || {
        let _lock = locks::sandbox(&other, &sid(), locks::SESSION_WAIT).unwrap();
        held.0.send(()).unwrap();
        release.1.recv().unwrap();
    });
    held.1.recv().unwrap();
    assert!(hostlogin::sweep_leases(&ctx).unwrap().is_empty());
    assert!(lease::path(&ctx, &sid()).exists());
    release.0.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(hostlogin::sweep_leases(&ctx).unwrap(), [sid()]);
}

/// The first login: the HOME does not exist yet. The prepare creates it
/// and provisions nothing; the finish provisions nothing while Steam never
/// ran there.
#[test]
fn test_first_login_creates_the_home_and_provisions_nothing() {
    covers!("F-SBX-09", "R-SBX-11");
    let s = Scene::new();
    s.config(&[], "");
    assert!(!s.home().exists());
    let lines = Lines::default();
    let launch = prepare(&s, &lines);
    assert!(s.home().is_dir());
    assert_eq!(
        lines.take(),
        ["first login: Steam sets itself up; games are provisioned at the finish"]
    );
    let done = finish(&s, &launch.lease, &lines);
    assert_eq!((done.login, done.provisioned), (LoginState::None, false));
    assert!(lines.take().is_empty());
    assert!(!lease::path(&s.ctx(), &sid()).exists());
}

/// A lease that cannot be read keeps its own code; one that is no lease
/// is not the one stored.
#[test]
fn test_finish_keeps_the_code_of_a_lease_read_error() {
    covers!("F-SBX-09");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    let req = HostLoginFinish {
        lease: "0".repeat(32),
    };
    let path = lease::path(&s.ctx(), &sid());
    fs::create_dir_all(&path).unwrap();
    s.idle();
    let e = hostlogin::finish(&s.ctx(), &sid(), &req, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    fs::remove_dir(&path).unwrap();
    scene::put(&path, b"{not a lease");
    s.idle();
    let e = hostlogin::finish(&s.ctx(), &sid(), &req, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::LeaseEnded, "{e}");
    s.fake.finish();
    assert!(
        path.exists(),
        "a finish removes no file it cannot read as its lease"
    );
}

/// A provisioning refusal that guards the HOME stops the prepare: here a
/// `steamapps/common` that leads out of the HOME through a link. No lease
/// is left and nothing is written there.
#[test]
fn test_prepare_stops_on_a_provisioning_refusal() {
    covers!("R-SBX-11");
    let case = golden::path("provision").join("fresh");
    let s = Scene::planted(&case);
    s.config(&[], "");
    let elsewhere = s.at("elsewhere/common");
    fs::create_dir_all(&elsewhere).unwrap();
    let common = s.home().join(".local/share/Steam/steamapps/common");
    if common.exists() {
        fs::remove_dir_all(&common).unwrap();
    }
    symlink(&elsewhere, &common).unwrap();
    s.idle();
    s.idle();
    s.idle();
    let e = hostlogin::prepare(
        &s.ctx(),
        &sid(),
        &Caller::Local,
        &HostLoginPrepare::default(),
        &Lines::default(),
    )
    .unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(!lease::path(&s.ctx(), &sid()).exists());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

/// An overlay upper reached through a link (a process in the session
/// container can make `upper/common` one, and the host login's Steam
/// never mounts the overlay): that app's purge and manifest copy are
/// skipped and the run goes on. The finish after a first sign-in answers
/// `HostLoginDone` with one line naming the library and the remedy, the
/// games after the refused one are provisioned; the prepare writes the
/// same line and opens the login; a start keeps refusing. Nothing is
/// removed through the link.
#[test]
fn test_overlay_purge_through_a_link_is_skipped_by_the_login() {
    covers!("R-SBX-11", "F-PRV-04");
    let s = Scene::planted(&golden::path("provision").join("shared-earlier"));
    s.config(&[], "");
    let names = s.overlay_names();
    let common = s
        .paths
        .data_dir
        .join("overlays")
        .join(&names[0].1)
        .join(&names[2].1)
        .join("upper/common");
    let elsewhere = s.at("elsewhere/common");
    fs::create_dir_all(s.at("elsewhere")).unwrap();
    fs::rename(&common, &elsewhere).unwrap();
    symlink(&elsewhere, &common).unwrap();
    let before = s.listing(&["elsewhere"]);
    let library = s.at("lib-a");
    let line = format!(
        "the overlay data of library {} is reached through a link: its stale files were not \
         purged; clear the sandbox's overlay data (sandboxes.clear_overlay)",
        library.display()
    );
    let manifest = s
        .home()
        .join(".local/share/Steam/steamapps/appmanifest_1002.acf");
    let own = fs::read(&manifest).unwrap();

    // A first sign-in: Steam sets the HOME up while the login runs, so
    // the finish provisions.
    let steamapps = s.home().join(".local/share/Steam/steamapps");
    let away = s.at("steamapps-before-login");
    fs::rename(&steamapps, &away).unwrap();
    let lines = Lines::default();
    let launch = prepare(&s, &lines);
    fs::rename(&away, &steamapps).unwrap();
    lines.take();
    let done = finish(&s, &launch.lease, &lines);
    assert_eq!(
        (done.login, done.provisioned),
        (LoginState::Bootstrapped, true)
    );
    let lines = lines.take();
    assert_eq!(lines.iter().filter(|l| **l == line).count(), 1, "{lines:?}");
    for step in [
        "games shared: Demo Racer, Example Game, Sample Quest",
        "Steam tools shared: Proton - Experimental",
        "orphan downloads purged: 3",
    ] {
        assert!(lines.iter().any(|l| l == step), "{step}: {lines:?}");
    }
    assert_eq!(
        fs::read(&manifest).unwrap(),
        own,
        "no copy over a stale upper"
    );
    assert_eq!(s.listing(&["elsewhere"]), before);
    // The steps after it ran: the prefix of the game after it in sort
    // order, the tool's manifest, the kept retraction.
    assert!(steamapps.join("compatdata/1003").is_dir());
    let tool = "appmanifest_1493710.acf";
    let host = s.at(HOST_STEAM).join("steamapps").join(tool);
    assert_eq!(
        fs::read(steamapps.join(tool)).unwrap(),
        fs::read(host).unwrap()
    );
    let kept = format!(
        "kept, the overlay data of library {} is reached through a link: Old Game",
        library.display()
    );
    assert!(lines.contains(&kept), "{lines:?}");

    // A start keeps refusing, naming the library.
    s.idle();
    let e = provision::run(&s.ctx(), &sid(), &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert_eq!(e.extra["overlay_link"], library.to_str().unwrap());

    // The prepare writes the line and opens the login.
    let lines = Lines::default();
    prepare(&s, &lines);
    let lines = lines.take();
    assert_eq!(lines.iter().filter(|l| **l == line).count(), 1, "{lines:?}");
    assert!(lease::path(&s.ctx(), &sid()).exists());
    assert_eq!(s.listing(&["elsewhere"]), before);
}

/// `provisioned` says the desktop's games were shared: false when the
/// run found no desktop Steam or could read none of its libraries.
#[test]
fn test_finish_without_a_readable_desktop_steam_provisions_nothing() {
    covers!("F-SBX-09");
    for dangling in [false, true] {
        let s = Scene::planted(&golden::path("provision").join("fresh"));
        s.config(&[], "");
        let root = s.at(HOST_STEAM);
        if dangling {
            let steamapps = root.join("steamapps");
            fs::rename(&steamapps, s.at("home/player1/steamapps-elsewhere")).unwrap();
            symlink(s.at("mnt/drive/steamapps"), &steamapps).unwrap();
        } else {
            fs::rename(&root, s.at("home/player1/steam-elsewhere")).unwrap();
        }
        let lines = Lines::default();
        let launch = prepare(&s, &lines);
        let done = finish(&s, &launch.lease, &lines);
        assert_eq!(
            (done.login, done.provisioned),
            (LoginState::Bootstrapped, false),
            "dangling {dangling}"
        );
    }
}

/// A HOME that cannot be spelled for Steam's environment (the data folder,
/// and so the default sandbox root, lies below a name that is no UTF-8)
/// is refused by the check and the prepare with `invalid`, before
/// anything is written.
#[test]
fn test_home_that_cannot_be_spelled_is_refused() {
    covers!("R-SBX-12");
    let s = Scene::new();
    put_config_without_home(&s);
    let mut ctx = s.ctx();
    ctx.paths.data_dir = s.at("x").join(OsStr::from_bytes(b"\xff")).join("data");
    let req = HostLoginPrepare::default();
    s.idle();
    let e = hostlogin::check(&ctx, &sid(), &Caller::Local, &req).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    s.idle();
    let e = hostlogin::prepare(&ctx, &sid(), &Caller::Local, &req, &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.detail.contains("no UTF-8"), "{e}");
    assert!(!ctx.paths.data_dir.join("homes/stream-a").exists());
    assert!(!lease::path(&ctx, &sid()).exists());
}

/// A HOME whose folder is missing (an adopted HOME on a disk that is not
/// mounted) is refused with `invalid` naming it, before the lease;
/// nothing is made, the folder neither.
#[test]
fn test_home_whose_folder_is_missing_is_refused_and_nothing_made() {
    covers!("F-SBX-09", "R-SBX-11");
    let s = Scene::new();
    let disk = s.at("disk");
    let home = disk.join("stream-a");
    scene::put(
        s.paths.config_file(),
        format!(
            "schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\nhome = {:?}\n",
            home.to_str().unwrap()
        )
        .as_bytes(),
    );
    s.idle();
    let req = HostLoginPrepare::default();
    let e =
        hostlogin::prepare(&s.ctx(), &sid(), &Caller::Local, &req, &Lines::default()).unwrap_err();
    s.fake.finish();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.extra["fields"]["sandbox[0].home"].is_string(), "{e:?}");
    assert!(e.detail.contains(home.to_str().unwrap()), "{e}");
    assert!(e.detail.contains("nothing was created"), "{e}");
    assert!(!disk.exists());
    assert!(!lease::path(&s.ctx(), &sid()).exists());
}

/// The config: sandbox `stream-a` without a `home`, so its HOME lies in
/// the default sandbox root below the data folder.
fn put_config_without_home(s: &Scene) {
    scene::put(
        s.paths.config_file(),
        b"schema = 1\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n",
    );
}
