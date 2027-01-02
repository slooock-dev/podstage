//! What a device that only plays reads (`ops::play::reader`): its own
//! sandboxes and nothing that names another one, another device or a path
//! of the host, in the state, a refusal and a job.

use podstage_core::auth::rights::Access;
use podstage_core::ops::play::reader;
use podstage_core::session::Kind;
use podstage_core::session::state::{self, Record};
use podstage_proto::api::{BLOCKERS, Job, JobKind, JobState, Progress, StartAnswer, StartRequest};
use podstage_proto::codes::ErrorExtra;
use podstage_proto::{ApiError, Blocker, Code, Sid};

use podstage_testkit::session_scene::{container_id, record};

use super::*;

/// Both sandboxes run, stream-b holds a game stream-a was refused, another
/// device streams stream-b, and an older install's setup was found.
fn busy_host() -> (Scene, lock::Held) {
    let s = with_game("");
    s.running("stream-a", Surface::Podstage, 1);
    s.running("stream-b", Surface::Podstage, 2);
    let runtime = Record {
        kind: Kind::Play,
        ..record(
            s.home("runtime"),
            "owner-runtime",
            STARTED,
            Some(container_id(3)),
        )
    };
    state::save(&s.ctx, &Sid::RUNTIME, &runtime).unwrap();
    s.pod
        .container(&s.ctx.paths.container_name(&Sid::RUNTIME))
        .id(&container_id(3))
        .image(IMAGE)
        .state("running")
        .session(Sid::RUNTIME.as_str())
        .add();
    let held = held(&s, &s.w.paths().locks_dir().join("save-example-game.lock"));
    let notice = json!({"example-game": {"since": NOW - 5, "started": STARTED}});
    put(
        s.home("stream-a")
            .join(".cache/podstage/saves-elsewhere.json"),
        notice.to_string().as_bytes(),
    );
    devices::add_moonlight(&s.ctx, "living-room", CERT).unwrap();
    let (_, _, sha) = devices::moonlight(&s.ctx).unwrap().remove(0);
    let stream = json!({
        "state": "streaming", "device": sha, "app_id": 1, "since": NOW,
        "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc",
    });
    write_share(&s, "stream-b", "stream.json", &stream.to_string());
    (s, held)
}

#[test]
fn test_a_device_of_play_reads_its_own_sandboxes_only() {
    covers!("F-DEV-16", "F-QLT-03");
    let (s, _held) = busy_host();
    let tablet = web_device(&s, "tablet", DeviceRight::Play);
    open_only(&s, &tablet, &["stream-a"]);
    let caller = Caller::Device(tablet.id.clone());

    // The host reads all of it, or the look below would find nothing.
    let host = state(&s);
    let text = serde_json::to_string(&host).unwrap();
    for name in ["stream-b", "living-room", "_runtime"] {
        assert!(text.contains(name), "{name}: {text}");
    }
    let read = state_of(&s, caller.clone());
    let text = serde_json::to_string(&read).unwrap();
    for name in ["stream-b", "living-room", "_runtime"] {
        assert!(!text.contains(name), "{name}: {text}");
    }
    assert_eq!(read.right, DeviceRight::Play);
    assert_eq!(read.sandboxes.len(), 1);
    assert!(read.sandboxes[0].allowed);
    let a = entry(&read, "stream-a");
    assert_eq!(a.saves_elsewhere.len(), 1, "the notice stays, unnamed");

    // With every sandbox: the runtime session is still none of its own.
    let all = web_device(&s, "phone", DeviceRight::Play);
    let read = state_of(&s, Caller::Device(all.id.clone()));
    assert_eq!((read.sandboxes.len(), read.sessions.len()), (2, 2));
    // Lowered, a device reads the same as one that never managed; a
    // revoked one reads nothing.
    let deck = web_device(&s, "deck", DeviceRight::Manage);
    let me = Caller::Device(deck.id.clone());
    assert_eq!(state_of(&s, me.clone()).sessions.len(), 3);
    devices::set_right(&s.ctx, "deck", DeviceRight::Play).unwrap();
    assert_eq!(state_of(&s, me).sessions.len(), 2);
    devices::revoke(&s.ctx, &tablet.id).unwrap();
    let read = state_of(&s, caller);
    assert!(read.sandboxes.is_empty() && read.sessions.is_empty());
    assert_eq!(read.right, DeviceRight::Play);
}

#[test]
fn test_a_stream_of_its_sandbox_names_the_device() {
    covers!("F-DEV-16", "F-QLT-03");
    let (s, _held) = busy_host();
    let tablet = web_device(&s, "tablet", DeviceRight::Play);
    let stream = json!({
        "state": "streaming", "device": tablet.id, "app_id": 1, "since": NOW,
        "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc",
    });
    write_share(&s, "stream-a", "stream.json", &stream.to_string());
    let read = state_of(&s, Caller::Device(tablet.id.clone()));
    let seen = entry(&read, "stream-a").stream.clone().unwrap();
    assert_eq!(seen.device.as_deref(), Some("tablet"));
    // A second device on the same sandbox reads who streams it, a device
    // without it nothing.
    let second = web_device(&s, "phone", DeviceRight::Play);
    open_only(&s, &second, &["stream-a"]);
    let read = state_of(&s, Caller::Device(second.id.clone()));
    let seen = entry(&read, "stream-a").stream.clone().unwrap();
    assert_eq!(seen.device.as_deref(), Some("tablet"));
    open_only(&s, &second, &["stream-b"]);
    let read = state_of(&s, Caller::Device(second.id.clone()));
    let text = serde_json::to_string(&read).unwrap();
    assert!(!text.contains("tablet"), "{text}");
}

fn of_stream_a() -> Access {
    Access {
        right: DeviceRight::Play,
        sandboxes: Sandboxes::Only(vec![sid("stream-a")]),
        name: Some("tablet".to_owned()),
    }
}

fn cut(code: Code, detail: &str, extra: ErrorExtra) -> ApiError {
    let mut e = ApiError {
        code,
        detail: detail.into(),
        blockers: None,
        extra,
    };
    reader::refusal(&mut e, &of_stream_a());
    e
}

#[test]
fn test_a_refusal_names_nothing_of_the_host() {
    covers!("F-DEV-16");
    let none = ErrorExtra::default;
    let secret = "/srv/homes/stream-b of living-room";
    for code in Code::ALL.iter().copied() {
        // These judge the request itself and are written that way.
        if matches!(
            code,
            Code::BadRequest
                | Code::Declined
                | Code::DesktopSteamCloseFailed
                | Code::ManageOnly
                | Code::NoPreview
                | Code::NotFound
                | Code::NotRunning
                | Code::PortBusy
                | Code::SandboxSteamCloseFailed
                | Code::Unanswered
                | Code::Unauthorized
        ) {
            continue;
        }
        let e = cut(code, secret, none());
        assert!(!e.detail.contains("stream-b"), "{code:?}: {}", e.detail);
        assert!(!e.detail.is_empty(), "{code:?}");
    }
    let named = ErrorExtra {
        in_use_by: Some("living-room".into()),
        ..none()
    };
    let e = cut(Code::Busy, "stream-a is in use by living-room", named);
    assert_eq!(e.extra.in_use_by.as_deref(), Some("living-room"));
    assert!(!e.detail.contains("living-room"));
    let named = ErrorExtra {
        container: Some("podstage-stream-b".into()),
        path: Some("/srv/x".into()),
        sandboxes: Some(vec![sid("stream-a"), sid("stream-b")]),
        ..none()
    };
    let e = cut(Code::SandboxSteamOpen, secret, named);
    assert_eq!(e.extra.sandboxes, Some(vec![sid("stream-a")]));
    assert_eq!((e.extra.container, e.extra.path), (None, None));
    // A field of the request reads as it was judged.
    let field = ErrorExtra {
        fields: Some([("resolution".to_owned(), "no size".to_owned())].into()),
        ..none()
    };
    assert_eq!(cut(Code::Invalid, "no size", field).detail, "no size");
}

/// An `invalid` of the host's own setup has fields as one of the request
/// has: a HOME on a disk that is not mounted names its folder in both.
#[test]
fn test_an_invalid_of_the_setup_names_no_path() {
    covers!("F-DEV-16");
    let s = scene();
    let root = s.w.root().to_str().unwrap().to_owned();
    let home = s.w.root().join("disk/stream-a");
    let keys = ["sandbox[0].home".to_owned()];
    let e = podstage_core::sandbox::make_home(&s.w.paths(), &home, &keys).unwrap_err();
    let mut e = ApiError::from(e);
    assert!(
        e.detail.contains(&root) && e.extra.fields.is_some(),
        "{e:?}"
    );
    let mut job = failed_job(e.clone());
    reader::refusal(&mut e, &of_stream_a());
    reader::job(&mut job, &of_stream_a());
    for text in [
        serde_json::to_string(&e).unwrap(),
        serde_json::to_string(&job).unwrap(),
    ] {
        assert!(!text.contains(&root), "{text}");
        assert!(!text.contains("sandbox[0]"), "{text}");
    }
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(e.detail, reader::SEE_HOST);
    // One key of the setup beside one of the request, and none at all: cut
    // as well.
    for keys in [&["resolution", "sandbox[0].home"][..], &[]] {
        let fields = keys.iter().map(|key| ((*key).to_owned(), root.clone()));
        let extra = ErrorExtra {
            fields: Some(fields.collect()),
            ..ErrorExtra::default()
        };
        let e = cut(Code::Invalid, &root, extra);
        assert_eq!(
            (e.detail.as_str(), e.extra.fields),
            (reader::SEE_HOST, None)
        );
    }
}

/// A start of stream-a that failed with `e`.
fn failed_job(e: ApiError) -> Job {
    Job {
        id: "a-1".into(),
        lane: "session:stream-a".into(),
        kind: JobKind::PlayStart,
        sandbox: Some(sid("stream-a")),
        state: if e.code == Code::Blocked {
            JobState::Blocked
        } else {
            JobState::Failed
        },
        progress: Some(Progress {
            text: "/srv/homes/stream-b".into(),
            index: None,
            total: None,
            fraction: None,
        }),
        log: vec!["/srv/homes/stream-b".into()],
        result: None,
        blockers: e.blockers.unwrap_or_default(),
        error: Some(e.detail),
        code: Some(e.code),
        extra: e.extra,
        started: NOW,
        finished: Some(NOW),
    }
}

/// The question about the desktop Steam as a gate raises it.
fn steam_question(code: Code) -> Blocker {
    let (_, answers) = BLOCKERS.iter().find(|(c, _)| *c == code).unwrap();
    Blocker {
        code,
        detail: "taken over from /srv/homes/stream-b".into(),
        answers: answers.to_vec(),
        choices: None,
    }
}

#[test]
fn test_a_job_tells_its_outcome_and_no_log() {
    covers!("F-DEV-16");
    let mut e = ApiError::new(Code::Blocked, "blocked by /srv/homes/stream-b");
    e.blockers = Some(vec![steam_question(Code::DesktopSteam)]);
    let mut job = failed_job(e);
    reader::job(&mut job, &of_stream_a());
    let text = serde_json::to_string(&job).unwrap();
    assert!(!text.contains("stream-b"), "{text}");
    assert_eq!(job.code, Some(Code::Blocked));
    assert_eq!(job.blockers[0].answers, []);
}

/// The desktop's Steam is the host's to close: the question comes without
/// that answer and says who gives it.
#[test]
fn test_a_device_of_play_is_not_asked_to_close_the_steam_of_the_desktop() {
    covers!("F-DEV-16", "F-SES-08");
    let mut found = [
        steam_question(Code::DesktopSteam),
        steam_question(Code::DesktopSteamAccount),
        steam_question(Code::HostLock),
    ];
    reader::blockers(&mut found);
    let [steam, account, lock] = found;
    assert_eq!(steam.answers, []);
    assert_eq!(account.answers, [StartAnswer::LeaveOutTakenOver]);
    assert_eq!(lock.answers, [StartAnswer::Force]);
    for blocker in [steam, account] {
        assert!(blocker.detail.contains("at the PC"), "{}", blocker.detail);
    }
}

/// Closing the desktop's Steam, once or as the setting of the host:
/// refused with a start, a check and a sign-in, before a gate is judged.
#[test]
fn test_a_device_of_play_closes_no_steam_of_the_desktop() {
    covers!("F-DEV-16", "F-SES-08");
    let s = scene();
    let tablet = web_device(&s, "tablet", DeviceRight::Play);
    for (once, always) in [(true, false), (false, true)] {
        closes_none(&s, &tablet, once, always);
    }
    // The runtime session is no sandbox to play in.
    let stop = podstage_proto::api::StopRequest {
        sandbox: Sid::RUNTIME,
        since: None,
    };
    let e = play::stop(&s.ctx, Caller::Device(tablet.id), stop).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
}

fn closes_none(s: &Scene, tablet: &devices::Device, once: bool, always: bool) {
    let me = || Caller::Device(tablet.id.clone());
    let req = StartRequest {
        sandbox: sid("stream-a"),
        resolution: None,
        surface: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: once,
        always_close_desktop_steam: always,
        leave_out_taken_over: false,
        game: None,
    };
    let login = podstage_proto::api::LoginRequest {
        sandbox: sid("stream-a"),
        resolution: None,
        close_sandbox_steam: false,
        confirm_desktop_steam: once,
        always_close_desktop_steam: always,
    };
    let finish = podstage_proto::api::FinishLogin {
        sandbox: sid("stream-a"),
        since: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: once,
        always_close_desktop_steam: always,
        leave_out_taken_over: false,
    };
    let steps = podstage_testkit::Lines::default();
    let before = fs::read_to_string(s.w.paths().config_file()).unwrap();
    for e in [
        play::start_check(&s.ctx, me(), req.clone()).unwrap_err(),
        play::start_request(&s.ctx, &me(), &req).unwrap_err(),
        play::start(&s.ctx, me(), req.clone(), &steps).unwrap_err(),
        play::login_request(&s.ctx, &me(), &login).unwrap_err(),
        play::login(&s.ctx, me(), login.clone(), &steps).unwrap_err(),
        play::finish_gate(&s.ctx, me(), &finish).unwrap_err(),
        play::finish_login(&s.ctx, me(), finish.clone(), &steps).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::ManageOnly, "{e}");
    }
    assert_eq!(
        fs::read_to_string(s.w.paths().config_file()).unwrap(),
        before
    );
}
