//! HDR at the connect: what is asked of the host, and a running session of
//! the other dynamic range.

use podstage_proto::host::Sends;
use podstage_remote::flow::Note;
use podstage_remote::stream::Codec;

use super::*;

const STREAM: &str = "/api/v1/session/stream";

/// A host that offers HDR, `stream-a` running in `runs_hdr` with `codec`;
/// it answers the ticket with `stream`.
fn host(
    runs_hdr: bool,
    codec: &'static str,
    stream: impl Fn(&Req) -> Answer + Send + Sync + 'static,
) -> FakeHost {
    FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/state" => {
            let mut running = session("stream-a");
            running["stream"] = json!({
                "state": "streaming", "device": "tablet", "since": 1, "can_join": true,
                "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": codec,
            });
            if runs_hdr {
                running["stream"]["hdr"] = json!(true);
            }
            let own = sandbox("stream-a", true, json!([]));
            let mut state = state(vec![running], vec![own]);
            state["host"]["hdr"] = json!(true);
            state["host"]["beside"] = json!(true);
            ok(state)
        }
        STREAM => stream(r),
        _ => plain(true)(r),
    })
}

/// A podstage-play that shows `codecs` in HDR.
fn home(codecs: &str) -> Home {
    let home = Home::new(&ends("user"));
    let line = format!("echo '{{\"event\":\"hdr\",\"codecs\":{codecs}}}'\n");
    std::fs::write(home.run().join("hdr.sh"), line).expect("hdr script");
    home
}

fn asks(codec: Codec) -> Request {
    Request {
        hdr: true,
        stream: StreamSettings {
            codec,
            ..StreamSettings::default()
        },
        ..request(false)
    }
}

/// The host's answer where the running session has the other range.
fn other() -> Answer {
    refuse(
        400,
        "invalid",
        json!({"detail": "hdr: The running session streams in the other range.",
               "fields": {"hdr": "The running session streams in the other range."}}),
    )
}

const BOTH: &str = r#"["av1","hevc"]"#;

/// The codec of a running session, else the chosen one, is asked alone;
/// H.264 has no HDR.
#[test]
fn test_hdr_is_asked_in_the_codec_of_the_stream() {
    covers!("F-HDR-04");
    for (codec, running, want) in [
        (Codec::Auto, "pyrowave", Some(json!(["av1", "hevc"]))),
        (Codec::Hevc, "pyrowave", Some(json!(["hevc"]))),
        (Codec::H264, "pyrowave", None),
        (Codec::H264, "hevc", Some(json!(["hevc"]))),
        (Codec::Auto, "av1", Some(json!(["av1"]))),
    ] {
        let host = host(true, running, |_| ok(ticket()));
        connect(&host, &home(BOTH), &asks(codec), &mut Script::default());
        let body = host.last(STREAM).body;
        assert_eq!(body.get("hdr"), want.as_ref(), "{codec:?} {running}");
    }
    // A screen that shows nothing in HDR after all gets SDR.
    let host = host(true, "hevc", |_| ok(ticket()));
    connect(
        &host,
        &home("[]"),
        &asks(Codec::Auto),
        &mut Script::default(),
    );
    assert!(host.last(STREAM).body.get("hdr").is_none());
}

/// A running SDR session is taken as it is: no question of the host or the
/// player, and a line for who set HDR.
#[test]
fn test_a_running_sdr_session_is_taken_in_sdr() {
    covers!("F-HDR-02", "F-HDR-04", "F-RMT-11");
    const LINE: &str = "The running session streams without HDR: connecting without it.";
    for hdr in [true, false] {
        let host = host(false, "hevc", |_| ok(ticket()));
        let home = home(BOTH);
        let script = home.run().join("hdr.sh");
        std::fs::write(&script, ": > \"$run/asked\"\n").expect("hdr script");
        let mut ui = Script::default();
        let req = Request {
            hdr,
            ..request(false)
        };
        assert_eq!(connect(&host, &home, &req, &mut ui), Outcome::Returned);
        assert!(host.last(STREAM).body.get("hdr").is_none());
        assert!(!home.run().join("asked").exists(), "the player's check");
        let said = |s: &Status| status_text("en", &req.sandbox, s).0 == LINE;
        assert_eq!(ui.seen.iter().filter(|s| said(s)).count(), usize::from(hdr));
        assert!(!ui.seen.iter().any(Status::unfit));
    }
}

/// The refusal names HDR, and the session runs on.
#[test]
fn test_an_hdr_session_does_not_fit_a_device_without() {
    covers!("F-HDR-02", "F-HDR-04", "F-RMT-11");
    let host = host(true, "hevc", |_| other());
    let mut ui = Script::default();
    let req = request(false);
    let end = connect(&host, &home(BOTH), &req, &mut ui);
    assert_eq!(end, Outcome::Failed);
    let last = ui.seen.last().expect("a line");
    assert!(last.unfit(), "the session runs on");
    assert_eq!(
        status_text("en", &req.sandbox, last).0,
        "The running session streams HDR, which this device does not show or has off. End the session and connect again."
    );
    assert_eq!(host.count("/api/v1/session/stop"), 0);
}

/// A device beside another asks for the range that runs, and for no other.
#[test]
fn test_a_second_device_asks_for_the_range_that_runs() {
    covers!("F-HDR-02", "F-BSD-05");
    let watch = |req: Request| Request {
        beside: Some(Sends::Watch),
        ..req
    };
    for (runs_hdr, want) in [(true, Some(json!(["av1", "hevc"]))), (false, None)] {
        let host = host(runs_hdr, "hevc", |_| ok(ticket()));
        let end = connect(
            &host,
            &home(BOTH),
            &watch(asks(Codec::Auto)),
            &mut Script::default(),
        );
        assert_eq!(end, Outcome::Beside);
        assert_eq!(host.last(STREAM).body.get("hdr"), want.as_ref());
    }
    let host = host(true, "hevc", |_| other());
    let mut ui = Script::default();
    let end = connect(&host, &home(BOTH), &watch(request(false)), &mut ui);
    assert_eq!(end, Outcome::Beside);
    let last = ui.seen.last().expect("a line");
    assert_eq!(*last, Status::Beside(Note::Hdr));
    assert_eq!(
        status_text("en", &request(false).sandbox, last).0,
        "stream-a streams HDR, and this device joins only with HDR too."
    );
    assert_eq!(host.count(STREAM), 1, "asked once");
}

/// A player that cannot show the HDR stream after all says what to change.
#[test]
fn test_a_screen_without_hdr_names_the_setting() {
    covers!("F-HDR-03", "F-HDR-04");
    let host = FakeHost::start(plain(true));
    let home = Home::new(
        "echo '{\"event\":\"ended\",\"reason\":\"error\",\"detail\":\"no HDR\"}'\nexit 6\n",
    );
    let mut ui = Script::default();
    let end = connect(&host, &home, &request(false), &mut ui);
    assert_eq!(end, Outcome::Failed);
    let last = ui.seen.last().expect("a line");
    let (line, _) = status_text("en", &request(false).sandbox, last);
    assert_eq!(
        line,
        "The stream ended with an error. (6)\nHDR does not reach this screen. Set HDR to Off under Stream and connect again."
    );
}
