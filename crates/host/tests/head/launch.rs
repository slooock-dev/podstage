//! The app list and Moonlight's launch, resume and cancel through the head:
//! only permitted apps, the call on the subscribed connection, its answer or
//! its error text back to Moonlight.

use std::net::{IpAddr, Ipv4Addr};
use std::thread;
use std::time::{Duration, Instant};

use moonshine::session::SessionKeyData;
use moonshine::session::application::ApplicationConfig;
use moonshine::session::stream::audio::AudioChannels;
use moonshine::webserver::{LaunchRequest, ResumeRequest};
use podstage_host::head::CANCEL_CLEAR_WAIT;
use podstage_proto::host::LAUNCH_ANSWER_S;
use podstage_testkit::covers;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::fixture::{Fixture, LOOPBACK, TestHead, lan_ip, steamdeck, tablet};
use super::moonlight::{Answer, Moonlight, http_raw};
use super::service::{Service, app, device, failed, prepared};

const RIKEY: &str = "00112233445566778899AABBCCDDEEFF";

pub fn launch_path(app_id: i32) -> String {
    format!(
        "/launch?uniqueid=0123456789ABCDEF&appid={app_id}&mode=1280x800x60&additionalStates=1\
         &sops=0&rikey={RIKEY}&rikeyid=12345&localAudioPlayMode=0&surroundAudioInfo=196610\
         &remoteControllersBitmap=0&gcmap=0"
    )
}

pub fn resume_path() -> String {
    format!("/resume?uniqueid=0123456789ABCDEF&rikey={RIKEY}&rikeyid=777&surroundAudioInfo=393222")
}

/// A launch on a thread: it waits for the service's answer.
pub fn spawn_launch(ml: &Moonlight, https_port: u16, app_id: i32) -> thread::JoinHandle<Answer> {
    let ml = ml.clone();
    thread::spawn(move || ml.https(LOOPBACK, https_port, &launch_path(app_id)))
}

fn spawn_https(ml: &Moonlight, ip: IpAddr, port: u16, path: String) -> thread::JoinHandle<Answer> {
    let ml = ml.clone();
    thread::spawn(move || ml.https(ip, port, &path))
}

/// A subscribed service with the steamdeck (`apps`) and the tablet (all)
/// and the sandboxes stream-a, stream-b, stream-c.
fn served(t: &TestHead, deck: &Moonlight, apps: Value) -> Service {
    let mut svc = Service::subscribed(&t.socket());
    svc.devices(vec![
        device("0000000a", "steamdeck", deck, apps),
        device("0000000b", "tablet", &tablet(), json!("all")),
    ]);
    svc.apps(vec![
        app(1001, "stream-a", None),
        app(1002, "stream-b", None),
        app(1003, "stream-c", None),
    ]);
    svc
}

fn no_call(svc: &mut Service) {
    let call = svc.next_call(Duration::from_millis(300));
    assert!(call.is_none(), "a call reached the service: {call:?}");
}

#[test]
fn applist_lists_only_permitted_apps() {
    covers!("F-HST-04");
    let t = TestHead::start();
    let deck = steamdeck();
    let _svc = served(&t, &deck, json!([1001, 1003]));

    let list = deck.https(LOOPBACK, t.https_port(), "/applist");
    assert_eq!(list.status, 200);
    assert_eq!(list.tags("AppTitle"), ["stream-a", "stream-c"]);
    assert_eq!(list.tags("ID"), ["1001", "1003"]);
    let all = tablet().https(LOOPBACK, t.https_port(), "/applist");
    assert_eq!(all.tags("AppTitle"), ["stream-a", "stream-b", "stream-c"]);

    let tile = deck.https(
        LOOPBACK,
        t.https_port(),
        "/appasset?appid=1001&AssetType=2&AssetIdx=0",
    );
    assert_eq!(tile.status, 200);
    assert!(
        tile.body.starts_with(b"\x89PNG\r\n\x1a\n"),
        "{} bytes",
        tile.body.len()
    );
    let image = image::load_from_memory(&tile.body).unwrap();
    assert_eq!((image.width(), image.height()), (600, 801));
    let forbidden = deck.https(
        LOOPBACK,
        t.https_port(),
        "/appasset?appid=1002&AssetType=2&AssetIdx=0",
    );
    assert_eq!(forbidden.status, 400);
}

#[test]
fn launch_relays_keys_and_answers_the_session_rtsp_port() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!("all"));

    let launch = spawn_launch(&deck, t.https_port(), 1002);
    let call = svc
        .next_call(podstage_testkit::wait::LIVENESS)
        .expect("no head.launch");
    assert_eq!(call["type"], "head.launch");
    assert_eq!(call["device"], json!(deck.fingerprint));
    assert_eq!(call["app_id"], 1002);
    assert_eq!(
        call["mode"],
        json!({"width": 1280, "height": 800, "fps": 60})
    );
    assert_eq!(
        call["keys"],
        json!({"key": RIKEY.to_lowercase(), "key_id": 12345})
    );
    assert_eq!(call["audio"], json!({"channels": 2, "mask": 3}));
    assert_eq!(call["hdr"], false);
    assert!(call.get("bitrate_kbps").is_none(), "{call}");
    svc.reply(prepared(&call, 52021));
    let answer = launch.join().unwrap();
    assert_eq!(answer.root_status().0, "200", "{}", answer.text());
    assert_eq!(answer.tag("gamesession").as_deref(), Some("1"));
    assert_eq!(
        answer.tag("sessionUrl0").as_deref(),
        Some("rtsp://127.0.0.1:52021")
    );
}

#[test]
fn resume_and_cancel_carry_the_device() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!("all"));
    svc.apps(vec![
        app(1001, "stream-a", None),
        app(1002, "stream-b", Some(&deck.fingerprint)),
    ]);

    let resume = spawn_https(&deck, LOOPBACK, t.https_port(), resume_path());
    let call = svc
        .next_call(podstage_testkit::wait::LIVENESS)
        .expect("no head.resume");
    assert_eq!(call["type"], "head.resume");
    assert_eq!(call["device"], json!(deck.fingerprint));
    assert_eq!(call["app_id"], 1002);
    assert_eq!(
        call["keys"],
        json!({"key": RIKEY.to_lowercase(), "key_id": 777})
    );
    assert_eq!(call["audio"], json!({"channels": 6, "mask": 63}));
    svc.reply(json!({"id": call["id"], "ok": true, "rtsp_port": 52121, "resumed": true}));
    let answer = resume.join().unwrap();
    assert_eq!(
        answer.tag("resume").as_deref(),
        Some("1"),
        "{}",
        answer.text()
    );
    assert_eq!(
        answer.tag("sessionUrl0").as_deref(),
        Some("rtsp://127.0.0.1:52121")
    );

    let cancel = spawn_https(&deck, LOOPBACK, t.https_port(), "/cancel".to_owned());
    let call = svc
        .next_call(podstage_testkit::wait::LIVENESS)
        .expect("no head.cancel");
    assert_eq!(
        call,
        json!({"id": call["id"], "type": "head.cancel", "device": deck.fingerprint})
    );
    svc.reply(json!({"id": call["id"], "ok": true}));
    // The service's next list names no stream of the deck: the answer goes.
    svc.apps(vec![
        app(1001, "stream-a", None),
        app(1002, "stream-b", None),
    ]);
    assert_eq!(cancel.join().unwrap().tag("cancel").as_deref(), Some("1"));

    // The tablet streams nothing: its resume reaches nobody.
    let other = tablet().https(LOOPBACK, t.https_port(), &resume_path());
    assert_eq!(other.root_status().0, "409", "{}", other.text());
    no_call(&mut svc);
}

/// `/cancel` answers once the app list names no stream of the device,
/// at most [`CANCEL_CLEAR_WAIT`] after the service's answer: moonlight-qt
/// reads `serverinfo` right after the answer, and a `currentgame` that
/// still names the app reads to it as an app another PC started.
#[test]
fn cancel_answers_once_currentgame_is_cleared() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!("all"));
    let streaming = |svc: &mut Service| {
        svc.apps(vec![
            app(1001, "stream-a", None),
            app(1002, "stream-b", Some(&deck.fingerprint)),
        ]);
    };
    streaming(&mut svc);
    let cancelled = |svc: &mut Service| {
        let cancel = spawn_https(&deck, LOOPBACK, t.https_port(), "/cancel".to_owned());
        let call = svc
            .next_call(podstage_testkit::wait::LIVENESS)
            .expect("no head.cancel");
        assert_eq!(call["type"], "head.cancel");
        svc.reply(json!({"id": call["id"], "ok": true}));
        cancel
    };

    let cancel = cancelled(&mut svc);
    thread::sleep(Duration::from_millis(500));
    assert!(
        !cancel.is_finished(),
        "answered while currentgame names the app"
    );
    svc.apps(vec![
        app(1001, "stream-a", None),
        app(1002, "stream-b", None),
    ]);
    let answer = cancel.join().unwrap();
    assert_eq!(
        answer.tag("cancel").as_deref(),
        Some("1"),
        "{}",
        answer.text()
    );
    let info = deck.https(LOOPBACK, t.https_port(), "/serverinfo");
    assert_eq!(
        info.tag("currentgame").as_deref(),
        Some("0"),
        "{}",
        info.text()
    );

    // A list that never clears: the answer goes after the bound.
    streaming(&mut svc);
    let begun = Instant::now();
    let cancel = cancelled(&mut svc);
    let answer = cancel.join().unwrap();
    assert_eq!(
        answer.tag("cancel").as_deref(),
        Some("1"),
        "{}",
        answer.text()
    );
    let took = begun.elapsed();
    assert!(
        took >= CANCEL_CLEAR_WAIT - Duration::from_millis(500),
        "{took:?}"
    );
    assert!(
        took < CANCEL_CLEAR_WAIT + Duration::from_secs(5),
        "{took:?}"
    );
}

#[test]
fn launch_of_a_forbidden_app_is_refused_without_a_call() {
    covers!("F-HST-05", "F-HST-04");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!([1001]));

    for app_id in [1002, 1003, 4242] {
        let answer = deck.https(LOOPBACK, t.https_port(), &launch_path(app_id));
        assert_ne!(answer.root_status().0, "200", "{app_id}: {}", answer.text());
        // The refusal names the id the client asked for.
        assert_eq!(
            answer.root_status().1.replace("&apos;", "'"),
            format!("Couldn't find application with ID {app_id}.")
        );
        assert!(answer.tag("sessionUrl0").is_none());
        no_call(&mut svc);
    }
    // It streams an app it may no longer open: no resume either.
    svc.apps(vec![app(1002, "stream-b", Some(&deck.fingerprint))]);
    let resume = deck.https(LOOPBACK, t.https_port(), &resume_path());
    assert_ne!(resume.root_status().0, "200", "{}", resume.text());
    no_call(&mut svc);
}

#[test]
fn launch_without_subscriber_answers_an_error_status() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut action = Service::connect(&t.socket());
    action.devices(vec![device("0000000a", "steamdeck", &deck, json!("all"))]);
    action.apps(vec![app(1001, "stream-a", None)]);

    let answer = deck.https(LOOPBACK, t.https_port(), &launch_path(1001));
    assert_eq!(answer.status, 200);
    assert_eq!(
        answer.root_status(),
        (
            "503".to_owned(),
            "podstage is not running on the host.".to_owned()
        )
    );
    let info = deck.https(LOOPBACK, t.https_port(), "/serverinfo");
    assert_eq!(info.tag("hostname").as_deref(), Some("podstage"));
    assert_eq!(info.tag("PairStatus").as_deref(), Some("1"));

    // A subscriber that goes away while Moonlight waits.
    let mut svc = Service::subscribed(&t.socket());
    let launch = spawn_launch(&deck, t.https_port(), 1001);
    assert!(svc.next_call(podstage_testkit::wait::LIVENESS).is_some());
    drop(svc);
    let answer = launch.join().unwrap();
    assert_eq!(answer.root_status().0, "503", "{}", answer.text());
}

#[test]
fn launch_error_text_reaches_the_status_message() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!("all"));

    let launch = spawn_launch(&deck, t.https_port(), 1001);
    let call = svc.next_call(podstage_testkit::wait::LIVENESS).unwrap();
    svc.reply(failed(
        &call,
        "launch_failed",
        409,
        "Start stream-a in podstage first.",
    ));
    let answer = launch.join().unwrap();
    assert_eq!(
        answer.root_status(),
        (
            "409".to_owned(),
            "Start stream-a in podstage first.".to_owned()
        )
    );

    let launch = spawn_launch(&deck, t.https_port(), 1001);
    let call = svc.next_call(podstage_testkit::wait::LIVENESS).unwrap();
    svc.reply(failed(
        &call,
        "in_use",
        409,
        "stream-a & stream-b are in use by tablet.",
    ));
    let answer = launch.join().unwrap();
    assert_eq!(
        answer.root_status().1,
        "stream-a &amp; stream-b are in use by tablet."
    );
}

#[test]
fn slow_launch_answer_within_120_s_is_accepted() {
    covers!("F-HST-05", "F-TKT-09");
    // Virtual time: the runtime jumps to the next timer once every task
    // waits. The service and the head talk over a real socket on it.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    let fixture = Fixture::new();
    let deck = steamdeck();
    rt.block_on(async {
        let head = podstage_host::head::Head::start(fixture.options())
            .await
            .unwrap();
        let conn = tokio::net::UnixStream::connect(fixture.socket())
            .await
            .unwrap();
        let (read, mut write) = conn.into_split();
        let mut lines = BufReader::new(read).lines();
        let devices = json!({"id": 3, "type": "devices.set", "devices": [
            device("0000000a", "steamdeck", &deck, json!("all"))]});
        let apps = json!({"id": 4, "type": "apps.set", "apps": [app(1001, "stream-a", None)]});
        for line in [
            json!({"id": 1, "type": "hello", "contract": 3}),
            json!({"id": 2, "type": "subscribe"}),
            devices,
            apps,
        ] {
            write
                .write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            let answer: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(answer["ok"], true, "{answer}");
        }

        // A client elsewhere (TEST-NET-3, as a dual-stack socket shows
        // it), then pasta's map-guest address: at the head it names no
        // host interface, so it is an ordinary client, never local.
        let elsewhere = IpAddr::from(Ipv4Addr::new(203, 0, 113, 60).to_ipv6_mapped());
        let map_guest = IpAddr::from(Ipv4Addr::new(169, 254, 1, 2));
        for (delay, accepted, peer, shown, millihz, exact) in [
            (
                LAUNCH_ANSWER_S,
                true,
                elsewhere,
                "203.0.113.60",
                59_940,
                json!(59_940),
            ),
            (121, false, map_guest, "169.254.1.2", 60_000, Value::Null),
        ] {
            let request = LaunchRequest {
                application: ApplicationConfig::default(),
                application_id: 1001,
                width: 1280,
                height: 800,
                refresh_rate: 60,
                refresh_rate_millihz: millihz,

                keys: SessionKeyData::new(vec![7; 16], 1),
                audio_channels: AudioChannels::Stereo,
                audio_channel_mask: 3,
                hdr: false,
                client: Some(deck.fingerprint.clone()),
                peer: Some(peer),
            };
            let backend = head.backend();
            let launch = tokio::spawn(async move { backend.launch(request).await });
            let call: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(call["type"], "head.launch");
            // The client's address goes on to the prepare, as plain IPv4.
            assert_eq!(call["peer"], shown);
            // A whole rate is `fps` alone.
            assert_eq!(call["mode"]["fps"], 60);
            assert_eq!(call["mode"]["fps_millihz"], exact);
            let started = tokio::time::Instant::now();
            tokio::time::sleep(Duration::from_secs(delay)).await;
            let answer = prepared(&call, 52021);
            write
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
            let result = launch.await.unwrap();
            if accepted {
                assert_eq!(result, Ok(Some(52021)), "answered after {delay} s");
            } else {
                assert!(result.is_err(), "answered after {delay} s: {result:?}");
                assert!(started.elapsed() <= Duration::from_secs(121));
            }
        }
        head.stop().await;
    });
}

/// A launch or resume whose connection shows no address is refused before
/// any call: the prepare would have no client to arm the RTSP gate for.
#[test]
fn launch_or_resume_without_the_clients_address_is_refused_before_a_call() {
    covers!("F-HST-05", "F-TKT-09");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    let fixture = Fixture::new();
    let deck = steamdeck();
    rt.block_on(async {
        let head = podstage_host::head::Head::start(fixture.options())
            .await
            .unwrap();
        let conn = tokio::net::UnixStream::connect(fixture.socket())
            .await
            .unwrap();
        let (read, mut write) = conn.into_split();
        let mut lines = BufReader::new(read).lines();
        let devices = json!({"id": 3, "type": "devices.set", "devices": [
            device("0000000a", "steamdeck", &deck, json!("all"))]});
        let apps = json!({"id": 4, "type": "apps.set", "apps": [app(1001, "stream-a", None)]});
        for line in [
            json!({"id": 1, "type": "hello", "contract": 3}),
            json!({"id": 2, "type": "subscribe"}),
            devices,
            apps,
        ] {
            write
                .write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            let answer: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(answer["ok"], true, "{answer}");
        }
        let keys = SessionKeyData::new(vec![7; 16], 1);
        let launch = LaunchRequest {
            application: ApplicationConfig::default(),
            application_id: 1001,
            width: 1280,
            height: 800,
            refresh_rate: 60,
            refresh_rate_millihz: 60_000,

            keys: keys.clone(),
            audio_channels: AudioChannels::Stereo,
            audio_channel_mask: 3,
            hdr: false,
            client: Some(deck.fingerprint.clone()),
            peer: None,
        };
        let resume = ResumeRequest {
            keys,
            audio_channels: None,
            hdr: None,
            client: Some(deck.fingerprint.clone()),
            peer: None,
        };
        let backend = head.backend();
        let refused = [backend.launch(launch).await, backend.resume(resume).await];
        for result in refused {
            let (status, text) = result.unwrap_err();
            assert_eq!(status, 400, "{text}");
            assert!(text.contains("address"), "{text}");
        }
        let call = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await;
        assert!(call.is_err(), "a call reached the service: {call:?}");
        head.stop().await;
    });
}

#[test]
fn launch_answer_names_the_host_address_of_the_connection() {
    covers!("F-HST-05", "F-TKT-09");
    // Moonlight takes the RTSP host from sessionUrl0, which carries the
    // local address of its HTTPS connection: on the host network that is
    // the host's address. A wrong one fails RTSP with no clear error.
    // A client on the host connects from loopback or the host's own
    // address, and its prepare names which (pasta hands the two in from
    // different sources): loopback, or host for a host address.
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!("all"));
    let mut addresses = vec![(LOOPBACK, "loopback")];
    addresses.extend(lan_ip().map(|ip| (ip, "host")));
    for (ip, class) in addresses {
        let launch = spawn_https(&deck, ip, t.https_port(), launch_path(1001));
        let call = svc.next_call(podstage_testkit::wait::LIVENESS).unwrap();
        assert_eq!(call["peer"], class, "{ip}");
        svc.reply(prepared(&call, 52021));
        let answer = launch.join().unwrap();
        assert_eq!(
            answer.tag("sessionUrl0"),
            Some(format!("rtsp://{ip}:52021"))
        );
    }
}

#[test]
fn malformed_or_oversized_requests_never_reach_the_service() {
    covers!("F-HST-05");
    let t = TestHead::start();
    let deck = steamdeck();
    let mut svc = served(&t, &deck, json!("all"));
    let good = launch_path(1001);
    let cases = [
        good.replace("appid=1001&", ""),
        good.replace("appid=1001", "appid=x"),
        good.replace("mode=1280x800x60", "mode=1280x800"),
        good.replace(RIKEY, "zz"),
        good.replace(RIKEY, "0011223344556677"),
        good.replace("rikeyid=12345", "rikeyid=key"),
        format!("{good}&pad={}", "a".repeat(1 << 20)),
    ];
    for path in cases {
        let answer = deck.https(LOOPBACK, t.https_port(), &path);
        assert!(
            answer.tag("sessionUrl0").is_none(),
            "{}",
            &path[..80.min(path.len())]
        );
        no_call(&mut svc);
    }
    let huge = format!(
        "GET /serverinfo?{} HTTP/1.1\r\nHost: podstage\r\n\r\n",
        "b".repeat(1 << 20)
    );
    assert_ne!(
        http_raw(LOOPBACK, t.http_port(), huge.as_bytes()).status,
        200
    );
    no_call(&mut svc);
}
