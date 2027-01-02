//! Full and minimal samples of the stream ticket, connect and streamed
//! login objects of `api::play` (neutral test data).

use std::net::{IpAddr, Ipv4Addr};

use podstage_proto::api::*;
use podstage_proto::stream::PlayCodec;

use super::common::{Sample, sid};

fn mode() -> StreamMode {
    StreamMode {
        width: 1280,
        height: 800,
        fps: 60,
    }
}

fn stream_request() -> StreamRequest {
    StreamRequest {
        sandbox: sid("stream-a"),
        fps_millihz: None,
        own_guide: false,
        sealed: false,
        lets_in: false,
        hdr: Vec::new(),
        game: None,
        beside: None,
        kind: StreamKind::Native,
        mode: mode(),
    }
}

fn keys() -> TicketKeys {
    TicketKeys {
        key: "000102030405060708090a0b0c0d0e0f".into(),
        key_id: 7,
    }
}

fn audio() -> StreamAudio {
    StreamAudio {
        channels: 2,
        mask: 3,
    }
}

fn native_ticket() -> NativeTicket {
    NativeTicket {
        sandbox: sid("stream-a"),
        fps_millihz: None,
        address: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
        rtsp_port: 52021,
        app_id: 3,
        keys: keys(),
        mode: mode(),
        audio: audio(),
        codecs: 257,
        hdr: false,
        mouse_keyboard: true,
        sealed: false,
    }
}

const TOKEN: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a6978";

fn browser_ticket() -> BrowserTicket {
    BrowserTicket {
        sandbox: sid("stream-a"),
        url: format!("https://192.168.1.50:52111/stream?token={TOKEN}"),
        cert_hash: "ab".repeat(32),
        token: TOKEN.into(),
    }
}

/// The browser ticket's token admits its holder to the session's picture
/// and input: its `Debug` shows neither the token nor the url holding it,
/// and the route's answer reads as the one ticket of each kind.
#[test]
fn test_browser_ticket_debug_leaves_the_token_out() {
    podstage_testkit::covers!("F-BRS-05");
    let shown = format!("{:?}", StreamTicket::Browser(browser_ticket()));
    assert!(!shown.contains(TOKEN), "{shown}");
    assert!(!shown.contains("192.168.1.50"), "{shown}");
    for ticket in [
        StreamTicket::Native(native_ticket()),
        StreamTicket::Browser(browser_ticket()),
    ] {
        let line = serde_json::to_string(&ticket).unwrap();
        assert_eq!(serde_json::from_str::<StreamTicket>(&line).unwrap(), ticket);
    }
}

fn connect_request() -> ConnectRequest {
    ConnectRequest {
        sandbox: sid("stream-a"),
    }
}

fn f_connect_info() -> ConnectInfo {
    ConnectInfo {
        name: "podstage".into(),
        addresses: vec!["192.168.1.50".into()],
        port: 47989,
        app: "stream-a".into(),
    }
}

fn m_connect_info() -> ConnectInfo {
    ConnectInfo {
        addresses: vec![],
        ..f_connect_info()
    }
}

fn f_login_request() -> LoginRequest {
    LoginRequest {
        sandbox: sid("stream-a"),
        resolution: Some("1280x800@60".into()),
        close_sandbox_steam: true,
        confirm_desktop_steam: true,
        always_close_desktop_steam: true,
    }
}

fn m_login_request() -> LoginRequest {
    LoginRequest {
        sandbox: sid("stream-a"),
        resolution: None,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
    }
}

fn f_finish_login() -> FinishLogin {
    FinishLogin {
        sandbox: sid("stream-a"),
        since: Some(1797490000),
        force: true,
        close_sandbox_steam: true,
        confirm_desktop_steam: true,
        always_close_desktop_steam: true,
        leave_out_taken_over: true,
    }
}

fn m_finish_login() -> FinishLogin {
    FinishLogin {
        sandbox: sid("stream-a"),
        since: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(
        StreamRequest,
        StreamRequest {
            fps_millihz: Some(59_940),
            own_guide: true,
            sealed: true,
            lets_in: true,
            beside: Some(podstage_proto::host::Sends::Watch),
            hdr: vec![PlayCodec::Hevc, PlayCodec::Av1],
            game: Some("steam:1001".into()),
            ..stream_request()
        },
        stream_request()
    ));
    out.push(sample!(StreamMode, mode(), mode()));
    out.push(sample!(
        NativeTicket,
        NativeTicket {
            fps_millihz: Some(59_940),
            sealed: true,
            ..native_ticket()
        },
        native_ticket()
    ));
    out.push(sample!(TicketKeys, keys(), keys()));
    out.push(sample!(BrowserTicket, browser_ticket(), browser_ticket()));
    out.push(sample!(StreamAudio, audio(), audio()));
    out.push(sample!(
        ConnectRequest,
        connect_request(),
        connect_request()
    ));
    out.push(sample!(ConnectInfo, f_connect_info(), m_connect_info()));
    out.push(sample!(LoginRequest, f_login_request(), m_login_request()));
    out.push(sample!(FinishLogin, f_finish_login(), m_finish_login()));
}

/// A host that does not name `mouse_keyboard` takes mouse and keyboard: the
/// ticket reads with the capture on, it does not fail to decode.
#[test]
fn test_a_ticket_without_mouse_keyboard_reads_as_on() {
    podstage_testkit::covers!("F-TKT-01");
    let mut ticket = serde_json::to_value(native_ticket()).unwrap();
    ticket.as_object_mut().unwrap().remove("mouse_keyboard");
    let read: NativeTicket = serde_json::from_value(ticket).unwrap();
    assert!(read.mouse_keyboard);
}

/// A host from before the picture's cipher names no `sealed`, and one whose
/// streamer has none writes the ticket of before: the client streams plain.
#[test]
fn test_a_ticket_without_sealed_promises_no_cipher() {
    podstage_testkit::covers!("F-TKT-01");
    let ticket = serde_json::to_value(native_ticket()).unwrap();
    assert!(ticket.get("sealed").is_none(), "{ticket}");
    let read: NativeTicket = serde_json::from_value(ticket).unwrap();
    assert!(!read.sealed);
}

/// A service or streamer from before the exact rate names no `fps_millihz`
/// and no `own_guide`: that reads as "does not take it", or it would be sent
/// a key it refuses. So does no `sealed`, which is no cipher to promise either.
#[test]
fn test_a_host_that_does_not_name_the_exact_rate_does_not_take_it() {
    podstage_testkit::covers!("F-TKT-01");
    let host = serde_json::json!({
        "name": "podstage", "load": null, "up": true, "port": 47800, "mouse_keyboard": true,
    });
    let host: HostInfo = serde_json::from_value(host).unwrap();
    assert!(!host.fps_millihz && !host.own_guide && !host.sealed);
    let caps = serde_json::json!({"codecs": 1, "hdr": false, "pyrowave": false});
    let caps: podstage_proto::host::Capabilities = serde_json::from_value(caps).unwrap();
    assert!(!caps.fps_millihz && !caps.own_guide && !caps.sealed);
}
