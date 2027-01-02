//! The head, in process: identity, capabilities, serverinfo, the device
//! list and `head.sock`. Pairing and launch are in `head/pairing.rs` and
//! `head/launch.rs`. A fake Moonlight speaks GameStream to it, a fake
//! service speaks the host contract on its socket.

#[path = "head/fixture.rs"]
mod fixture;
#[path = "head/launch.rs"]
mod launch;
#[path = "head/moonlight.rs"]
mod moonlight;
#[path = "head/pairing.rs"]
mod pairing;
#[path = "head/service.rs"]
mod service;
#[path = "head/surface.rs"]
mod surface;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::Duration;

use aws_lc_rs::signature::{
    RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_SHA256, RsaKeyPair, UnparsedPublicKey,
};
use podstage_host::head::Head;
use podstage_host::identity;
use podstage_testkit::covers;
use rustls::pki_types::PrivateKeyDer;
use rustls::pki_types::pem::PemObject;
use serde_json::{Value, json};

use fixture::{Fixture, LOOPBACK, TestHead, identity_cert_pem, steamdeck, stranger, tablet};
use moonlight::{cert_der, http};
use service::{Service, app, device};

const HOST: &str = env!("CARGO_BIN_EXE_podstage-host");

fn current_thread() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// The pair of `dir` signs with the key and verifies with the certificate.
fn pair_matches(dir: &std::path::Path) -> bool {
    let cert = fs::read_to_string(dir.join(identity::CERT)).unwrap();
    let key = fs::read_to_string(dir.join(identity::KEY)).unwrap();
    let der = PrivateKeyDer::from_pem_slice(key.as_bytes()).unwrap();
    let pair = RsaKeyPair::from_pkcs8(der.secret_der()).unwrap();
    let mut sig = vec![0; pair.public_modulus_len()];
    let rng = aws_lc_rs::rand::SystemRandom::new();
    pair.sign(&RSA_PKCS1_SHA256, &rng, b"podstage", &mut sig)
        .unwrap();
    let (_, pem) = x509_parser::pem::parse_x509_pem(cert.as_bytes()).unwrap();
    let parsed = pem.parse_x509().unwrap();
    let public = parsed.public_key().subject_public_key.data.to_vec();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, public)
        .verify(b"podstage", &sig)
        .is_ok()
}

#[test]
fn identity_new_writes_a_matching_pair_and_refuses_a_non_empty_dir() {
    covers!("F-HST-01");
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("identity");
    let out = Command::new(HOST)
        .args(["identity", "new", "--dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    for name in [identity::CERT, identity::KEY, identity::UNIQUE_ID] {
        let mode = fs::metadata(dir.join(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
    let unique_id = fs::read_to_string(dir.join(identity::UNIQUE_ID)).unwrap();
    let unique_id = unique_id.trim_end_matches('\n');
    assert_eq!(unique_id.len(), 16, "{unique_id:?}");
    assert!(
        unique_id.bytes().all(|b| b.is_ascii_hexdigit()),
        "{unique_id:?}"
    );
    assert!(pair_matches(&dir));
    let loaded = identity::load(&dir).unwrap();
    assert_eq!(loaded.unique_id, unique_id);

    // A second run, or a folder with anything in it, writes nothing.
    let before = fs::read(dir.join(identity::KEY)).unwrap();
    let again = Command::new(HOST)
        .args(["identity", "new", "--dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("not empty"));
    assert_eq!(fs::read(dir.join(identity::KEY)).unwrap(), before);

    let other = tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join(".keep"), "").unwrap();
    assert!(identity::create(&other).is_err());
    assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
}

#[test]
fn identity_pair_reads_as_matching_in_the_doctor() {
    covers!("F-DOC-10");
    // The doctor reads the pair without an X.509 parser: it must agree
    // with the identity this binary writes.
    let (cert, key) = identity::generate("podstage").unwrap();
    let (_, other) = identity::generate("podstage").unwrap();
    assert_eq!(podstage_core::auth::key_matches(&cert, &key), Some(true));
    assert_eq!(podstage_core::auth::key_matches(&cert, &other), Some(false));
}

#[test]
fn a_test_head_is_never_another_listener_on_its_port() {
    covers!("F-HST-01");
    // Another program holds the HTTP port: the head's bind fails, and a
    // connect to the port would still answer.
    let fixture = Fixture::new();
    let foreign = std::net::TcpListener::bind(("0.0.0.0", fixture.port_base)).unwrap();
    let err = TestHead::start_on(fixture).err().unwrap();
    assert!(err.starts_with("the head stopped"), "{err}");
    drop(foreign);
}

#[test]
fn head_refuses_to_start_without_an_identity() {
    covers!("F-HST-01");
    let rt = current_thread();
    let fixture = Fixture::new();
    let dir = fixture.options().identity;

    // Empty folder: nothing created, no socket bound.
    for entry in fs::read_dir(&dir).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let err = rt.block_on(Head::start(fixture.options())).err().unwrap();
    assert!(err.contains(identity::CERT), "{err}");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    assert!(!fixture.socket().exists());

    // No folder.
    fs::remove_dir(&dir).unwrap();
    assert!(rt.block_on(Head::start(fixture.options())).is_err());
    assert!(!dir.exists());

    // A key that is not the certificate's.
    fixture::write_identity(&dir);
    fs::write(dir.join(identity::KEY), &steamdeck().key_pem).unwrap();
    let err = rt.block_on(Head::start(fixture.options())).err().unwrap();
    assert!(err.contains("does not match"), "{err}");

    // An identity of another key type: the pairing handshake signs with RSA.
    let ec = rcgen::KeyPair::generate().unwrap();
    let ec_cert = rcgen::CertificateParams::default()
        .self_signed(&ec)
        .unwrap();
    fs::write(dir.join(identity::CERT), ec_cert.pem()).unwrap();
    fs::write(dir.join(identity::KEY), ec.serialize_pem()).unwrap();
    let err = rt.block_on(Head::start(fixture.options())).err().unwrap();
    assert!(err.contains("not an RSA key"), "{err}");

    // A unique id that is not 16 hex digits.
    fixture::write_identity(&dir);
    fs::write(dir.join(identity::UNIQUE_ID), "podstage\n").unwrap();
    assert!(rt.block_on(Head::start(fixture.options())).is_err());

    // No caps file: Moonlight would negotiate a codec nobody encodes.
    fixture::write_identity(&dir);
    fs::remove_file(fixture.options().caps).unwrap();
    let err = rt.block_on(Head::start(fixture.options())).err().unwrap();
    assert!(err.contains("caps"), "{err}");
    assert!(!fixture.socket().exists());
}

#[test]
fn caps_without_encode_queue_lists_no_codec() {
    covers!("F-HST-07");
    // No Vulkan driver at all: no device, no encode queue.
    let out = Command::new(HOST)
        .arg("caps")
        .env("VK_DRIVER_FILES", "/nonexistent/icd.json")
        .env("VK_ICD_FILENAMES", "/nonexistent/icd.json")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let caps: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(
        caps,
        json!({"codecs": 0, "hdr": false, "pyrowave": false, "fps_millihz": true, "own_guide": true, "sealed": true, "beside": false})
    );
    let read: podstage_proto::host::Capabilities = serde_json::from_str(&stdout).unwrap();
    assert_eq!(read.codecs, 0);
}

#[test]
fn serverinfo_carries_identity_and_https_port() {
    covers!("F-HST-02");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = Service::connect(&t.socket());
    svc.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);

    let info = http(LOOPBACK, t.http_port(), "/serverinfo");
    assert_eq!(info.status, 200);
    assert_eq!(info.tag("hostname").as_deref(), Some("podstage"));
    assert_eq!(info.tag("uniqueid").as_deref(), Some("0A1B2C3D4E5F6071"));
    assert_eq!(info.tag("HttpsPort"), Some(t.https_port().to_string()));
    assert_eq!(info.tag("ExternalPort"), Some(t.http_port().to_string()));
    assert_eq!(info.tag("ServerCodecModeSupport").as_deref(), Some("257"));
    assert_eq!(info.tag("PairStatus").as_deref(), Some("0"));

    let secure = deck.https(LOOPBACK, t.https_port(), "/serverinfo");
    assert_eq!(secure.status, 200);
    assert_eq!(
        secure.server_cert.as_deref(),
        Some(cert_der(identity_cert_pem()).as_ref())
    );
    assert_eq!(secure.tag("PairStatus").as_deref(), Some("1"));
    assert_eq!(secure.tag("uniqueid").as_deref(), Some("0A1B2C3D4E5F6071"));
}

#[test]
fn serverinfo_currentgame_only_while_that_device_streams() {
    covers!("F-HST-02");
    let t = TestHead::start();
    let (deck, tab) = (steamdeck(), tablet());
    let mut svc = Service::connect(&t.socket());
    svc.devices(vec![
        device("0000000a", "steamdeck", &deck, json!("all")),
        device("0000000b", "tablet", &tab, json!("all")),
    ]);
    svc.apps(vec![
        app(1001, "stream-a", Some(&deck.fingerprint)),
        app(1002, "stream-b", None),
    ]);
    let game = |ml: &moonlight::Moonlight| {
        let info = ml.https(LOOPBACK, t.https_port(), "/serverinfo");
        (info.tag("currentgame").unwrap(), info.tag("state").unwrap())
    };

    let (current, state) = game(&deck);
    assert_eq!(current, "1001");
    assert!(state.ends_with("_SERVER_BUSY"), "{state}");
    let (current, state) = game(&tab);
    assert_eq!(current, "0");
    assert!(state.ends_with("_SERVER_FREE"), "{state}");
    let plain = http(LOOPBACK, t.http_port(), "/serverinfo");
    assert_eq!(plain.tag("currentgame").as_deref(), Some("0"));

    // The device may no longer open what it streams: no currentgame.
    svc.devices(vec![device("0000000a", "steamdeck", &deck, json!([1002]))]);
    assert_eq!(game(&deck).0, "0");

    // The stream ended.
    svc.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    svc.apps(vec![
        app(1001, "stream-a", None),
        app(1002, "stream-b", None),
    ]);
    assert_eq!(game(&deck).0, "0");
}

#[test]
fn unknown_certificate_is_unpaired() {
    covers!("F-HST-02", "F-HST-04", "F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let other = stranger();
    let mut svc = Service::subscribed(&t.socket());
    svc.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    svc.apps(vec![app(1001, "stream-a", Some(&other.fingerprint))]);

    let info = other.https(LOOPBACK, t.https_port(), "/serverinfo");
    assert_eq!(info.tag("PairStatus").as_deref(), Some("0"));
    assert_eq!(info.tag("currentgame").as_deref(), Some("0"));
    for path in [
        "/applist".to_owned(),
        "/appasset?appid=1001&AssetType=2&AssetIdx=0".to_owned(),
        launch::launch_path(1001),
        launch::resume_path(),
        "/cancel".to_owned(),
    ] {
        let answer = other.https(LOOPBACK, t.https_port(), &path);
        assert_eq!(answer.status, 401, "{path}: {}", answer.text());
    }
    assert!(svc.next_call(Duration::from_millis(300)).is_none());
}

#[test]
fn devices_set_replaces_the_whole_list() {
    covers!("F-HST-06", "F-HST-02");
    let t = TestHead::start();
    let (deck, tab) = (steamdeck(), tablet());
    let mut svc = Service::subscribed(&t.socket());
    let paired = |ml: &moonlight::Moonlight| {
        ml.https(LOOPBACK, t.https_port(), "/serverinfo")
            .tag("PairStatus")
            .unwrap()
    };
    let both = vec![
        device("0000000a", "steamdeck", &deck, json!("all")),
        device("0000000b", "tablet", &tab, json!("all")),
    ];
    assert_eq!(svc.devices(both)["ok"], true);
    svc.apps(vec![app(1001, "stream-a", Some(&deck.fingerprint))]);
    assert_eq!((paired(&deck), paired(&tab)), ("1".into(), "1".into()));

    // The steamdeck is revoked while it streams.
    svc.devices(vec![device("0000000b", "tablet", &tab, json!("all"))]);
    assert_eq!((paired(&deck), paired(&tab)), ("0".into(), "1".into()));
    let info = deck.https(LOOPBACK, t.https_port(), "/serverinfo");
    assert_eq!(info.tag("currentgame").as_deref(), Some("0"));
    for path in [
        "/applist".to_owned(),
        launch::resume_path(),
        launch::launch_path(1001),
    ] {
        assert_eq!(
            deck.https(LOOPBACK, t.https_port(), &path).status,
            401,
            "{path}"
        );
    }
    assert!(svc.next_call(Duration::from_millis(300)).is_none());

    // A list with a device that does not read changes nothing.
    let mut forged = device("0000000a", "steamdeck", &deck, json!("all"));
    forged["cert_sha256"] = json!(tab.fingerprint);
    let refused = svc.devices(vec![forged]);
    assert_eq!(refused["error"]["code"], "bad_request", "{refused}");
    let twice = svc.devices(vec![
        device("0000000b", "tablet", &tab, json!("all")),
        device("0000000c", "tablet", &tab, json!([1001])),
    ]);
    assert_eq!(twice["error"]["code"], "bad_request", "{twice}");
    let bad_apps = svc.request(
        "devices.set",
        json!({"devices": [device("0000000a", "steamdeck", &deck, json!("none"))]}),
    );
    assert_eq!(bad_apps["error"]["code"], "bad_request", "{bad_apps}");
    assert_eq!((paired(&deck), paired(&tab)), ("0".into(), "1".into()));

    // An empty list unpairs everyone.
    svc.devices(Vec::new());
    assert_eq!(paired(&tab), "0");
}

#[test]
fn head_sock_needs_hello_first_and_keeps_framing() {
    covers!("F-HST-06", "R-HST-01", "R-HST-02");
    let t = TestHead::start();

    let mut first = Service::raw(&t.socket());
    first.send_line(r#"{"id":5,"type":"subscribe"}"#);
    let answer = first.read_line(podstage_testkit::wait::LIVENESS).unwrap();
    assert_eq!(answer["error"]["code"], "bad_request", "{answer}");
    assert_eq!(answer["id"], 5);
    assert!(first.closed(podstage_testkit::wait::LIVENESS));

    let mut mismatch = Service::raw(&t.socket());
    mismatch.send_line(r#"{"id":1,"type":"hello","contract":1}"#);
    let answer = mismatch
        .read_line(podstage_testkit::wait::LIVENESS)
        .unwrap();
    assert_eq!(answer["error"]["code"], "contract_mismatch", "{answer}");
    assert_eq!(answer["contract"], 3);
    assert!(mismatch.closed(podstage_testkit::wait::LIVENESS));

    let mut svc = Service::connect(&t.socket());
    let hello = svc.request("hello", json!({"contract": 3}));
    assert_eq!(
        hello["capabilities"],
        json!({"codecs": 257, "hdr": false, "pyrowave": false, "fps_millihz": false, "own_guide": false, "sealed": false, "beside": false})
    );
    svc.send_line("no json");
    let answer = svc.read_line(podstage_testkit::wait::LIVENESS).unwrap();
    assert_eq!(
        (answer["id"].clone(), answer["error"]["code"].clone()),
        (json!(0), json!("bad_request"))
    );
    for kind in ["prepare", "head.launch", "later.message"] {
        let answer = svc.request(kind, json!({}));
        assert_eq!(
            answer["error"]["code"], "unknown_message",
            "{kind}: {answer}"
        );
    }
    let extra = svc.request("subscribe", json!({"extra": 1}));
    assert_eq!(extra["error"]["code"], "bad_request", "{extra}");
    let pending = svc.request("pair.pending", json!({}));
    assert_eq!(pending["pending"], json!([]), "{pending}");

    // The head reads up to the limit and closes: the rest of the line can
    // meet a closed socket.
    svc.send_cut_line(&"x".repeat(podstage_proto::host::MAX_LINE_BYTES + 1));
    let answer = svc.read_line(podstage_testkit::wait::LIVENESS).unwrap();
    assert_eq!(
        (answer["id"].clone(), answer["error"]["code"].clone()),
        (json!(0), json!("bad_request"))
    );
    assert!(svc.closed(podstage_testkit::wait::LIVENESS));
}

#[test]
fn calls_go_to_the_last_open_subscriber() {
    covers!("F-HST-06");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut older = Service::subscribed(&t.socket());
    older.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    older.apps(vec![app(1001, "stream-a", None)]);
    let mut newer = Service::subscribed(&t.socket());
    // A second subscribe answers the same and adds nothing.
    assert_eq!(newer.request("subscribe", json!({}))["ok"], true);

    // A calling action opens, asks and closes; the subscription stays.
    let mut action = Service::connect(&t.socket());
    assert_eq!(action.request("pair.pending", json!({}))["ok"], true);
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    drop(action);

    let answered_by = |svc: &mut Service, port: u16| {
        let launch = launch::spawn_launch(&deck, t.https_port(), 1001);
        let call = svc
            .next_call(podstage_testkit::wait::LIVENESS)
            .expect("no call");
        svc.reply(service::prepared(&call, port));
        let answer = launch.join().unwrap();
        answer.tag("sessionUrl0").unwrap()
    };
    assert!(answered_by(&mut newer, 52021).ends_with(":52021"));
    assert!(older.next_call(Duration::from_millis(200)).is_none());

    drop(newer);
    std::thread::sleep(Duration::from_millis(100));
    assert!(answered_by(&mut older, 52121).ends_with(":52121"));

    drop(older);
    std::thread::sleep(Duration::from_millis(100));
    let answer = deck.https(LOOPBACK, t.https_port(), &launch::launch_path(1001));
    assert_eq!(answer.root_status().0, "503", "{}", answer.text());
}
