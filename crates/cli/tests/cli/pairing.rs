//! `device pair`: the PIN goes with the request it names, the address
//! printed first, directly to the head or through a running service.

use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::time::Duration;

use podstage_testkit::covers;
use podstage_testkit::fake_head::waiting;

use super::devices::row;
use super::support::Cli;

#[test]
fn test_device_pair_without_a_head_says_so_in_the_catalog_sentence() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    let ran = cli.run(&["device", "pair", "1234"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert_eq!(
        ran.err,
        "podstage: host_offline: The host does not answer Moonlight. Try again shortly.\n"
    );
    let bad = cli.run(&["device", "pair", "12ab"]);
    assert_eq!(bad.code, 1, "{bad:?}");
    assert!(bad.err.contains("invalid"), "{bad:?}");
}

#[test]
fn test_device_pair_stores_the_device_and_tells_the_head() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    let head = cli.head_pairs("steamdeck");
    let ran = cli.ok(&[
        "device",
        "pair",
        "0042",
        "--request",
        "r1",
        "--sandbox",
        "stream-a",
    ]);
    assert_eq!(
        ran.out,
        "Pairing 192.168.1.50 (name: \"steamdeck\").\nPaired 'steamdeck'; it opens: stream-a.\n"
    );
    assert_eq!(head.pins(), [("r1".to_owned(), "0042".to_owned())]);
    assert_eq!(
        row(&cli.ok(&["device", "list"]).out, "steamdeck")[1],
        "moonlight"
    );
}

#[test]
fn test_device_pair_takes_the_request_when_several_wait() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    let head = cli.head_pairs("steamdeck");
    head.pending_with(vec![
        waiting("r1", "192.168.1.50", "192.0.2.66"),
        waiting("r2", "", "192.168.1.50"),
    ]);
    // Without a PIN the command lists what waits, the address first: a name
    // that looks like one stays behind it.
    assert_eq!(
        cli.ok(&["device", "pair"]).out,
        "Waiting for a PIN:\n\
         \x20 192.0.2.66 (name: \"192.168.1.50\")  --request r1\n\
         \x20 192.168.1.50 (no name)  --request r2\n"
    );
    let ran = cli.run(&["device", "pair", "0042", "--all-sandboxes"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    for part in ["--request r1", "--request r2"] {
        assert!(ran.err.contains(part), "{part}: {ran:?}");
    }
    assert!(head.pins().is_empty());
    let ran = cli.ok(&[
        "device",
        "pair",
        "0042",
        "--request",
        "r2",
        "--sandbox",
        "stream-b",
    ]);
    assert_eq!(
        ran.out,
        "Pairing 192.168.1.50 (no name).\nPaired 'steamdeck'; it opens: stream-b.\n"
    );
    assert_eq!(head.pins(), [("r2".to_owned(), "0042".to_owned())]);
}

/// Without a terminal nobody can check the address of the one that waits.
#[test]
fn test_device_pair_sends_no_pin_without_its_request() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    let head = cli.head_pairs("steamdeck");
    let lone = cli.run(&["device", "pair", "0042", "--all-sandboxes"]);
    assert_eq!(lone.code, 2, "{lone:?}");
    assert!(
        lone.err
            .contains("192.168.1.50 (name: \"steamdeck\")  --request r1"),
        "{lone:?}"
    );
    let gone = cli.run(&[
        "device",
        "pair",
        "0042",
        "--request",
        "r9",
        "--all-sandboxes",
    ]);
    assert_eq!(gone.code, 1, "{gone:?}");
    assert!(
        gone.err.contains("This pairing request is gone"),
        "{gone:?}"
    );
    head.pending_with(Vec::new());
    let none = cli.run(&["device", "pair", "0042"]);
    assert_eq!(none.code, 1, "{none:?}");
    assert!(none.err.contains("no device waits for a PIN"), "{none:?}");
    assert_eq!(
        cli.ok(&["device", "pair"]).out,
        "No device waits for a PIN.\nMoonlight cannot reach podstage: access from the network \
         is off. Switch it on first: podstage web enable\n"
    );
    assert!(head.pins().is_empty());
}

/// With several sandboxes the PIN waits for the choice; one is taken.
#[test]
fn test_device_pair_asks_which_sandbox_before_the_pin_goes_out() {
    covers!("F-DEV-11", "F-DEV-18");
    let cli = Cli::new();
    cli.two();
    let head = cli.head_pairs("steamdeck");
    let ran = cli.run(&["device", "pair", "0042", "--request", "r1"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    for part in [
        "--sandbox stream-a",
        "--sandbox stream-b",
        "--all-sandboxes",
    ] {
        assert!(ran.err.contains(part), "{part}: {ran:?}");
    }
    let gone = cli.run(&["device", "pair", "0042", "--sandbox", "stream-c"]);
    assert_eq!(gone.code, 2, "{gone:?}");
    assert!(gone.err.contains("no sandbox stream-c"), "{gone:?}");
    assert!(head.pins().is_empty());
    cli.config("schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n");
    let ran = cli.ok(&["device", "pair", "0042", "--request", "r1"]);
    assert!(ran.out.ends_with("it opens: stream-a.\n"), "{ran:?}");
}

/// With the service up the PIN goes through its route, so the service
/// forgets what it last told the head.
#[test]
fn test_device_pair_goes_through_a_running_service() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    let socket = cli.ctx().paths.api_socket();
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    // The pending list is asked before the PIN goes out.
    let seen = std::thread::spawn(move || {
        let list = concat!(
            r#"{"pending":[{"request":"r7","name":"steamdeck","#,
            r#""address":"192.168.1.50","since":0}]}"#
        );
        let device = concat!(
            r#"{"id":"0011aabb","name":"steamdeck","created":0,"#,
            r#""kind":"moonlight","last_seen":null,"sandboxes":null}"#
        );
        [list, device].map(|body| answer_one(&listener, body))
    });
    assert_eq!(
        cli.ok(&[
            "device",
            "pair",
            "0042",
            "--request",
            "r7",
            "--all-sandboxes"
        ])
        .out,
        "Pairing 192.168.1.50 (name: \"steamdeck\").\nPaired 'steamdeck'; it opens: all.\n"
    );
    let [list, pair] = seen.join().unwrap();
    assert!(
        list.starts_with("GET /api/v1/auth/devices/pending "),
        "{list}"
    );
    assert!(
        pair.starts_with("POST /api/v1/auth/devices/pair "),
        "{pair}"
    );
    assert!(
        pair.ends_with(r#"{"request":"r7","pin":"0042","sandboxes":null}"#),
        "{pair}"
    );
    // Nothing was written by the command itself.
    assert_eq!(cli.ok(&["device", "list"]).out, "No devices signed in.\n");
}

/// Answers the next request on `listener` with `body` and returns it. A
/// connection that sends nothing only asks whether anything listens.
fn answer_one(listener: &UnixListener, body: &str) -> String {
    loop {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        let whole = |got: &[u8]| {
            got.ends_with(b"}") || (got.starts_with(b"GET ") && got.ends_with(b"\r\n\r\n"))
        };
        while !whole(&got) {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
        if got.is_empty() {
            continue;
        }
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        return String::from_utf8(got).unwrap();
    }
}
