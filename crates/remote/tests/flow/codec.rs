//! A connect to a session that streams already: its codec stays.

use podstage_proto::Sid;
use podstage_remote::flow::{Outcome, Status};
use podstage_remote::screens::status_text;
use podstage_remote::stream::Codec;
use podstage_testkit::covers;
use serde_json::json;

use super::support::*;
use super::{Script, connect, request, running_as, running_in};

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
