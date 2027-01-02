//! A device's launch, resume and quit: the rights before anything, a
//! start with the device as origin through the ordinary gates, `prepare`
//! on a proven streamer, the rights again before the port goes out, and
//! the sentence the head answers for each refusal.

use std::fs;
use std::sync::atomic::Ordering;

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::error::Error;
use podstage_core::ops::play;
use podstage_core::session::apps;
use podstage_proto::Code;
use podstage_proto::api::Origin;
use podstage_proto::host::{
    CONTRACT, HeadCancel, HeadResume, HostCode, Mode, ProbeCause, StreamPhase, StreamState,
};
use podstage_proto::session_files::SessionFile;
use podstage_testkit::covers;

use super::scene::*;
use super::support::*;

fn session_file(s: &Scene, name: &str) -> SessionFile {
    let path = s.ctx.paths.share_dir(&sid(name)).join("session.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Writes `stream.json` of `name` as its streamer would.
fn stream(s: &Scene, name: &str, phase: StreamPhase, device: Option<&str>) {
    let state = StreamState {
        state: phase.into(),
        device: device.map(str::to_owned),
        app_id: None,
        since: 1,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    let path = s.ctx.paths.share_dir(&sid(name)).join("stream.json");
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
}

fn launch(s: &Scene, name: &str) -> Result<podstage_proto::host::PrepareAnswer, Error> {
    let device = devices::find(&s.ctx, &deck_id(s)).unwrap().unwrap();
    play::device_launch_on(&s.ctx, &device, launch_of(name), &s.host)
}

fn deck_id(s: &Scene) -> podstage_proto::DeviceId {
    devices::by_cert(&s.ctx, SHA_A).unwrap().unwrap().id
}

#[test]
fn test_launch_starts_a_stopped_sandbox_then_prepares() {
    covers!("F-HST-13", "F-HST-14");
    let s = scene(30000);
    proven(&s);
    s.runs();
    deck(&s);
    let answer = launch(&s, "stream-a").unwrap();
    assert_eq!(answer.rtsp_port, session_file(&s, "stream-a").ports.rtsp);
    assert!(!answer.resumed);
    assert_eq!(s.runs.load(Ordering::SeqCst), 1);
    // The start's hello, then the launch's hello and prepare.
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "prepare"]);
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.origin, Origin::Device);
    assert_eq!(record.container.as_deref(), Some(container_id(1).as_str()));
}

#[test]
fn test_launch_of_a_running_sandbox_only_prepares() {
    covers!("F-HST-13", "F-TKT-09");
    let s = scene(30600);
    proven(&s);
    s.runs();
    deck(&s);
    s.start("stream-a").unwrap();
    let answer = launch(&s, "stream-a").unwrap();
    assert_eq!(answer.rtsp_port, session_file(&s, "stream-a").ports.rtsp);
    assert_eq!(s.runs.load(Ordering::SeqCst), 1, "no second start");
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "prepare"]);
    // The handshake is the launching client's alone.
    let prepares = s.streamers.lock().unwrap()[0].prepares();
    assert_eq!(prepares[0].peer, MOONLIGHT);
    // The session stays the surface's.
    assert_eq!(s.record("stream-a").unwrap().origin, Origin::Surface);
}

#[test]
fn test_launch_of_a_forbidden_sandbox_is_refused_without_a_start() {
    covers!("F-HST-15");
    let s = scene(31200);
    proven(&s);
    s.runs();
    let device = deck(&s);
    devices::set_sandboxes(
        &s.ctx,
        device.id.as_str(),
        Sandboxes::Only(vec![sid("stream-b")]),
    )
    .unwrap();
    let e = launch(&s, "stream-a").unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert_eq!(s.runs.load(Ordering::SeqCst), 0);
    assert!(s.record("stream-a").is_none());
    let failure = play::failure(&e, "en");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    assert_eq!(failure.status, 403);
    assert_eq!(failure.text, "This device may not open stream-a.");
    assert_eq!(
        play::failure(&e, "de").text,
        "Dieses Gerät darf stream-a nicht öffnen."
    );
    // Not even a resume reaches the streamer.
    s.start("stream-a").unwrap();
    let resume = HeadResume {
        id: 8,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid("stream-a")),
        keys: launch_of("stream-a").keys,
        audio: launch_of("stream-a").audio,
        hdr: false,
        peer: MOONLIGHT,
    };
    let device = devices::find(&s.ctx, &device.id).unwrap().unwrap();
    let e = play::device_resume(&s.ctx, &device, resume).unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    assert_eq!(s.streamer_requests(0), ["hello"]);
}

#[test]
fn test_blocker_text_becomes_the_launch_error() {
    covers!("F-HST-16");
    let s = scene(31800);
    proven(&s);
    s.runs();
    deck(&s);
    // The image carries no streamer this build can talk to: a blocker.
    s.pod.remove_image(IMAGE);
    s.pod
        .image(IMAGE)
        .name(&s.ctx.paths.session_image())
        .label(podstage_core::session::LAUNCHER_LABEL, "1")
        .add();
    let e = launch(&s, "stream-a").unwrap_err();
    assert_eq!(e.code, Code::Blocked, "{e}");
    let failure = play::failure(&e, "en");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    assert_eq!(failure.status, Code::Blocked.http_status());
    assert_eq!(
        failure.text,
        "The streaming image is missing or outdated. Build it, then start the session again."
    );
    assert_eq!(
        play::failure(&e, "de").text,
        podstage_core::i18n::tr(
            "de",
            "The streaming image is missing or outdated. Build it, then start the session again.",
            &[]
        )
    );
    assert_eq!(s.runs.load(Ordering::SeqCst), 0);
}

#[test]
fn test_failed_device_start_leaves_no_reservation() {
    covers!("F-HST-16");
    let s = scene(32400);
    proven(&s);
    // The streamer speaks another contract: the start stops the container.
    s.plan(Plan::Speaks(CONTRACT + 1));
    s.runs();
    deck(&s);
    let e = launch(&s, "stream-a").unwrap_err();
    assert_eq!(e.code, Code::ImageMissing, "{e}");
    assert!(s.record("stream-a").is_none());
    let failure = play::failure(&e, "en");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    assert_eq!(
        failure.text,
        "The streaming image is missing or outdated. Build it, then start the session again."
    );
}

#[test]
fn test_device_start_without_a_codec_names_the_probe_cause() {
    covers!("F-HST-13", "F-HST-16");
    let s = scene(32500);
    proven(&s);
    // The streamer's probe could not create the GPU device: the start
    // stops the container, the device reads why in its language.
    s.plan(Plan::NoCodec(ProbeCause::GpuDevice));
    s.runs();
    deck(&s);
    let e = launch(&s, "stream-a").unwrap_err();
    assert_eq!(e.code, Code::GpuUnknown, "{e}");
    assert!(s.record("stream-a").is_none());
    let failure = play::failure(&e, "en");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    assert_eq!(
        failure.text,
        "stream-a cannot stream: the GPU device could not be opened, another program may hold its memory."
    );
    assert_eq!(
        play::failure(&e, "de").text,
        "stream-a kann nicht streamen: Das GPU-Gerät ließ sich nicht öffnen, womöglich belegt ein anderes Programm seinen Speicher."
    );
}

#[test]
fn test_device_origin_with_grace_zero_gets_600_s() {
    covers!("F-HST-17");
    let s = scene(33000);
    s.config("disconnect_grace_min = 0", "disconnect_grace_min = 0");
    proven(&s);
    s.runs();
    deck(&s);
    launch(&s, "stream-a").unwrap();
    assert_eq!(session_file(&s, "stream-a").stream_timeout_s, Some(600));
    // A surface's start keeps the sandbox's grace: at least a minute.
    s.start("stream-b").unwrap();
    assert_eq!(session_file(&s, "stream-b").stream_timeout_s, Some(60));
}

#[test]
fn test_revoked_device_during_a_launch_gets_no_port() {
    covers!("F-HST-15");
    let s = scene(33600);
    proven(&s);
    let ctx = s.ctx.clone();
    // The device is revoked while its sandbox starts.
    s.runs_with(move |_| {
        let id = devices::by_cert(&ctx, SHA_A).unwrap().unwrap().id;
        devices::revoke(&ctx, &id).unwrap();
    });
    let device = deck(&s);
    let e = play::device_launch_on(&s.ctx, &device, launch_of("stream-a"), &s.host).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    // Prepared, then cancelled at once: the port never went out.
    assert_eq!(
        s.streamer_requests(0),
        ["hello", "hello", "prepare", "cancel"]
    );
    assert_eq!(play::failure(&e, "en").status, 403);
}

#[test]
fn test_refusals_a_device_can_meet_carry_their_sentence() {
    covers!("F-HST-16");
    let s = scene(34200);
    proven(&s);
    s.runs();
    let device = deck(&s);
    // An app id no sandbox carries.
    let mut call = launch_of("stream-a");
    call.app_id = apps::app_id(&sid("stream-c"));
    let e = play::device_launch_on(&s.ctx, &device, call, &s.host).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert_eq!(
        play::failure(&e, "en").text,
        "This app is no longer on the host."
    );
    // A resume of a sandbox that does not run.
    let resume = HeadResume {
        id: 9,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid("stream-a")),
        keys: launch_of("stream-a").keys,
        audio: launch_of("stream-a").audio,
        hdr: false,
        peer: MOONLIGHT,
    };
    let e = play::device_resume(&s.ctx, &device, resume).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let failure = play::failure(&e, "en");
    assert_eq!(failure.text, "stream-a does not run. Open it again.");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    // Another device holds the sandbox: in_use with its name.
    let held = play::held(&sid("stream-a"), Some("tablet".to_owned()));
    let failure = play::failure(&held, "en");
    assert_eq!(failure.code, HostCode::InUse);
    assert_eq!(failure.status, 409);
    assert_eq!(
        failure.text,
        "stream-a is in use by tablet. Disconnect there first."
    );
    let unknown = play::held(&sid("stream-a"), None);
    assert_eq!(
        play::failure(&unknown, "de").text,
        "stream-a wird gerade von einem anderen Gerät genutzt. Dort zuerst trennen."
    );
    let late = play::still_starting_text("en", "stream-a");
    assert_eq!(
        late,
        "stream-a is still starting. Open it again in a moment."
    );
}

#[test]
fn test_resume_prepares_without_an_app() {
    covers!("F-HST-13");
    let s = scene(34800);
    proven(&s);
    s.runs();
    let device = deck(&s);
    launch(&s, "stream-a").unwrap();
    let resume = HeadResume {
        id: 9,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid("stream-a")),
        keys: launch_of("stream-a").keys,
        audio: launch_of("stream-a").audio,
        hdr: false,
        peer: MOONLIGHT,
    };
    let answer = play::device_resume(&s.ctx, &device, resume).unwrap();
    // The fake answers a prepare on a starting stream as a resume.
    assert!(answer.resumed);
    assert_eq!(
        s.streamer_requests(0),
        ["hello", "hello", "prepare", "hello", "prepare"]
    );
    let prepares = s.streamers.lock().unwrap()[0].prepares();
    assert_eq!(prepares[1].peer, MOONLIGHT);
}

#[test]
fn test_cancel_ends_the_stream_and_stops_a_device_origin_session() {
    covers!("F-HST-18");
    let s = scene(35400);
    proven(&s);
    s.runs();
    deck(&s);
    launch(&s, "stream-a").unwrap();
    s.start("stream-b").unwrap();
    stream(&s, "stream-a", StreamPhase::Streaming, Some(SHA_A));
    stream(&s, "stream-b", StreamPhase::Streaming, Some(SHA_B));
    let call = HeadCancel {
        id: 3,
        device: SHA_A.to_owned(),
    };
    play::device_cancel(&s.ctx, &call).unwrap();
    // stream-a: cancelled, then stopped (the streamer told to stop).
    assert_eq!(
        s.streamer_requests(0),
        [
            "hello", "hello", "prepare", "hello", "cancel", "hello", "stop"
        ]
    );
    assert!(s.record("stream-a").is_none());
    // stream-b is another device's: untouched.
    assert_eq!(s.streamer_requests(1), ["hello"]);
    assert!(s.record("stream-b").is_some());

    // A surface's session the device streams: cancelled, never stopped.
    stream(&s, "stream-b", StreamPhase::Grace, Some(SHA_A));
    play::device_cancel(&s.ctx, &call).unwrap();
    assert_eq!(s.streamer_requests(1), ["hello", "hello", "cancel"]);
    assert!(s.record("stream-b").is_some());
    // None streams: ok, nothing sent.
    stream(&s, "stream-b", StreamPhase::Idle, None);
    play::device_cancel(&s.ctx, &call).unwrap();
    assert_eq!(s.streamer_requests(1), ["hello", "hello", "cancel"]);
}

#[test]
fn test_a_streamer_naming_another_session_gets_no_prepare() {
    covers!("F-HST-15");
    let s = scene(36000);
    proven(&s);
    s.runs();
    deck(&s);
    s.start("stream-a").unwrap();
    // stream-b's share holds stream-a's session file: its streamer's hello
    // names stream-a.
    let a = s.ctx.paths.share_dir(&sid("stream-a")).join("session.json");
    let b_share = s.ctx.paths.share_dir(&sid("stream-b"));
    fs::create_dir_all(&b_share).unwrap();
    fs::copy(&a, b_share.join("session.json")).unwrap();
    let streamer = podstage_testkit::fake_streamer::Streamer::start(
        podstage_testkit::fake_streamer::Options::new(&b_share, CONTRACT),
    );
    s.plant("stream-b", "b-owner", 5, Some(&container_id(1)));
    let e = launch(&s, "stream-b").unwrap_err();
    // A failed start for the device, which holds its rights; the detail
    // for the service log.
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains("names the session stream-a"), "{e}");
    assert_eq!(
        play::failure(&e, "en").text,
        "The start of 'stream-b' failed."
    );
    assert_eq!(streamer.requests(), ["hello"]);
}

#[test]
fn test_a_listener_failing_its_proof_fails_the_start_not_the_rights() {
    covers!("F-HST-15", "F-HST-16");
    // No init pid: podman names no init, so no listener is proven.
    let s = scene(36100);
    s.runs();
    let device = deck(&s);
    s.start("stream-a").unwrap();
    let e = launch(&s, "stream-a").unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains("not proven to be the streamer"), "{e}");
    let failure = play::failure(&e, "en");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    assert_eq!(failure.status, 500);
    assert_eq!(failure.text, "The start of 'stream-a' failed.");
    // A resume the same; nothing but hello reached the listener.
    let resume = HeadResume {
        id: 8,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid("stream-a")),
        keys: launch_of("stream-a").keys,
        audio: launch_of("stream-a").audio,
        hdr: false,
        peer: MOONLIGHT,
    };
    let e = play::device_resume(&s.ctx, &device, resume).unwrap_err();
    assert_eq!(
        play::failure(&e, "en").text,
        "The start of 'stream-a' failed."
    );
    assert!(s.streamer_requests(0).iter().all(|r| r == "hello"));
}

/// stream-a launched for the Moonlight device `tablet` (certificate B):
/// it holds the stream. The scene and the device `steamdeck`.
fn tablet_holds(base: u16) -> (Scene, devices::Device) {
    let s = scene(base);
    proven(&s);
    s.runs();
    let device = deck(&s);
    let tablet = devices::add_moonlight(&s.ctx, "tablet", CERT_B).unwrap();
    let mut call = launch_of("stream-a");
    call.device = SHA_B.to_owned();
    play::device_launch_on(&s.ctx, &tablet, call, &s.host).unwrap();
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "prepare"]);
    (s, device)
}

/// The holder `stream.json` of `name` names, as the streamer wrote it.
fn holder(s: &Scene, name: &str) -> Option<String> {
    let path = s.ctx.paths.share_dir(&sid(name)).join("stream.json");
    let state: StreamState = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(state.state, StreamPhase::Starting);
    state.device
}

/// A crafted zero or out-of-range mode from a device permitted for the
/// sandbox is refused before any prepare: the stream another device holds
/// runs on.
#[test]
fn test_a_zero_or_malformed_mode_is_refused_before_any_prepare() {
    covers!("F-HST-16");
    let (s, device) = tablet_holds(21200);
    for (width, height, fps) in [(0, 0, 0), (1920, 1080, 0), (0, 1080, 60), (9000, 1080, 60)] {
        let mut call = launch_of("stream-a");
        call.mode = Mode {
            width,
            height,
            fps,
            fps_millihz: None,
        };
        let e = play::device_launch_on(&s.ctx, &device, call, &s.host).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
        assert!(e.detail.contains("mode"), "{e}");
    }
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "prepare"]);
    assert_eq!(holder(&s, "stream-a").as_deref(), Some(SHA_B));
}

/// A refusal the streamer gives before its admission (`bad_request`)
/// sends no cancel: the stream another device holds runs on.
#[test]
fn test_a_prepare_refused_before_admission_sends_no_cancel() {
    covers!("F-HST-16");
    let (s, device) = tablet_holds(21800);
    let mut call = launch_of("stream-a");
    call.audio.channels = 4;
    let e = play::device_launch_on(&s.ctx, &device, call, &s.host).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert_eq!(
        s.streamer_requests(0),
        ["hello", "hello", "prepare", "hello", "prepare"]
    );
    assert_eq!(holder(&s, "stream-a").as_deref(), Some(SHA_B));
}

#[test]
fn test_another_session_is_the_sentence_among_several_blockers() {
    covers!("F-HST-16");
    use podstage_proto::Blocker;
    let blocked = |codes: &[Code]| {
        let blockers = codes
            .iter()
            .map(|&code| Blocker::new(code, code.as_str(), Vec::new()))
            .collect();
        Error::new(Code::Blocked, "the start of stream-a is blocked")
            .blockers(blockers)
            .with("sandbox", "stream-a")
    };
    // In contract order other_session comes last; the device is told the
    // one thing to do first: stop the other session.
    let e = blocked(&[Code::NotSetUp, Code::NoLogin, Code::OtherSession]);
    let failure = play::failure(&e, "en");
    assert_eq!(failure.text, "A session is already running. Stop it first.");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    // Without it: the first blocker's sentence.
    let e = blocked(&[Code::NotSetUp, Code::NoLogin]);
    assert_eq!(
        play::failure(&e, "en").text,
        "Not set up: needs a Steam login."
    );
}

#[test]
fn test_a_home_whose_folder_is_missing_is_named_to_the_device() {
    covers!("F-HST-16", "F-SES-02");
    // stream-a's HOME is adopted on a drive that is not connected: the
    // launch names the sandbox and the missing folder's name, not a
    // stopped session. No path: the sentence goes to the device and could
    // name the host account; the path stays in the log.
    let s = scene(18400);
    let disk = s.root().join("disk");
    let home = disk.join("stream-a");
    let home_text = home.to_str().unwrap();
    s.config(&format!("home = {home_text:?}"), "");
    proven(&s);
    s.runs();
    deck(&s);
    let e = launch(&s, "stream-a").unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert_eq!(
        e.extra["fields"]["sandbox[0].home"]
            .as_str()
            .map(|m| m.contains("missing")),
        Some(true),
        "{e:?}"
    );
    let source = "The HOME of {sandbox} cannot be reached: the folder {folder} is missing. Connect its drive or change the HOME on the host.";
    let args = [("sandbox", "stream-a"), ("folder", "disk")];
    let failure = play::failure(&e, "en");
    assert_eq!(failure.code, HostCode::LaunchFailed);
    assert_eq!(failure.text, podstage_core::i18n::tr("en", source, &args));
    let root = s.root().to_str().unwrap().to_owned();
    assert!(!failure.text.contains(&root), "{}", failure.text);
    let german = play::failure(&e, "de").text;
    assert_eq!(german, podstage_core::i18n::tr("de", source, &args));
    assert_ne!(german, failure.text, "no German entry");
    assert!(!disk.exists());
    assert_eq!(s.runs.load(Ordering::SeqCst), 0);
}

/// Moonlight's fractional rate goes on to the prepare; one that is no form
/// of `fps` is refused before it.
#[test]
fn test_a_launch_carries_its_exact_rate_to_the_prepare() {
    covers!("F-HST-05");
    let s = scene(24000);
    proven(&s);
    s.runs();
    let device = deck(&s);
    let mut call = launch_of("stream-a");
    call.mode.fps_millihz = Some(59_000);
    let e = play::device_launch_on(&s.ctx, &device, call.clone(), &s.host).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    call.mode.fps_millihz = Some(59_940);
    play::device_launch_on(&s.ctx, &device, call, &s.host).unwrap();
    let prepare = s.streamers.lock().unwrap()[0].prepares().pop().unwrap();
    assert_eq!(prepare.mode.fps_millihz, Some(59_940));
}
