//! The listeners and the open routes: the socket and the TCP listener,
//! `hello`, `state`, the embedded files and the router's table.

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;

use hyper::body::Body as _;
use podstage_proto::Code;
use podstage_proto::api::ROUTES;
use podstage_proto::contract::check_sample;
use podstage_service::ServeOpts;
use podstage_service::routes::{self, Handler, Router};
use podstage_service::static_files::{self, FileBody};
use podstage_testkit::net::free_port;
use podstage_testkit::{World, contract, covers};
use serde_json::json;

use crate::common;
use crate::common::{Request, assert_frame_headers, local, opts, send, start, start_with};

#[test]
fn test_static_serves_manifest_names_only_with_revalidation() {
    covers!("F-API-02", "T-API-11", "R-SRV-04");
    crate::calls!("open.login", "open.static", "open.static_dir");
    let world = World::new();
    let svc = start(&world);
    let answer = send(&svc, &Request::get("/static/css/base.css"));
    assert_eq!(answer.status, 200);
    assert_eq!(
        answer.header("Content-Type"),
        Some("text/css; charset=utf-8")
    );
    assert_eq!(answer.header("Cache-Control"), Some("no-cache"));
    assert_eq!(
        answer.header("Content-Length"),
        Some(answer.body.len().to_string().as_str())
    );
    assert_eq!(answer.body, fs::read("../../web/css/base.css").unwrap());
    assert_frame_headers(&answer);
    let etag = answer.header("ETag").unwrap().to_owned();
    let again = send(
        &svc,
        &Request::get("/static/css/base.css").header("If-None-Match", &etag),
    );
    assert_eq!(again.status, 304);
    assert!(again.body.is_empty());
    assert_eq!(again.header("ETag"), Some(etag.as_str()));
    let other = send(
        &svc,
        &Request::get("/static/css/base.css").header("If-None-Match", "\"x\""),
    );
    assert_eq!(other.status, 200);
    let js = send(&svc, &Request::get("/static/js/app.mjs"));
    assert_eq!(
        js.header("Content-Type"),
        Some("text/javascript; charset=utf-8")
    );
    send(&svc, &Request::get("/static/css/none.css")).refused(404, "not_found");
    send(&svc, &Request::get("/static/Cargo.toml")).refused(404, "not_found");
    let login = send(&svc, &Request::get("/login"));
    assert_eq!(login.status, 200);
    assert_eq!(
        login.header("Content-Type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(login.body, fs::read("../../web/login.html").unwrap());
    svc.stop().unwrap();
}

#[test]
fn test_manifest_skips_symlinks() {
    covers!("T-API-11", "R-SRV-03");
    let web = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let root = web.path();
    fs::create_dir_all(root.join("css")).unwrap();
    fs::write(root.join("index.html"), "<p>").unwrap();
    fs::write(root.join("css/a.css"), "a{}").unwrap();
    fs::write(root.join("notes.txt"), "no").unwrap();
    fs::write(elsewhere.path().join("secret.css"), "b{}").unwrap();
    symlink(
        elsewhere.path().join("secret.css"),
        root.join("css/link.css"),
    )
    .unwrap();
    symlink(elsewhere.path(), root.join("js")).unwrap();
    let names: Vec<String> = static_files::walk::files(root)
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["css/a.css", "index.html"]);
}

/// Proven on the file body type, which every route that sends a file
/// answers with (`Reply::file`); no route of this version sends one from
/// disk yet.
#[test]
fn test_file_body_is_exactly_content_length() {
    covers!("R-SRV-07", "T-API-07");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.bin");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let collect = |body: FileBody| -> Result<Vec<u8>, String> {
        rt.block_on(async move {
            let mut body = std::pin::pin!(body);
            let mut out = Vec::new();
            while let Some(frame) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
                let frame = frame.map_err(|e| e.to_string())?;
                if let Ok(data) = frame.into_data() {
                    out.extend_from_slice(&data);
                }
            }
            Ok(out)
        })
    };
    // A file that grows after the length was taken sends the length only.
    fs::write(&path, vec![1u8; 200 * 1024]).unwrap();
    let body = FileBody::open(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(body.size_hint().exact(), Some(200 * 1024));
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&[2u8; 50 * 1024])
        .unwrap();
    let got = collect(body).unwrap();
    assert_eq!(got.len(), 200 * 1024);
    assert!(got.iter().all(|b| *b == 1));
    // One that shrank fails the body, which ends the connection.
    let body = FileBody::open(fs::File::open(&path).unwrap()).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(100 * 1024)
        .unwrap();
    assert!(collect(body).is_err());
}

#[test]
fn test_second_serve_refuses() {
    covers!("F-SVC-05");
    let world = World::new();
    let svc = start(&world);
    let e = podstage_service::start(world.ctx(), opts()).err().unwrap();
    assert_eq!(e.code, Code::Busy);
    let socket = world.paths().api_socket();
    assert!(e.detail.contains(&socket.display().to_string()), "{e}");
    // The first service still answers.
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    svc.stop().unwrap();
    // Once it stopped, its socket file is gone and a new one starts.
    assert!(!socket.exists());
    let svc = start(&world);
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_stale_socket_is_replaced() {
    covers!("F-SVC-05");
    let world = World::new();
    let socket = world.paths().api_socket();
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    drop(UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    let svc = start(&world);
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    let dir = fs::metadata(socket.parent().unwrap()).unwrap();
    assert_eq!(dir.permissions().mode() & 0o777, 0o700);
    let file = fs::symlink_metadata(&socket).unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    svc.stop().unwrap();
    // A file that is no socket is not removed.
    fs::write(&socket, "keep").unwrap();
    let e = podstage_service::start(world.ctx(), opts()).err().unwrap();
    assert!(e.detail.contains(&socket.display().to_string()), "{e}");
    assert_eq!(fs::read_to_string(&socket).unwrap(), "keep");
}

#[test]
fn test_a_port_in_use_refuses_the_start() {
    covers!("F-API-01");
    let world = World::new();
    world.config(common::LAN_ON);
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap();
    let e = podstage_service::start(
        world.ctx(),
        ServeOpts {
            tcp: Some(addr),
            ..ServeOpts::default()
        },
    )
    .err()
    .unwrap();
    assert_eq!(e.code, Code::PortBusy);
    assert_eq!(e.extra["port"], json!(addr.port()));
    // The refused start left no socket behind.
    drop(taken);
    let svc = start_with(&world, opts());
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    svc.stop().unwrap();
}

/// A config with LAN access off and the web UI on `port`.
fn loopback_on(port: u16) -> String {
    format!("schema = 1\n\n[web]\nlan = false\nport = {port}\n")
}

#[test]
fn test_a_rebind_to_a_busy_port_keeps_the_bind_served_before() {
    covers!("F-SVC-02");
    let world = World::new();
    let first = free_port();
    world.config(&loopback_on(first));
    let svc = start_with(&world, ServeOpts::default());
    let port = || svc.tcp_addr().map(|a| a.port());
    assert_eq!(port(), Some(first));

    // Written by hand, past the patch's probe: the port is held.
    let holder = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = holder.local_addr().unwrap().port();
    world.config(&loopback_on(busy));
    svc.shared().follow_config();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while std::time::Instant::now() < end {
        assert_eq!(port(), Some(first), "the listener left the port it served");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);

    // Any later change of the config tries the wanted port again.
    drop(holder);
    world.config(&format!(
        "{}\n[host]\nmax_sessions = 2\n",
        loopback_on(busy)
    ));
    svc.shared().follow_config();
    common::local_session::wait_for("the wanted port", || port() == Some(busy));
    assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);
    svc.stop().unwrap();
}

/// A config with LAN access on and the web UI on `port`.
fn lan_on(port: u16) -> String {
    format!("schema = 1\n\n[web]\nlan = true\nport = {port}\n")
}

/// `settings.service` over the socket: whether it reports the LAN bind.
fn service_lan(svc: &podstage_service::Running) -> bool {
    let answer = local(svc, &Request::get("/api/v1/service"));
    assert_eq!(
        answer.status,
        200,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    answer.json()["lan"].as_bool().unwrap()
}

/// Watches the listener for a second: it never names the LAN.
fn never_lan(svc: &podstage_service::Running) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while std::time::Instant::now() < end {
        assert!(!svc.shared().lan_bound(), "the LAN bind is open again");
        assert_eq!(
            svc.shared().discovery.wanted(),
            None,
            "the record is asked for"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// LAN access switched off by hand at a port another program holds on
/// loopback: the listener falls back to loopback at the port it served,
/// never to the LAN bind it served.
#[test]
fn test_a_loopback_config_at_a_busy_port_never_reopens_the_lan() {
    covers!("F-SVC-02", "F-SVC-05");
    let world = World::new();
    common::manage::programs(&world);
    let first = free_port();
    world.config(&lan_on(first));
    let svc = start_with(&world, ServeOpts::default());
    assert!(svc.shared().lan_bound());
    assert_eq!(svc.shared().discovery.wanted(), Some(first));

    let holder = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = holder.local_addr().unwrap().port();
    world.config(&loopback_on(busy));
    svc.shared().follow_config();
    common::local_session::wait_for("the loopback bind", || {
        svc.tcp_addr()
            .is_some_and(|a| a.ip().is_loopback() && a.port() == first)
    });
    never_lan(&svc);
    assert!(!service_lan(&svc));
    assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);
    drop(holder);
    svc.stop().unwrap();
}

/// A config that stops loading while the loopback port is taken: the LAN
/// bind is not opened again. The served bind names the LAN address, so a
/// program can hold the same port on loopback beside it.
#[test]
fn test_a_config_that_breaks_at_a_busy_loopback_port_keeps_the_lan_closed() {
    covers!("F-SVC-02", "F-SVC-05");
    let Some(ip) = podstage_testkit::lan_ip() else {
        return;
    };
    let world = World::new();
    common::manage::programs(&world);
    world.config(common::LAN_ON);
    let port = free_port();
    let svc = start_with(
        &world,
        ServeOpts {
            tcp: Some(std::net::SocketAddr::new(ip, port)),
            ..ServeOpts::default()
        },
    );
    assert!(svc.shared().lan_bound());
    let holder = TcpListener::bind(("127.0.0.1", port)).unwrap();

    world.config("[web\nlan = ");
    svc.shared().follow_config();
    common::local_session::wait_for("the LAN bind closed", || !svc.shared().lan_bound());
    never_lan(&svc);
    assert_eq!(
        svc.tcp_addr(),
        None,
        "only the held loopback port was allowed"
    );
    assert!(std::net::TcpStream::connect((ip, port)).is_err());
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    drop(holder);
    svc.stop().unwrap();
}

#[test]
fn test_hello_keeps_the_bootstrap_shape() {
    covers!("T-API-01", "T-STA-02");
    crate::calls!("open.client_package");
    let world = World::new();
    let svc = start(&world);
    let answer = send(&svc, &Request::get("/api/v1/hello"));
    assert_eq!(answer.status, 200);
    let hello = answer.json();
    check_sample(contract::client(), "Hello", &hello).unwrap();
    assert_eq!(hello["product"], "podstage");
    assert_eq!(hello["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(hello["api"], 2);
    assert_eq!(hello["auth"], "invite");
    assert_eq!(hello["host"], "podstage");
    assert_eq!(hello["client"], json!(null));
    assert_eq!(hello["lang"], json!(null));
    assert_eq!(hello["access_requests"], true);
    // The client package path answers without a token; none is served.
    send(&svc, &Request::get("/client/podstage.AppImage")).refused(404, "no_client_package");
    svc.stop().unwrap();
}

#[test]
fn test_hello_answers_on_an_unreadable_config() {
    covers!("T-STA-02", "F-I18-03");
    let world = World::new();
    world.config("[web\nlan = ");
    let svc = start_with(&world, opts());
    let answer = local(&svc, &Request::get("/api/v1/hello"));
    assert_eq!(answer.status, 200);
    let hello = answer.json();
    check_sample(contract::client(), "Hello", &hello).unwrap();
    assert_eq!(hello["lang"], json!(null));
    assert_eq!(hello["access_requests"], false);
    // The state names the broken config.
    local(&svc, &Request::get("/api/v1/state")).refused(500, "config_invalid");
    svc.stop().unwrap();
    // An explicit language is named.
    let world = World::new();
    world.config("schema = 1\n\n[app]\nlanguage = \"de\"\n");
    let svc = start_with(&world, opts());
    let hello = local(&svc, &Request::get("/api/v1/hello")).json();
    assert_eq!(hello["lang"], "de");
    assert_eq!(hello["host"], "podstage");
    svc.stop().unwrap();
}

#[test]
fn test_state_answers_the_contract_shape() {
    let world = World::new();
    world.config(
        "schema = 1\n\n[web]\nlan = true\n\n[host]\nmax_sessions = 2\n\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 48100\nresolution = \"1280x800@60\"\n",
    );
    let svc = start_with(&world, opts());
    let answer = local(&svc, &Request::get("/api/v1/state"));
    assert_eq!(answer.status, 200, "{answer:?}");
    let state = answer.json();
    check_sample(contract::client(), "State", &state).unwrap();
    assert_eq!(state["sessions"], json!([]));
    assert_eq!(state["jobs"], json!([]));
    assert_eq!(state["limits"], json!({"max_sessions": 2, "running": 0}));
    assert_eq!(
        state["host"],
        json!({"name": "podstage", "load": null, "up": false, "port": 47989,
            "mouse_keyboard": true, "fps_millihz": true,
            "library": true, "own_guide": true, "sealed": true, "beside": true,
            "steam_orders": true, "hdr": false, "stream_game": true})
    );
    assert_eq!(state["sandboxes"][0]["name"], "stream-a");
    // The gates hold: this sandbox was never set up.
    assert_eq!(state["sandboxes"][0]["status"], "blocked");
    assert!(
        state["sandboxes"][0]["blockers"]
            .to_string()
            .contains("not_set_up")
    );
    assert_eq!(state["sandboxes"][0]["resolution"], "1280x800@60");
    assert_eq!(state["sandboxes"].as_array().unwrap().len(), 1);
    svc.stop().unwrap();
}

fn noop(_: &podstage_service::Shared, _: routes::Req) -> routes::Answer {
    Err(routes::Refusal::new(Code::Internal, "unused"))
}

/// Refused at start: two handlers for one route, a handler for no route,
/// a route without a handler, and two routes of one method that one path
/// matches with as many literal segments. Of two with different counts
/// the one with more literals answers. The service's own table builds,
/// so every contract route has a handler.
#[test]
fn test_one_route_per_method_and_pattern() {
    covers!("T-API-24");
    let h: Handler = noop;
    let hello = *ROUTES.iter().find(|r| r.id == "open.hello").unwrap();
    assert!(Router::build(&[hello], &[("open.hello", h)]).is_ok());
    let e = Router::build(&[hello], &[]).err().unwrap();
    assert!(e.detail.contains("open.hello has no handler"), "{e}");
    let e = Router::build(ROUTES, &[("open.hello", h), ("open.hello", h)])
        .err()
        .unwrap();
    assert!(e.detail.contains("open.hello"), "{e}");
    let e = Router::build(ROUTES, &[("open.nothing", h)]).err().unwrap();
    assert!(e.detail.contains("open.nothing"), "{e}");
    let mut twice = ROUTES.to_vec();
    let mut copy = twice[0];
    copy.id = "open.hello_again";
    twice.push(copy);
    let e = Router::build(&twice, &[]).err().unwrap();
    assert!(e.detail.contains("/api/v1/hello"), "{e}");
    // Overlapping patterns with equal literal counts.
    let base = *ROUTES.iter().find(|r| r.id == "jobs.get").unwrap();
    let mut a = base;
    a.id = "test.a";
    a.path = "/api/v1/{x}/b";
    let mut b = base;
    b.id = "test.b";
    b.path = "/api/v1/a/{y}";
    let e = Router::build(&[a, b], &[]).err().unwrap();
    assert!(
        e.detail.contains("test.a") && e.detail.contains("test.b"),
        "{e}"
    );
    // Other methods, or more literals on one side, do not clash.
    let mut post = b;
    post.method = podstage_proto::api::Method::Post;
    assert!(Router::build(&[a, post], &[("test.a", h), ("test.b", h)]).is_ok());
    let mut c = base;
    c.id = "test.c";
    c.path = "/api/v1/a/b";
    assert!(Router::build(&[a, c], &[("test.a", h), ("test.c", h)]).is_ok());
    // The service's own table builds.
    assert!(routes::table().is_ok());
}
