//! `browser.prepare`: its request through the streamer's reader, its
//! answer through the service's, and the token kept out of `Debug`.

use std::net::{IpAddr, Ipv4Addr};

use podstage_proto::host::{
    BrowserAnswer, BrowserPrepareRequest, HostCode, Incoming, Peer, Request, decode_request,
    read_incoming,
};
use podstage_testkit::covers;
use serde_json::json;

use super::{Sample, contract, mode, prepare_full, sample};

const HOST: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
const TOKEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a6978";

fn request() -> BrowserPrepareRequest {
    BrowserPrepareRequest {
        id: 7,
        device: Some("9f".repeat(32)),
        app_id: 1_234_567,
        mode: mode(),
        host: HOST,
        app: prepare_full().app,
        peer: Peer::Loopback,
    }
}

fn answer() -> BrowserAnswer {
    BrowserAnswer::new(
        7,
        format!("https://192.168.1.50:52111/stream?token={TOKEN}"),
        "ab".repeat(32),
        TOKEN.to_owned(),
        true,
    )
}

pub(crate) fn samples() -> Vec<Sample> {
    let minimal = BrowserPrepareRequest {
        device: None,
        app: None,
        ..request()
    };
    vec![
        sample(
            "BrowserPrepareRequest",
            Request::BrowserPrepare(request()),
            Request::BrowserPrepare(minimal),
        ),
        sample(
            "BrowserAnswer",
            answer(),
            BrowserAnswer {
                launches: false,
                ..answer()
            },
        ),
    ]
}

#[test]
fn test_browser_prepare_is_a_session_message_with_its_codes() {
    covers!("F-BRS-01");
    let c = contract();
    let spec = c
        .messages
        .iter()
        .find(|m| m.name == "browser.prepare")
        .unwrap();
    assert_eq!(spec.direction, "service_to_session");
    assert_eq!(spec.request.as_deref(), Some("BrowserPrepareRequest"));
    assert_eq!(spec.answer.as_deref(), Some("BrowserAnswer"));
    for code in [HostCode::BadRequest, HostCode::InUse, HostCode::Internal] {
        assert!(spec.codes.iter().any(|c| c == code.as_str()), "{code:?}");
    }
    // An IPv6 host reads; a host name does not: the stream checks the
    // address the page connects to against IP literals only.
    let mut line = serde_json::to_value(Request::BrowserPrepare(request())).unwrap();
    line["host"] = json!("fd00::50");
    assert!(decode_request(&line.to_string()).is_ok());
    line["host"] = json!("streamer.example");
    let e = decode_request(&line.to_string()).unwrap_err().into_answer();
    assert_eq!(e.error.code, HostCode::BadRequest);
}

/// The token admits its holder to the session's picture and input: no
/// `Debug` of the answer (a log line, a test failure) shows it.
#[test]
fn test_browser_answer_debug_leaves_the_token_out() {
    covers!("F-BRS-01");
    let shown = format!("{:?}", answer());
    assert!(!shown.contains(TOKEN), "{shown}");
    assert!(!shown.contains("192.168.1.50"), "{shown}");
    assert!(shown.contains(&"ab".repeat(32)), "{shown}");
    let line = serde_json::to_string(&answer()).unwrap();
    match read_incoming(&line).unwrap() {
        Incoming::Answer { id, body } => {
            assert_eq!(id, 7);
            assert_eq!(
                serde_json::from_value::<BrowserAnswer>(body).unwrap(),
                answer()
            );
        }
        other => panic!("not read as an answer: {other:?}"),
    }
}
