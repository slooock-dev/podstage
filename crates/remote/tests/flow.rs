//! The connect flow against a fake host and a stand-in `podstage-play`.

mod support;
// The login session: its finish and the continue into the library.
#[path = "flow/login.rs"]
mod login;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use podstage_proto::api::StreamMode;
use podstage_proto::{Code, Sid};
use podstage_remote::flow::{self, Outcome, Question, Reply, Request, Status};
use podstage_remote::play::{End, Event};
use podstage_remote::screens::status_text;
use podstage_remote::state::Pointer;
use podstage_remote::stream::{Codec, StreamSettings};
use podstage_testkit::covers;
use serde_json::json;
use support::*;

#[derive(Default)]
struct Script {
    seen: Vec<Status>,
    asked: Vec<Question>,
    reply: Option<Reply>,
}

impl flow::Ui for Script {
    fn status(&mut self, status: Status) {
        self.seen.push(status);
    }
    fn ask(&mut self, question: Question) -> Reply {
        self.asked.push(question);
        self.reply.unwrap_or(Reply::No)
    }
    fn pick_resolution(&mut self, _: Vec<String>) -> Option<String> {
        None
    }
    fn decode_ms(&mut self, _: f64) {}
    fn cancelled(&self) -> bool {
        false
    }
}

fn request(login: bool) -> Request {
    Request {
        sandbox: Sid::parse("stream-a").expect("sid"),
        login,
        mode: StreamMode {
            width: 1280,
            height: 800,
            fps: 60,
        },
        pointer: Pointer::Game,
        stream: StreamSettings::default(),
        retry_pause: PAUSE,
        notice_pause: PAUSE,
        login_settle: PAUSE * 5,
        login_poll: PAUSE * 2,
    }
}

fn connect(host: &FakeHost, home: &Home, req: &Request, ui: &mut Script) -> Outcome {
    let quit = AtomicBool::new(false);
    flow::connect(&host.client(), &home.player(), req, ui, &quit).expect("no call error")
}

#[test]
fn test_flow_streams_without_pairing() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(plain(false));
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    assert_eq!(
        ui.seen,
        vec![Status::Starting, Status::Connecting, Status::Streaming]
    );
    let stream = host.last("/api/v1/session/stream");
    assert_eq!(stream.body["kind"], "native", "{:?}", stream.body);
    assert_eq!(stream.body["mode"]["width"], 1280);
    assert_eq!(stream.auth.as_deref(), Some("Bearer test-token"));
    for r in host.requests() {
        assert!(
            !r.path.contains("pair") && !r.path.contains("devices"),
            "{}",
            r.path
        );
    }
}

#[test]
fn test_ticket_file_is_0600() {
    covers!("R-CLT-05", "F-RMT-01");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!(
        "stat -c %a \"$2\" \"$(dirname \"$2\")\" > \"$dir/modes\"\necho \"$@\" > \"$dir/args\"\n{}",
        ends("user")
    ));
    connect(&host, &home, &request(false), &mut Script::default());
    assert_eq!(home.read("modes"), "600\n700\n");
    let args = home.read("args");
    let path = args.split_whitespace().nth(1).expect("ticket path");
    assert!(args.starts_with("--ticket "), "{args}");
    assert!(args.trim_end().ends_with("--fullscreen"), "{args}");
    assert!(
        !std::path::Path::new(path).exists(),
        "the ticket is removed"
    );
}

#[test]
fn test_desktop_pointer_reaches_the_player() {
    covers!("F-RMT-07");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    let req = Request {
        pointer: Pointer::Desktop,
        ..request(false)
    };
    connect(&host, &home, &req, &mut Script::default());
    assert!(home.read("args").trim_end().ends_with("--absolute-mouse"));
}

#[test]
fn test_end_session_stops_the_session() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!(
        "echo '{{\"event\":\"menu\",\"choice\":\"end_session\"}}'\n{}",
        ends("user")
    ));
    let end = connect(&host, &home, &request(false), &mut Script::default());
    assert_eq!(end, Outcome::Stopped);
    assert_eq!(host.count("/api/v1/session/stop"), 1);
}

#[test]
fn test_start_answers_the_blockers_it_is_asked() {
    covers!("F-CLT-06", "F-RMT-02");
    let blocked = |r: &Req| match r.path.as_str() {
        "/api/v1/session/check" => ok(json!({"blockers": [
            {"code": "desktop_steam", "detail": "", "answers": ["confirm_desktop_steam"]},
        ]})),
        _ => plain(false)(r),
    };
    let host = FakeHost::start(blocked);
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Cancelled
    );
    assert_eq!(host.count("/api/v1/session/start"), 0, "no is no start");

    ui.reply = Some(Reply::Yes);
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    let start = host.last("/api/v1/session/start").body;
    assert_eq!(start["confirm_desktop_steam"], true, "{start}");
}

#[test]
fn test_a_blocker_without_an_answer_blocks() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/session/check" => ok(json!({"blockers": [
            {"code": "image_missing", "detail": "", "answers": []},
        ]})),
        _ => plain(false)(r),
    });
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(""), &request(false), &mut ui);
    assert_eq!(end, Outcome::Blocked);
    assert_eq!(ui.seen, vec![Status::Blocked(Code::ImageMissing)]);
    assert!(ui.asked.is_empty());
}

#[test]
fn test_a_busy_ticket_names_the_holder() {
    covers!("F-RMT-05");
    for (extra, want) in [
        (
            json!({"in_use_by": "tablet"}),
            Status::InUse("tablet".to_owned()),
        ),
        (json!({"in_use_by": ""}), Status::Blocked(Code::Busy)),
    ] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/session/stream" => refuse(409, "busy", extra.clone()),
            _ => plain(true)(r),
        });
        let mut ui = Script::default();
        connect(&host, &Home::new(""), &request(false), &mut ui);
        assert_eq!(ui.seen.last(), Some(&want));
    }
}

#[test]
fn test_the_ticket_is_removed_after_every_error_exit() {
    covers!("R-CLT-05", "F-RMT-01");
    let player = |code| Home::new(&format!("echo \"$2\" > \"$dir/path\"\nexit {code}\n"));
    for code in [2, 3, 4] {
        let home = player(code);
        let host = FakeHost::start(plain(true));
        let end = connect(&host, &home, &request(false), &mut Script::default());
        assert_eq!(end, Outcome::Failed);
        let path = home.read("path");
        assert!(!path.trim().is_empty());
        assert!(!std::path::Path::new(path.trim()).exists(), "exit {code}");
    }
}

#[test]
fn test_stop_ends_the_player_and_its_children() {
    covers!("R-CLT-05", "F-RMT-01");
    // The helper outlives the wait for its end below: only the stop of the
    // player's group ends it in time.
    let home = Home::new(&format!(
        "sleep {} &\necho $! > \"$dir/child\"\necho '{{\"event\":\"connected\"}}'\nwait\n",
        2 * podstage_testkit::wait::LIVENESS.as_secs()
    ));
    let player = home.player();
    let stop = Arc::new(AtomicBool::new(false));
    let ticket = serde_json::from_value(ticket()).expect("ticket");
    let flag = stop.clone();
    let began = std::time::Instant::now();
    let end = player.play(
        &ticket,
        Pointer::Game,
        &StreamSettings::default(),
        &stop,
        &mut |e| {
            if e == Event::Connected {
                flag.store(true, Ordering::Release);
            }
        },
    );
    assert_eq!(end, End::Stopped);
    assert!(began.elapsed() < Duration::from_secs(10));
    let child = format!("/proc/{}/stat", home.read("child").trim());
    until("the helper of the player is gone", || {
        std::fs::read_to_string(&child).map_or(true, |s| s.contains(") Z "))
    });
}

#[test]
fn test_a_missing_player_is_named_and_starts_nothing() {
    covers!("F-RMT-01");
    let host = FakeHost::start(plain(false));
    let mut player = Home::new("").player();
    player.binary = None;
    let mut ui = Script::default();
    let quit = AtomicBool::new(false);
    let end = flow::connect(&host.client(), &player, &request(false), &mut ui, &quit);
    assert_eq!(end.expect("no call"), Outcome::Failed);
    assert_eq!(ui.seen, vec![Status::NoPlayer]);
    assert!(host.requests().is_empty());
}

#[test]
fn test_a_ticket_the_host_drops_is_asked_again() {
    covers!("T-CLT-05", "F-CLT-06");
    let asked = AtomicUsize::new(0);
    let host = FakeHost::start(move |r: &Req| {
        if r.path == "/api/v1/session/stream" && asked.fetch_add(1, Ordering::Relaxed) < 2 {
            return Answer {
                status: 0,
                headers: String::new(),
                body: Vec::new(),
            };
        }
        plain(true)(r)
    });
    let home = Home::new(&ends("user"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Returned
    );
    assert_eq!(host.count("/api/v1/session/stream"), 3);
}

#[test]
fn test_an_answered_blocker_is_not_asked_again() {
    covers!("F-CLT-06", "F-RMT-02");
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/session/start" => refuse(
            409,
            "blocked",
            json!({"blockers": [{"code": "desktop_steam", "detail": "",
                "answers": ["confirm_desktop_steam", "always_close_desktop_steam"]}]}),
        ),
        _ => plain(false)(r),
    });
    let mut ui = Script {
        reply: Some(Reply::Yes),
        ..Script::default()
    };
    let end = connect(&host, &Home::new(""), &request(false), &mut ui);
    assert_eq!(end, Outcome::Blocked);
    assert_eq!(ui.asked.len(), 1);
}

#[test]
fn test_no_call_lies_between_the_ticket_and_the_player() {
    covers!("F-CLT-06", "F-RMT-01");
    // The state stops answering once the ticket is out.
    let issued = Arc::new(AtomicBool::new(false));
    let seen = issued.clone();
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/session/stream" => {
            seen.store(true, Ordering::Release);
            plain(true)(r)
        }
        "/api/v1/state" if seen.load(Ordering::Acquire) => refuse(500, "internal", json!({})),
        _ => plain(true)(r),
    });
    let mut ui = Script::default();
    let end = connect(&host, &Home::new(&ends("host")), &request(false), &mut ui);
    assert_eq!(end, Outcome::Ended);
    assert!(issued.load(Ordering::Acquire));
}

/// A host whose `stream-a` runs a stream in `codec`, waiting in grace.
fn running_in(codec: &'static str) -> impl Fn(&Req) -> Answer + Send + Sync + 'static {
    running_as("grace", codec)
}

fn running_as(
    phase: &'static str,
    codec: &'static str,
) -> impl Fn(&Req) -> Answer + Send + Sync + 'static {
    let other = plain(true);
    move |r| match r.path.as_str() {
        "/api/v1/state" => {
            let mut entry = session("stream-a");
            entry["stream"] = json!({
                "state": phase, "device": "tablet", "since": 1,
                "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": codec,
            });
            ok(state(
                vec![entry],
                vec![sandbox("stream-a", true, json!([]))],
            ))
        }
        _ => other(r),
    }
}

/// Connects with `chosen` to a stream running in `running` from a device
/// that decodes `decoders`: the flow and `podstage-play`'s arguments,
/// empty when it did not start.
fn resume(chosen: Codec, running: &'static str, decoders: &str) -> (Outcome, Vec<Status>, String) {
    let host = FakeHost::start(running_in(running));
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    std::fs::write(
        home.run().join("decoders.sh"),
        format!("echo '{{\"event\":\"decoders\",\"codecs\":{decoders}}}'\n"),
    )
    .expect("decoders script");
    let mut req = request(false);
    req.stream.codec = chosen;
    let mut ui = Script::default();
    let outcome = connect(&host, &home, &req, &mut ui);
    (outcome, ui.seen, home.read("args"))
}

const BOTH: &str = r#"["h264","hevc"]"#;

#[test]
fn test_another_codec_resumes_in_the_running_one_and_says_so() {
    covers!("F-CLT-06", "F-RMT-09");
    let (outcome, seen, args) = resume(Codec::Hevc, "h264", BOTH);
    assert_eq!(outcome, Outcome::Returned);
    assert_eq!(
        seen,
        vec![
            Status::Connecting,
            Status::OtherCodec(Codec::H264),
            Status::Streaming
        ]
    );
    assert!(args.contains("--codec h264"), "{args}");
}

#[test]
fn test_the_running_codec_is_asked_without_a_line_when_nothing_differs() {
    covers!("F-CLT-06", "F-RMT-09");
    for chosen in [Codec::Auto, Codec::H264] {
        let (_, seen, args) = resume(chosen, "h264", BOTH);
        assert_eq!(seen, vec![Status::Connecting, Status::Streaming]);
        assert!(args.contains("--codec h264"), "{args}");
    }
}

#[test]
fn test_a_running_codec_the_device_cannot_decode_ends_the_connect() {
    covers!("F-CLT-06", "F-RMT-09");
    let (outcome, seen, args) = resume(Codec::Auto, "hevc", r#"["h264"]"#);
    assert_eq!(outcome, Outcome::Failed);
    assert_eq!(
        seen,
        vec![Status::Connecting, Status::CodecLocked(Codec::Hevc)]
    );
    assert_eq!(args, "", "podstage-play does not start");
    let sandbox = Sid::parse("stream-a").expect("sid");
    let (line, _) = status_text("en", &sandbox, &seen[1]);
    assert_eq!(
        line,
        "This device cannot decode the running HEVC stream. End the session to change the codec."
    );
}

#[test]
fn test_an_undecodable_running_codec_asks_for_no_ticket() {
    covers!("F-CLT-06", "F-RMT-09");
    // A ticket would hold the session for this device, and another one that
    // decodes the stream would be refused meanwhile.
    let host = FakeHost::start(running_in("hevc"));
    let home = Home::new("");
    std::fs::write(
        home.run().join("decoders.sh"),
        "echo '{\"event\":\"decoders\",\"codecs\":[\"h264\"]}'\n",
    )
    .expect("decoders script");
    let mut ui = Script::default();
    let outcome = connect(&host, &home, &request(false), &mut ui);
    assert_eq!(outcome, Outcome::Failed);
    assert_eq!(ui.seen.last(), Some(&Status::CodecLocked(Codec::Hevc)));
    assert_eq!(host.count("/api/v1/session/stream"), 0);
}

#[test]
fn test_a_stream_another_device_plays_reads_as_in_use_not_as_codec_locked() {
    covers!("F-CLT-06", "F-RMT-09");
    let playing = running_as("streaming", "hevc");
    let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/session/stream" => refuse(409, "busy", json!({"in_use_by": "tablet"})),
        _ => playing(r),
    });
    let home = Home::new("");
    std::fs::write(
        home.run().join("decoders.sh"),
        "echo '{\"event\":\"decoders\",\"codecs\":[\"h264\"]}'\n",
    )
    .expect("decoders script");
    let mut ui = Script::default();
    let outcome = connect(&host, &home, &request(false), &mut ui);
    assert_eq!(outcome, Outcome::Blocked);
    assert_eq!(ui.seen.last(), Some(&Status::InUse("tablet".to_owned())));
    assert_eq!(host.count("/api/v1/session/stream"), 1);
    // A ticket the host grants while it streams is this device's own stream.
    let host = FakeHost::start(running_as("streaming", "hevc"));
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Failed
    );
    assert_eq!(ui.seen.last(), Some(&Status::CodecLocked(Codec::Hevc)));
    assert_eq!(host.count("/api/v1/session/stream"), 1);
}

/// `podstage-play` whose RTSP handshake the host answers with 500.
const HANDSHAKE_500: &str = "echo '{\"event\":\"ended\",\"reason\":\"error\",\
    \"detail\":\"stage RTSP handshake failed (500)\"}'\nexit 2\n";

/// The line of the last status of a connect to `host` that fails so.
fn refused_line(host: FakeHost) -> (String, Option<Status>) {
    let home = Home::new(HANDSHAKE_500);
    let mut ui = Script::default();
    assert_eq!(
        connect(&host, &home, &request(false), &mut ui),
        Outcome::Failed
    );
    let sandbox = Sid::parse("stream-a").expect("sid");
    let last = ui.seen.last().cloned();
    let line = last.as_ref().map(|s| status_text("en", &sandbox, s).0);
    (line.unwrap_or_default(), last)
}

#[test]
fn test_a_refused_resume_says_to_end_the_session() {
    covers!("F-CLT-06");
    // An HDR stream resumed by a client that asks 8 bit: every try fails.
    let (line, _) = refused_line(FakeHost::start(running_in("hevc")));
    assert_eq!(
        line,
        "The running stream does not fit this client. End the session and connect again."
    );
    // A fresh launch fails for other reasons: the detail stays.
    let (_, last) = refused_line(FakeHost::start(plain(false)));
    assert_eq!(
        last,
        Some(Status::PlayFailed {
            exit: 2,
            detail: "stage RTSP handshake failed (500)".to_owned(),
        })
    );
}

/// The host's refusal of a ticket for an SDR client on an HDR stream, in the
/// streamer's words.
const RANGE_REFUSAL: &str = "the streamer refused prepare: The running session streams HDR, \
    and this client asks for SDR. Stop the session first, or change the client's HDR setting.";

#[test]
fn test_a_refused_dynamic_range_reads_as_a_refused_resume() {
    covers!("F-CLT-06");
    let last = |detail: &'static str| {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/session/stream" => refuse(500, "internal", json!({"detail": detail})),
            _ => running_in("hevc")(r),
        });
        let mut ui = Script::default();
        let outcome = connect(&host, &Home::new(""), &request(false), &mut ui);
        assert_eq!(outcome, Outcome::Failed);
        ui.seen.last().cloned()
    };
    assert_eq!(last(RANGE_REFUSAL), Some(Status::ResumeRefused));
    // Another wording is shown as the host's refusal.
    let other = "the streamer refused prepare: The running session streams HDR.";
    assert_eq!(last(other), Some(Status::Refused(other.to_owned())));
}
