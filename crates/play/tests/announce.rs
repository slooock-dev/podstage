//! What the connection asks of the host's encoder, read off the RTSP
//! ANNOUNCE of a fake host: 0 reference frames ("host's choice") shows that
//! the decoder's invalidation capability for the codec reached the library, 1
//! that it did not. Invalidation itself also needs the host's
//! `refPicInvalidation`.
//! Its own binary: it starts streams, and the slot is process-wide.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc;

use podstage_play::conn::StreamConfig;
use podstage_play::ffi::{self, Callbacks, OpusConfig, Unit, consts};
use podstage_play::ticket;
use podstage_testkit::covers;

const FIXTURE: &str = include_str!("fixtures/ticket.json");

/// A receiver that takes nothing.
struct Nothing;

impl Callbacks for Nothing {
    fn video_setup(&self, _: i32, _: i32, _: i32, _: i32) -> bool {
        false
    }
    fn video_submit(&self, _: Unit) -> bool {
        false
    }
    fn video_cleanup(&self) {}
    fn audio_init(&self, _: &OpusConfig) -> bool {
        false
    }
    fn audio_sample(&self, _: Option<&[u8]>) {}
    fn audio_cleanup(&self) {}
    fn stage_failed(&self, _: &str, _: i32) {}
    fn started(&self) {}
    fn terminated(&self, _: i32) {}
    fn rumble(&self, _: u16, _: u16, _: u16) {}
    fn motion(&self, _: u16, _: u8, _: u16) {}
}

/// One request, its body as long as its `Content-length` says.
fn request(conn: &mut TcpStream) -> String {
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&got);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-length: "))
                .map_or(0, |n| n.trim().parse().expect("a length"));
            if body.len() >= length {
                return text.into_owned();
            }
        }
        let n = conn.read(&mut buf).expect("read");
        assert!(n > 0, "a cut request: {text:?}");
        got.extend_from_slice(&buf[..n]);
    }
}

/// Answers the handshake of a host that encodes all three codecs and knows
/// invalidation, sends the ANNOUNCE to `announced` and refuses it.
fn host(listener: TcpListener, announced: mpsc::Sender<String>) {
    for conn in listener.incoming() {
        let mut conn = conn.expect("a connection");
        let asked = request(&mut conn);
        let (status, headers, body) = match asked.split_whitespace().next() {
            Some("DESCRIBE") => (
                "200 OK",
                "",
                "a=x-nv-video[0].refPicInvalidation:1\n\
                 sprop-parameter-sets=AAAAAU\na=rtpmap:98 AV1/90000\n",
            ),
            Some("SETUP") => ("200 OK", "Session: 1\r\nTransport: server_port=9\r\n", ""),
            Some("ANNOUNCE") => ("500 Refused", "", ""),
            _ => ("200 OK", "", ""),
        };
        // The client reads to the end of the connection.
        let _ = write!(conn, "RTSP/1.0 {status}\r\n{headers}\r\n{body}");
        if asked.starts_with("ANNOUNCE") {
            let _ = announced.send(asked);
            return;
        }
    }
}

/// The ANNOUNCE of a stream of `format` alone.
fn announce(format: i32) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = listener.local_addr().expect("addr").port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || host(listener, tx));
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["address"] = "127.0.0.1".into();
    v["rtsp_port"] = port.into();
    let mut cfg =
        StreamConfig::from_ticket(&ticket::parse(v.to_string().as_bytes()).expect("ticket"));
    cfg.video_formats = format;
    cfg.codecs = consts::SCM_H264 | consts::SCM_HEVC | consts::SCM_AV1_MAIN8;
    ffi::start(&cfg, Arc::new(Nothing)).expect_err("the host refuses");
    rx.recv_timeout(podstage_testkit::wait::LIVENESS)
        .expect("an ANNOUNCE")
}

#[test]
fn invalidation_is_asked_for_hevc_and_av1() {
    covers!("F-PLY-03", "F-PLY-04");
    for (codec, format, references) in [
        ("H.264", consts::VIDEO_H264, 1),
        ("HEVC", consts::VIDEO_H265, 0),
        ("AV1", consts::VIDEO_AV1_MAIN8, 0),
    ] {
        let sent = announce(format);
        let wanted = format!("a=x-nv-video[0].maxNumReferenceFrames:{references}");
        assert!(
            sent.lines().any(|l| l.trim() == wanted),
            "{codec}: {wanted} not in {sent}"
        );
    }
}

/// The client and the host read the mask with `podstage_proto`'s bits.
#[test]
fn the_codec_bits_are_the_library_s() {
    covers!("F-PLY-01");
    use podstage_proto::api::{SCM_AV1_MAIN8, SCM_H264, SCM_HEVC};
    assert_eq!(
        (SCM_H264, SCM_HEVC, SCM_AV1_MAIN8),
        (consts::SCM_H264, consts::SCM_HEVC, consts::SCM_AV1_MAIN8)
    );
}
