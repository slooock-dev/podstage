//! The stream ticket: the shape the server writes (`fixtures/ticket.json`),
//! the refusals, and the file that goes as soon as it is read.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use podstage_play::ticket::{self, Audio, Keys, Mode, NativeTicket};
use podstage_testkit::covers;

const FIXTURE: &str = include_str!("fixtures/ticket.json");

fn fixture() -> serde_json::Value {
    serde_json::from_str(FIXTURE).expect("fixture")
}

fn parsed(v: &serde_json::Value) -> Result<NativeTicket, String> {
    ticket::parse(&serde_json::to_vec(v).expect("json"))
}

#[test]
fn ticket_parses_and_the_file_is_removed() {
    covers!("F-PLY-01");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ticket.json");
    std::fs::write(&path, FIXTURE).expect("write");
    let t = ticket::take(&path).expect("ticket");
    assert!(!path.exists(), "the ticket file holds the session keys");
    assert_eq!(
        t,
        NativeTicket {
            sandbox: "stream-a".to_owned(),
            fps_millihz: None,
            address: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
            rtsp_port: 52021,
            app_id: 3,
            keys: Keys {
                key: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
                key_id: 7,
            },
            mode: Mode {
                width: 1280,
                height: 800,
                fps: 60,
            },
            audio: Audio {
                channels: 2,
                mask: 3,
            },
            codecs: 257,
            hdr: false,
            mouse_keyboard: true,
            sealed: true,
        }
    );
}

#[test]
fn an_unreadable_ticket_names_the_path() {
    covers!("F-PLY-01");
    let err = ticket::take(Path::new("/nonexistent/ticket.json")).unwrap_err();
    assert!(err.contains("/nonexistent/ticket.json"), "{err}");
}

#[test]
fn a_ticket_that_does_not_parse_is_removed_too() {
    covers!("F-PLY-01");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ticket.json");
    std::fs::write(&path, "{\"keys\":").expect("write");
    assert!(ticket::take(&path).is_err());
    assert!(!path.exists());
}

#[test]
fn unknown_keys_are_ignored() {
    covers!("F-PLY-01");
    let mut v = fixture();
    v["kind"] = "native".into();
    v["keys"]["extra"] = 1.into();
    assert!(parsed(&v).is_ok());
}

#[test]
fn an_ipv6_address_is_taken() {
    covers!("F-PLY-01");
    let mut v = fixture();
    v["address"] = "fd00::50".into();
    assert!(parsed(&v).expect("ticket").address.is_ipv6());
}

#[test]
fn bad_fields_are_refused() {
    covers!("F-PLY-01");
    use serde_json::json;
    // (pointer, value, why)
    let cases = [
        ("/sandbox", json!(""), "empty sandbox"),
        (
            "/address",
            json!("podstage.local"),
            "a name, not an address",
        ),
        ("/address", json!("192.168.1.50:52021"), "address with port"),
        ("/rtsp_port", json!(0), "port 0"),
        ("/rtsp_port", json!(70000), "port above 65535"),
        ("/app_id", json!(0), "app id 0"),
        ("/app_id", json!(2_147_483_648_u64), "app id above 2^31-1"),
        ("/keys/key", json!("0001"), "short key"),
        (
            "/keys/key",
            json!("000102030405060708090a0b0c0d0e0g"),
            "not hex",
        ),
        (
            "/keys/key",
            json!("000102030405060708090a0b0c0d0e0f00"),
            "long key",
        ),
        ("/keys/key_id", json!(0), "key id 0"),
        ("/keys/key_id", json!(-7), "negative key id"),
        (
            "/keys/key_id",
            json!(2_147_483_648_u64),
            "key id above 2^31-1",
        ),
        ("/mode/width", json!(0), "width 0"),
        ("/mode/height", json!(8193), "height above 8192"),
        ("/mode/fps", json!(0), "fps 0"),
        ("/audio/channels", json!(3), "three channels"),
        ("/codecs", json!(0), "no codec"),
        ("/hdr", json!("no"), "hdr not a bool"),
    ];
    for (pointer, value, why) in cases {
        let mut v = fixture();
        *v.pointer_mut(pointer).expect(pointer) = value;
        assert!(parsed(&v).is_err(), "{why} was taken");
    }
    for key in [
        "sandbox",
        "address",
        "rtsp_port",
        "app_id",
        "keys",
        "mode",
        "audio",
        "codecs",
        "hdr",
    ] {
        let mut v = fixture();
        v.as_object_mut().expect("object").remove(key);
        assert!(parsed(&v).is_err(), "a ticket without {key} was taken");
    }
}

#[test]
fn the_exact_rate_is_read_and_must_fit_fps() {
    covers!("F-PLY-01");
    let mut v = fixture();
    assert_eq!(parsed(&v).expect("ticket").fps_millihz, None);
    v["fps_millihz"] = 59_940.into();
    assert_eq!(parsed(&v).expect("ticket").fps_millihz, Some(59_940));
    for bad in [0, 59_000, 60_500] {
        v["fps_millihz"] = bad.into();
        assert!(parsed(&v).is_err(), "{bad}");
    }
}
