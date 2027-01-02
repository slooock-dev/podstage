//! The stream ticket, native and for the stream page, Moonlight's connect
//! facts and the streamed login over the service (0.11 design 6.14,
//! 6.16).

use std::net::Ipv4Addr;
use std::sync::atomic::Ordering;

use podstage_core::session::Kind;
use podstage_proto::Sid;
use podstage_proto::api::JobState;
use podstage_proto::host::{CONTRACT, Peer};
use podstage_service::static_files::Files;
use podstage_testkit::fake_streamer::{BROWSER_CERT_HASH, BROWSER_TOKEN, Options, Streamer};
use podstage_testkit::{contract, covers, logs};
use serde_json::{Value, json};

use super::scene::{Scene, bare, scene};
use super::{job_id, post, sample, serve};
use crate::common::jobs::wait_done;
use crate::common::{Request, local, opts, send, token};

const IP_ADDR: [&str; 6] = ["-4", "-o", "addr", "show", "scope", "global"];

/// The streamer, every init and the service run as this process: the
/// peer each link reads is the container's.
fn proven(s: &Scene) {
    let me = std::process::id();
    s.init_pid.store(me, Ordering::SeqCst);
    s.procs.add_complete(me, "fake-streamer");
}

fn stream_body(name: &str) -> Value {
    json!({
        "sandbox": name,
        "kind": "native",
        "mode": {"width": 1280, "height": 800, "fps": 60},
    })
}

#[test]
fn test_ticket_route_answers_at_once_and_logs_no_key() {
    covers!("F-TKT-01", "F-TKT-03", "F-TKT-04", "F-TKT-06", "F-TKT-09");
    crate::calls!("play.stream");
    logs::capture();
    let s = scene(18000);
    proven(&s);
    s.runs();
    s.start("stream-a").unwrap();
    let svc = serve(&s);
    let deck = token(&s.w);
    let tablet = token(&s.w);
    let ask = |name: &str, bearer: &str| {
        send(
            &svc,
            &post("/api/v1/session/stream", stream_body(name)).bearer(bearer),
        )
    };
    // A session that does not run.
    ask("stream-b", &deck).refused(409, "not_running");
    // 200 with the ticket itself: no job holds it for jobs.get.
    let answer = ask("stream-a", &deck);
    let ticket = sample(&answer, "NativeTicket");
    let tcp = svc.tcp_addr().unwrap().ip().to_canonical().to_string();
    assert_eq!(ticket["address"], json!(tcp));
    assert_eq!(ticket["sandbox"], "stream-a");
    assert!(svc.jobs().running().is_empty());
    let key = ticket["keys"]["key"].as_str().unwrap().to_owned();
    // The test's TCP client is on this host (loopback): its handshake is
    // taken from loopback and the session's addresses, never from the
    // map-guest address a LAN host can hold.
    let peer = |n: usize| s.streamers.lock().unwrap()[n].prepares()[0].peer;
    assert!(svc.tcp_addr().unwrap().ip().is_loopback());
    assert_eq!(peer(0), Peer::Loopback);
    // Another device and the host itself: busy, the holder's name as
    // data; no key in the refusal.
    let socket = || {
        local(
            &svc,
            &post("/api/v1/session/stream", stream_body("stream-a")),
        )
    };
    for other in [ask("stream-a", &tablet), socket()] {
        other.refused(409, "busy");
        let error = other.json()["error"].clone();
        assert_eq!(error["in_use_by"], "steamdeck", "{error}");
        assert!(!error.to_string().contains(&key));
    }
    // On the socket: the host's own address.
    s.start("stream-b").unwrap();
    let mine = sample(
        &local(
            &svc,
            &post("/api/v1/session/stream", stream_body("stream-b")),
        ),
        "NativeTicket",
    );
    assert_eq!(mine["address"], "127.0.0.1");
    assert_ne!(mine["keys"]["key"], ticket["keys"]["key"]);
    // The unix socket is the loopback class too.
    assert_eq!(peer(1), Peer::Loopback);
    // A streamer that names the address pasta copied, which the host still
    // holds: the host's own ticket names it, and its handshake comes from
    // the map-guest address.
    s.w.run()
        .on("ip", IP_ADDR)
        .ok("2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n");
    let share = s.ctx.paths.share_dir(&Sid::parse("stream-b").unwrap());
    {
        let mut streamers = s.streamers.lock().unwrap();
        drop(streamers.remove(1));
        let opts = Options {
            addresses: vec![Ipv4Addr::new(192, 168, 1, 50)],
            ..Options::new(&share, CONTRACT)
        };
        streamers.insert(1, Streamer::start(opts));
    }
    let routed = sample(
        &local(
            &svc,
            &post("/api/v1/session/stream", stream_body("stream-b")),
        ),
        "NativeTicket",
    );
    assert_eq!(routed["address"], "192.168.1.50");
    assert_eq!(peer(1), Peer::Host);
    // A page on the host keeps the address and class its request came by:
    // the session's own address is for native tickets only.
    let mut local_page = stream_body("stream-b");
    local_page["kind"] = json!("browser");
    let answer = local(&svc, &post("/api/v1/session/stream", local_page));
    sample(&answer, "BrowserTicket");
    let sent = s.streamers.lock().unwrap()[1].browsers();
    assert_eq!(sent[0].peer, Peer::Loopback);
    assert_eq!(sent[0].host.to_string(), "127.0.0.1");
    // The browser kind: the streamer's ticket for the page, for the
    // device that holds the session; another device is busy.
    let mut browser = stream_body("stream-a");
    browser["kind"] = json!("browser");
    let page = |bearer: &str| {
        send(
            &svc,
            &post("/api/v1/session/stream", browser.clone()).bearer(bearer),
        )
    };
    let answer = page(&deck);
    let ticket = sample(&answer, "BrowserTicket");
    assert_eq!(
        (ticket["token"].as_str(), ticket["cert_hash"].as_str()),
        (Some(BROWSER_TOKEN), Some(BROWSER_CERT_HASH))
    );
    let url = ticket["url"].as_str().unwrap();
    assert!(url.starts_with(&format!("https://{tcp}:")), "{url}");
    let other = page(&tablet);
    other.refused(409, "busy");
    assert_eq!(other.json()["error"]["in_use_by"], "steamdeck");
    let unknown = json!({"sandbox": "stream-a", "kind": "native", "mode": {}, "x": 1});
    send(&svc, &post("/api/v1/session/stream", unknown).bearer(&deck)).refused(400, "bad_json");
    svc.stop().unwrap();
    for line in logs::lines() {
        assert!(!line.contains(&key), "a key in the log: {line}");
        assert!(!line.contains(BROWSER_TOKEN), "a token in the log: {line}");
    }
}

/// The stream page needs a secure context (WebTransport, WebCodecs) that
/// the web UI's plain http is not: the Android app holds a copy, a browser
/// gets it over https (`stream_tls`). A copy served here could open no
/// stream, silently but for the page's own error.
#[test]
fn test_the_web_uis_http_serves_no_stream_page() {
    covers!("F-BRS-06");
    let s = scene(18300);
    let svc = serve(&s);
    for path in [
        "/play.html",
        "/static/play.html",
        "/static/js/stream.mjs",
        "/stream",
        "/play.js",
        "/opener.js",
        "/static/play.js",
    ] {
        let answer = send(&svc, &Request::get(path));
        assert_eq!(answer.status, 404, "{path}");
    }
    let files = Files::embedded();
    for name in files.names() {
        let text = String::from_utf8_lossy(files.get(name).unwrap().bytes);
        assert!(!text.contains("new WebTransport"), "{name} opens a stream");
    }
    svc.stop().unwrap();
}

#[test]
fn test_connect_route_names_the_arrival_address_first() {
    covers!("F-BKD-03");
    crate::calls!("play.connect");
    let s = scene(18600);
    // Nothing paired and LAN access off: no address leads to the head.
    let svc = podstage_service::start(s.ctx.clone(), opts()).unwrap();
    let closed = local(
        &svc,
        &post("/api/v1/session/connect", json!({"sandbox": "stream-a"})),
    );
    assert_eq!(sample(&closed, "ConnectInfo")["addresses"], json!([]));
    svc.stop().unwrap();
    s.w.run()
        .on("ip", IP_ADDR)
        .ok("2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n");
    let svc = serve(&s);
    let deck = token(&s.w);
    let body = json!({"sandbox": "stream-a"});
    let answer = send(
        &svc,
        &post("/api/v1/session/connect", body.clone()).bearer(&deck),
    );
    let info = sample(&answer, "ConnectInfo");
    let tcp = svc.tcp_addr().unwrap().ip().to_canonical();
    let mut want = Vec::new();
    if !tcp.is_loopback() {
        want.push(tcp.to_string());
    }
    if !want.contains(&"192.168.1.50".to_owned()) {
        want.push("192.168.1.50".to_owned());
    }
    assert_eq!(info["addresses"], json!(want));
    assert_eq!(info["name"], "podstage");
    assert_eq!(info["port"], 47989);
    assert_eq!(info["app"], "stream-a");
    // On the socket: the LAN's addresses.
    let info = sample(
        &local(&svc, &post("/api/v1/session/connect", body)),
        "ConnectInfo",
    );
    assert_eq!(info["addresses"], json!(["192.168.1.50"]));
    local(
        &svc,
        &post("/api/v1/session/connect", json!({"sandbox": "stream-c"})),
    )
    .refused(404, "not_found");
    svc.stop().unwrap();
}

#[test]
fn test_login_and_finish_login_run_as_jobs() {
    covers!("F-SES-02", "F-SES-03");
    crate::calls!("play.login", "play.finish_login");
    let s = bare(19200);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    s.config("steam = true", "");
    proven(&s);
    s.runs();
    let svc = serve(&s);
    let call = |path: &str, body: Value| local(&svc, &post(path, body));
    // No login session runs: refused before a job.
    call(
        "/api/v1/session/finish-login",
        json!({"sandbox": "stream-a"}),
    )
    .refused(409, "not_running");
    let id = job_id(&call(
        "/api/v1/session/login",
        json!({"sandbox": "stream-a"}),
    ));
    let job = wait_done(svc.jobs(), &id);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    let started = Value::Object(job.result.unwrap());
    podstage_proto::contract::check_sample(contract::client(), "Started", &started).unwrap();
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.kind, Kind::Login);
    // The checked login makes way for the regular session.
    let since = started["since"].clone();
    let body = json!({"sandbox": "stream-a", "since": since});
    let id = job_id(&call("/api/v1/session/finish-login", body.clone()));
    let job = wait_done(svc.jobs(), &id);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    assert_eq!(s.record("stream-a").unwrap().kind, Kind::Play);
    // Done once: the same finish meets no login session.
    call("/api/v1/session/finish-login", body).refused(409, "not_running");
    svc.stop().unwrap();
}
