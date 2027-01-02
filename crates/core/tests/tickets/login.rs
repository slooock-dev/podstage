//! The streamed login and its finish (F-SES-02, F-SES-03, T-SES-07): a
//! login session streams Steam's sign-in with no provisioning and no game;
//! its finish stops only the checked login session and starts the regular
//! one in its place, at the login's resolution for a sandbox that asks.

use std::fs;
use std::time::Duration;

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::config::{self, Surface};
use podstage_core::ops::idle::{self, Due, IdleWatch, UNUSED_S, Why};
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::{Kind, lifecycle};
use podstage_proto::api::{FinishLogin, LoginRequest, Origin, Started, StreamRequest};
use podstage_proto::host::{HeadCancel, StreamPhase, StreamState};
use podstage_proto::{Blocker, Code};
use podstage_testkit::covers;
use serde_json::json;

use super::scene::*;
use super::support::*;
use super::{ask, prepares, signed_in, ticket};

fn login_req(name: &str) -> LoginRequest {
    LoginRequest {
        sandbox: sid(name),
        resolution: None,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
    }
}

fn finish(name: &str, since: Option<u64>) -> FinishLogin {
    FinishLogin {
        sandbox: sid(name),
        since,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
    }
}

/// stream-a with Steam (and `a` in its entry), its streamer proven.
fn steam_scene(base: u16, a: &str, logged_in: bool) -> Scene {
    let s = bare(base);
    if logged_in {
        s.w.sandbox("stream-a").logged_in("player_one");
    } else {
        s.w.sandbox("stream-a");
    }
    s.w.sandbox("stream-b");
    s.config(&format!("steam = true\n{a}"), "");
    proven(&s);
    s.runs();
    s
}

fn log_in(s: &Scene, req: LoginRequest) -> Started {
    play::login_on(&s.ctx, Caller::Local, req, &Lines::default(), &s.host).unwrap()
}

fn finish_on(s: &Scene, req: FinishLogin) -> podstage_core::error::Result<Started> {
    play::finish_login_on(&s.ctx, Caller::Local, req, &Lines::default(), &s.host)
}

fn codes(e: &podstage_core::error::Error) -> Vec<Code> {
    let blockers: Vec<Blocker> = serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    blockers.iter().map(|b| b.code).collect()
}

#[test]
fn test_login_skips_provisioning_and_app() {
    covers!("F-SES-02", "F-BSD-01");
    // A sandbox whose Steam has no login: a login is what it needs.
    let s = steam_scene(16000, "", false);
    let deck = signed_in(&s, "steamdeck");
    let caller = Caller::Device(deck.id.clone());
    let req = login_req("stream-a");
    play::login_request(&s.ctx, &caller, &req).unwrap();
    play::login_gate(&s.ctx, caller.clone(), &req).unwrap();
    let lines = Lines::default();
    play::login_on(&s.ctx, caller.clone(), req.clone(), &lines, &s.host).unwrap();
    let all = lines.all();
    assert!(
        !all.iter()
            .any(|l| l.contains("no desktop Steam found") || l.contains("games shared")),
        "no provisioning: {all:?}"
    );
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.kind, Kind::Login);
    assert_eq!(record.surface, Surface::Bigpicture);
    assert!(record.kept.is_empty());
    assert_eq!(s.games_json("stream-a")["games"], json!([]));
    // Streamed like any session: the ticket's launch is Steam's sign-in.
    let lets_in = StreamRequest {
        lets_in: true,
        ..ask("stream-a")
    };
    ticket(&s, &deck, lets_in).unwrap();
    let sent = prepares(&s, 0).remove(0);
    assert_eq!(sent.app.unwrap().title, "Steam sign-in");
    assert!(!sent.lets_in, "nobody watches a sign-in");
    // A device that may not open the sandbox: refused at every step, and
    // nothing more is started.
    devices::set_sandboxes(&s.ctx, deck.id.as_str(), Sandboxes::Only(Vec::new())).unwrap();
    let refused = [
        play::login_request(&s.ctx, &caller, &req).unwrap_err(),
        play::login_gate(&s.ctx, caller.clone(), &req).unwrap_err(),
        play::login_on(&s.ctx, caller.clone(), req, &lines, &s.host).unwrap_err(),
        play::finish_gate(&s.ctx, caller.clone(), &finish("stream-a", None)).unwrap_err(),
        play::finish_login_on(&s.ctx, caller, finish("stream-a", None), &lines, &s.host)
            .unwrap_err(),
    ];
    for e in refused {
        assert_eq!(e.code, Code::Forbidden, "{e}");
    }
    assert_eq!(s.runs.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// Steam sees a custom Proton of the desktop only when it is in its HOME
/// before it starts. A sandbox whose Steam never ran is not started for play,
/// so the first Big Picture with games is the one after the login, when
/// Steam's folder is there and the provisioning runs.
#[test]
fn test_the_first_big_picture_after_a_login_has_the_custom_tools() {
    covers!("R-PRV-06", "F-SES-03", "F-SES-06");
    const TOOL: &str = "GE-Proton9-20";
    const TOOLS: &str = ".local/share/Steam/compatibilitytools.d";
    let s = bare(28400);
    s.config("steam = true", "");
    proven(&s);
    let tool = s.ctx.paths.home.clone().unwrap().join(TOOLS).join(TOOL);
    put(tool.join("proton"), b"");
    let link = s.home("stream-a").join(TOOLS).join(TOOL);
    // The link as each `podman run` found it.
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (at, found) = (link.clone(), seen.clone());
    s.runs_with(move |_| found.lock().unwrap().push(fs::read_link(&at).ok()));

    let play = |s: &Scene| {
        lifecycle::start_on(
            &s.ctx,
            Caller::Local,
            &req("stream-a"),
            &Lines::default(),
            &s.host,
        )
    };
    let e = play(&s).unwrap_err();
    assert_eq!(codes(&e), [Code::NotSetUp, Code::NoLogin]);
    assert!(!s.home("stream-a").exists(), "nothing is made for it");

    log_in(&s, login_req("stream-a"));
    // Steam set itself up and has an account.
    s.w.sandbox("stream-a").logged_in("player_one");
    finish_on(&s, finish("stream-a", None)).unwrap();
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Play);
    let tool = fs::canonicalize(&tool).unwrap();
    assert_eq!(*seen.lock().unwrap(), [None, Some(tool)]);
}

#[test]
fn test_finish_login_stops_only_the_checked_login_session() {
    covers!("T-SES-07", "F-SES-03");
    let s = steam_scene(16600, "", true);
    // No login session runs.
    let e = play::finish_gate(&s.ctx, Caller::Local, &finish("stream-a", None)).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
    let e = finish_on(&s, finish("stream-a", None)).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");

    let login = log_in(&s, login_req("stream-a"));
    // Another start than the login's: nothing stopped.
    let other = finish("stream-a", Some(login.since + 1));
    let e = play::finish_gate(&s.ctx, Caller::Local, &other).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
    let e = finish_on(&s, other).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Login);
    assert_eq!(s.streamer_requests(0), ["hello"]);

    // The checked login: stopped, the regular session in its place.
    let checked = finish("stream-a", Some(login.since));
    play::finish_gate(&s.ctx, Caller::Local, &checked).unwrap();
    let started = finish_on(&s, checked).unwrap();
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "stop"]);
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.kind, Kind::Play);
    assert_eq!(record.surface, Surface::Bigpicture);
    assert_eq!(record.started, started.since);
    assert_eq!(s.streamer_requests(1), ["hello"]);

    // A play session is no login, whatever its start: untouched.
    let e = finish_on(&s, finish("stream-a", Some(started.since))).unwrap_err();
    assert_eq!(e.code, Code::NotRunning, "{e}");
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Play);
    assert_eq!(s.streamer_requests(1), ["hello"]);
}

#[test]
fn test_finish_login_keeps_the_resolution_of_an_ask_sandbox() {
    covers!("F-SES-03");
    let s = steam_scene(17200, "resolution = \"ask\"\nsurface = \"podstage\"", true);
    // A login of a sandbox that asks needs its resolution, as a start does.
    let mut req = login_req("stream-a");
    let e = play::login_gate(&s.ctx, Caller::Local, &req).unwrap_err();
    assert_eq!(codes(&e), [Code::ResolutionNeeded], "{e}");
    req.resolution = Some("1280x800@60".to_owned());
    let login = log_in(&s, req);
    assert_eq!(s.record("stream-a").unwrap().resolution, "1280x800@60");
    // The finish asks for none: the login's carries over.
    let checked = finish("stream-a", Some(login.since));
    play::finish_gate(&s.ctx, Caller::Local, &checked).unwrap();
    finish_on(&s, checked).unwrap();
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.kind, Kind::Play);
    assert_eq!(record.resolution, "1280x800@60");
    assert_eq!(record.surface, Surface::Bigpicture);
    // The sandbox keeps its "ask" and its own surface.
    let cfg = config::load(&s.ctx).unwrap();
    assert_eq!(cfg.sandboxes[0].resolution, "ask");
    assert_eq!(cfg.sandboxes[0].surface, Surface::Podstage);
}

#[test]
fn test_finish_login_waits_for_the_steam_login() {
    covers!("F-SES-03");
    let s = steam_scene(17800, "", false);
    let login = log_in(&s, login_req("stream-a"));
    let checked = finish("stream-a", Some(login.since));
    // Nobody signed in yet: blocked, the login session runs on.
    let e = play::finish_gate(&s.ctx, Caller::Local, &checked).unwrap_err();
    assert!(codes(&e).contains(&Code::NoLogin), "{e}");
    let e = finish_on(&s, checked).unwrap_err();
    assert!(codes(&e).contains(&Code::NoLogin), "{e}");
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Login);
    assert_eq!(s.streamer_requests(0), ["hello"]);
}

/// The check under the session lock, not only the one before it: a state
/// that names another start or no login keeps its session.
/// The Moonlight device of `cert`, paired by `by`.
fn paired_by(s: &Scene, by: &devices::Device, cert: &str) -> devices::Device {
    let all = || Ok(Sandboxes::All);
    devices::add_moonlight_if(&s.ctx, "moonlight", cert, Some(&by.id), all, |_| Ok(())).unwrap()
}

/// The `podman stop` calls so far.
fn stops(s: &Scene) -> usize {
    let calls = s.podman_calls();
    calls
        .iter()
        .filter(|c| c.first().is_some_and(|w| w == "stop"))
        .count()
}

#[test]
fn test_stop_login_stops_only_a_login_of_that_start() {
    covers!("T-SES-07");
    let s = steam_scene(18400, "", true);
    let a = sid("stream-a");
    let login = log_in(&s, login_req("stream-a"));
    assert_eq!(
        lifecycle::stop_login(&s.ctx, &a, login.since + 1).unwrap(),
        None
    );
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Login);
    assert_eq!(
        (s.streamer_requests(0), stops(&s)),
        (vec!["hello".to_owned()], 0)
    );
    let stopped = lifecycle::stop_login(&s.ctx, &a, login.since).unwrap();
    assert_eq!(stopped.map(|r| r.kind), Some(Kind::Login));
    assert!(s.record("stream-a").is_none());
    assert_eq!(stops(&s), 1);
    // A play session of the very same start is no login.
    let started = s.start("stream-a").unwrap();
    assert_eq!(
        lifecycle::stop_login(&s.ctx, &a, started.since).unwrap(),
        None
    );
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Play);
    assert_eq!(s.streamer_requests(1), ["hello"]);
    assert_eq!(stops(&s), 1);
}

/// A device's sign-in stops on its own once its stream ended, as a
/// device's launch does; a local one is the surface's.
#[test]
fn test_a_device_login_has_the_device_as_origin() {
    covers!("F-SES-02");
    let s = steam_scene(19000, "", true);
    let local = log_in(&s, login_req("stream-a"));
    assert_eq!(s.record("stream-a").unwrap().origin, Origin::Surface);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(local.since)).unwrap());
    let deck = signed_in(&s, "steamdeck");
    let caller = Caller::Device(deck.id.clone());
    let req = login_req("stream-a");
    play::login_on(&s.ctx, caller, req, &Lines::default(), &s.host).unwrap();
    let record = s.record("stream-a").unwrap();
    assert_eq!((record.kind, record.origin), (Kind::Login, Origin::Device));
}

/// `stream.json` of stream-a at `phase` since `since` (scene seconds),
/// held by the Moonlight device of certificate A.
fn stream_at(s: &Scene, phase: StreamPhase, since: u64) {
    let state = StreamState {
        state: phase.into(),
        device: Some(SHA_A.to_owned()),
        app_id: None,
        since,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    let path = s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json");
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
}

fn now(s: &Scene) -> u64 {
    let at = s.ctx.clock.now().duration_since(std::time::UNIX_EPOCH);
    at.unwrap().as_secs()
}

/// A device's sign-in outlives its stream: the client finishes it after
/// the stream ended, so neither a clean end nor Moonlight's Quit stops it;
/// 600 s without a stream, counted from the stream's end, do.
#[test]
fn test_a_device_login_waits_for_its_finish_after_the_stream() {
    covers!("F-SES-02", "F-HST-27");
    let s = steam_scene(26600, "", true);
    let device = deck(&s);
    let caller = Caller::Device(device.id.clone());
    let none = |_: &podstage_proto::Sid| false;
    let lines = Lines::default();
    let login = play::login_on(
        &s.ctx,
        caller.clone(),
        login_req("stream-a"),
        &lines,
        &s.host,
    );
    let login = login.unwrap();
    let mut watch = IdleWatch::default();
    stream_at(&s, StreamPhase::Streaming, now(&s));
    assert!(watch.look(&s.ctx, &none).is_empty());
    stream_at(&s, StreamPhase::Idle, now(&s));
    for _ in 0..3 {
        assert!(watch.look(&s.ctx, &none).is_empty(), "a clean end");
    }
    stream_at(&s, StreamPhase::Streaming, now(&s));
    let quit = HeadCancel {
        id: 3,
        device: SHA_A.to_owned(),
    };
    play::device_cancel(&s.ctx, &quit).unwrap();
    let cancels = s.streamers.lock().unwrap()[0].cancels();
    assert_eq!(cancels, [Some(SHA_A.to_owned())], "the stream ends");
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Login);
    stream_at(&s, StreamPhase::Idle, now(&s));
    s.w.advance(Duration::from_secs(UNUSED_S - 1));
    assert!(watch.look(&s.ctx, &none).is_empty());
    let done = finish("stream-a", Some(login.since));
    let started = play::finish_login_on(&s.ctx, caller.clone(), done, &lines, &s.host).unwrap();
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Play);

    // Nobody finishes: 600 s after the stream's end it stops.
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    play::login_on(&s.ctx, caller, login_req("stream-a"), &lines, &s.host).unwrap();
    let started = s.record("stream-a").unwrap().started;
    stream_at(&s, StreamPhase::Streaming, now(&s));
    assert!(watch.look(&s.ctx, &none).is_empty());
    stream_at(&s, StreamPhase::Idle, now(&s));
    s.w.advance(Duration::from_secs(UNUSED_S - 1));
    assert!(watch.look(&s.ctx, &none).is_empty());
    s.w.advance(Duration::from_secs(1));
    let due = watch.look(&s.ctx, &none);
    let unused = Due {
        sid: sid("stream-a"),
        started,
        why: Why::Unused,
    };
    assert_eq!(due, [unused]);
    idle::act(&s.ctx, &due[0]).unwrap();
    assert!(s.record("stream-a").is_none());
}

/// `stream.json` of stream-a at `phase`, held by `holder` (a device id or
/// a certificate hash, as the streamer writes it).
fn held_by(s: &Scene, phase: StreamPhase, holder: &str) {
    let state = StreamState {
        state: phase.into(),
        device: Some(holder.to_owned()),
        app_id: None,
        since: now(s),
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    let path = s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json");
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
}

/// A finish never cuts the login stream another device holds (in
/// grace any device may resume one); the caller's own hold, by its id or
/// by a Moonlight certificate it paired, and the host's owner pass.
/// The client cannot tell its own hold: the host names a second
/// `steamdeck` as `steamdeck 2`.
#[test]
fn test_finish_login_refuses_while_another_device_holds_the_stream() {
    covers!("F-SES-03", "F-TKT-06");
    let s = steam_scene(27200, "", true);
    let deck = signed_in(&s, "steamdeck");
    let tablet = signed_in(&s, "tablet");
    let caller = Caller::Device(deck.id.clone());
    let lines = Lines::default();
    let login = play::login_on(
        &s.ctx,
        caller.clone(),
        login_req("stream-a"),
        &lines,
        &s.host,
    );
    let login = login.unwrap();
    let done = finish("stream-a", Some(login.since));
    for phase in [
        StreamPhase::Starting,
        StreamPhase::Streaming,
        StreamPhase::Grace,
    ] {
        held_by(&s, phase, tablet.id.as_str());
        let gate = play::finish_gate(&s.ctx, caller.clone(), &done).unwrap_err();
        let job = play::finish_login_on(&s.ctx, caller.clone(), done.clone(), &lines, &s.host);
        for e in [gate, job.unwrap_err()] {
            assert_eq!(e.code, Code::Busy, "{phase:?}: {e}");
            assert_eq!(e.extra["in_use_by"], "tablet", "{phase:?}");
        }
        assert_eq!(s.record("stream-a").unwrap().kind, Kind::Login, "{phase:?}");
    }
    // Moonlight devices by their certificates: one the host's
    // owner paired and one the tablet paired are others'; one the register
    // does not know has no name.
    let owners = devices::add_moonlight(&s.ctx, "steamdeck", CERT_A).unwrap();
    let tablets = paired_by(&s, &tablet, CERT_B);
    let unknown = "ab".repeat(32);
    let holders = [
        (SHA_A, owners.name.as_str()),
        (SHA_B, tablets.name.as_str()),
        (unknown.as_str(), ""),
    ];
    for (holder, name) in holders {
        held_by(&s, StreamPhase::Grace, holder);
        let e = play::finish_gate(&s.ctx, caller.clone(), &done).unwrap_err();
        assert_eq!(
            (e.code, e.extra["in_use_by"].as_str()),
            (Code::Busy, Some(name))
        );
    }
    assert_eq!(stops(&s), 0, "nothing stopped");
    // The host's owner passes the gate.
    held_by(&s, StreamPhase::Streaming, tablet.id.as_str());
    play::finish_gate(&s.ctx, Caller::Local, &done).unwrap();
    // An idle stream holds nothing.
    held_by(&s, StreamPhase::Idle, tablet.id.as_str());
    play::finish_gate(&s.ctx, caller.clone(), &done).unwrap();
    // The caller's own Moonlight, the certificate it paired, passes.
    devices::revoke(&s.ctx, &owners.id).unwrap();
    paired_by(&s, &deck, CERT_A);
    held_by(&s, StreamPhase::Streaming, SHA_A);
    play::finish_gate(&s.ctx, caller.clone(), &done).unwrap();
    // The caller's own grace after its disconnect: it finishes.
    held_by(&s, StreamPhase::Grace, deck.id.as_str());
    play::finish_login_on(&s.ctx, caller, done, &lines, &s.host).unwrap();
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Play);
    assert_eq!(stops(&s), 1);
}

#[test]
fn test_login_and_start_of_a_sandbox_without_a_home_make_it_private() {
    covers!("F-SES-02", "F-SES-01");
    use std::os::unix::fs::{PermissionsExt, symlink};
    // stream-a and stream-b never ran: their HOMEs do not exist.
    let s = bare(16900);
    s.config("steam = true", "steam = false");
    proven(&s);
    s.runs();
    let (home_a, home_b) = (s.home("stream-a"), s.home("stream-b"));
    assert!(!home_a.exists() && !home_b.exists());
    let mode = |home: &std::path::Path| {
        let meta = fs::symlink_metadata(home).unwrap();
        assert!(meta.is_dir(), "{}", home.display());
        meta.permissions().mode() & 0o777
    };
    // The streamed login makes the HOME, mode 0700, and stages into it.
    let started = log_in(&s, login_req("stream-a"));
    assert_eq!(mode(&home_a), 0o700);
    assert!(home_a.join(".local/share/podstage/bin/podstage").is_file());
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    // So does a play start (stream-b runs no Steam).
    let start = || {
        lifecycle::start_on(
            &s.ctx,
            Caller::Local,
            &req("stream-b"),
            &Lines::default(),
            &s.host,
        )
    };
    let started = start().unwrap();
    assert_eq!(mode(&home_b), 0o700);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-b"), Some(started.since)).unwrap());
    // A HOME already there is not touched, its mode included.
    fs::set_permissions(&home_b, fs::Permissions::from_mode(0o750)).unwrap();
    let started = start().unwrap();
    assert_eq!(mode(&home_b), 0o750);
    assert!(lifecycle::stop(&s.ctx, &sid("stream-b"), Some(started.since)).unwrap());
    // A link in the HOME's place is never followed: its target is not
    // made, the start fails.
    fs::remove_dir_all(&home_b).unwrap();
    let elsewhere = s.root().join("elsewhere/home");
    symlink(&elsewhere, &home_b).unwrap();
    assert!(start().is_err());
    assert!(!elsewhere.exists());
    assert!(
        fs::symlink_metadata(&home_b)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn test_a_start_makes_the_default_root_but_no_missing_folder_of_an_adopted_home() {
    covers!("F-SES-02", "F-SES-01");
    // stream-a lies in the default sandbox root, which is not there yet;
    // stream-b is adopted on a disk that is not mounted: its folder is
    // missing.
    let s = bare(17800);
    let disk = s.root().join("disk");
    let adopted = disk.join("stream-b");
    let b = format!("steam = false\nhome = {:?}", adopted.to_str().unwrap());
    s.config("steam = false", &b);
    proven(&s);
    s.runs();
    let root = s.ctx.paths.default_sandbox_root();
    assert!(!root.exists());
    let start = |name: &str| {
        lifecycle::start_on(
            &s.ctx,
            Caller::Local,
            &req(name),
            &Lines::default(),
            &s.host,
        )
    };
    let started = start("stream-a").unwrap();
    assert!(s.home("stream-a").is_dir());
    assert!(lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap());
    // Refused naming the HOME, nothing made: a HOME made below the mount
    // point would run a logged-out Steam without its saves.
    let e = start("stream-b").unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.detail.contains(adopted.to_str().unwrap()), "{e}");
    assert!(e.extra["fields"]["sandbox[1].home"].is_string(), "{e:?}");
    assert!(!disk.exists());
    // Once the folder is there, the start makes the HOME in it.
    fs::create_dir(&disk).unwrap();
    let started = start("stream-b").unwrap();
    assert!(adopted.is_dir());
    assert!(lifecycle::stop(&s.ctx, &sid("stream-b"), Some(started.since)).unwrap());
}
