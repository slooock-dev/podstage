//! The settings routes: settings, hint, service status and the AppImage
//! place. Quit is `routes_quit.rs`.

mod common;

use std::fs;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use common::jobs::{held, spec, wait_done};
use common::manage::{CONFIG, Device, job_of, patch_local, programs, sample, serve, serve_with};
use common::{Request, local, opts, send};
use podstage_core::auth::requests;
use podstage_core::sys::{Port, Proto};
use podstage_proto::Code;
use podstage_proto::api::{JobState, ROUTES};
use podstage_service::ServeOpts;
use podstage_service::local::open_url;
use podstage_service::routes;
use podstage_testkit::{World, covers, wait};
use serde_json::{Value, json};

const SETTINGS: &str = "/api/v1/settings";

#[test]
fn test_every_setup_and_settings_route_has_a_handler() {
    let handlers = routes::handlers().unwrap();
    for route in ROUTES {
        if route.id.starts_with("setup.") || route.id.starts_with("settings.") {
            assert!(
                handlers.iter().any(|(id, _)| *id == route.id),
                "{}",
                route.id
            );
        }
    }
}

#[test]
fn test_caller_classes_of_the_settings_routes() {
    covers!("F-API-07");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    for (method, path) in [
        ("GET", SETTINGS),
        ("PATCH", SETTINGS),
        ("POST", "/api/v1/hint/dismiss"),
        ("GET", "/api/v1/service"),
    ] {
        let mut req = Request::new(method, path);
        if method != "GET" {
            req = req.header("Content-Type", "application/json").body(b"{}");
        }
        send(&svc, &req).refused(401, "unauthorized");
    }
    for path in ["/api/v1/service/quit", "/api/v1/appimage/place"] {
        device.post(path, "{}").refused(403, "local_only");
    }
}

#[test]
fn test_settings_are_read_and_patched() {
    covers!("R-SET-11");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let before = sample(&device.get(SETTINGS), "Settings");
    assert_eq!(before["web"]["lan"], json!(true));
    assert_eq!(before["app"]["language"], "auto");
    assert!(before["sandbox_root"].as_str().unwrap().ends_with("homes"));
    let after = sample(
        &device.patch(
            SETTINGS,
            r#"{"host":{"name":"podstage","max_sessions":2,"same_account":true},
                "app":{"language":"de","tray_load":"off"}}"#,
        ),
        "Settings",
    );
    assert_eq!(after["host"]["max_sessions"], 2);
    assert_eq!(after["host"]["same_account"], true);
    assert_eq!(after["app"]["language"], "de");
    assert_eq!(after["app"]["tray_load"], "off");
    // The game folders are host paths: the local caller sets them.
    let after = sample(
        &patch_local(&svc, r#"{"app":{"game_dirs":["~/Games","~/Games"]}}"#),
        "Settings",
    );
    assert_eq!(after["app"]["game_dirs"], json!(["~/Games"]));
    assert_eq!(
        device.get(SETTINGS).json()["app"]["game_dirs"],
        json!(["~/Games"])
    );
    assert_eq!(
        sample(&local(&svc, &Request::get(SETTINGS)), "Settings"),
        after
    );
}

#[test]
fn test_settings_patch_refusals() {
    covers!("R-SET-11", "T-API-21", "F-API-07", "F-DEV-07");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let limit = sample(&device.get(SETTINGS), "Settings")["host"]["max_sessions"].clone();
    let answer = device.patch(SETTINGS, r#"{"app":{"language":"fr"}}"#);
    answer.refused(400, "invalid");
    assert!(answer.json()["error"]["fields"]["app.language"].is_string());
    device
        .patch(SETTINGS, r#"{"host":{"port_base":80}}"#)
        .refused(400, "invalid");
    for body in [
        r#"{"web":{"lan":false}}"#,
        r#"{"app":{"login_start":"tray"}}"#,
        r#"{"app":{"menu_entry":true},"host":{"max_sessions":7}}"#,
        r#"{"app":{"game_dirs":["~"]},"host":{"max_sessions":7}}"#,
        r#"{"app":{"game_dirs":[]}}"#,
    ] {
        device.patch(SETTINGS, body).refused(403, "local_only");
    }
    let now = sample(&device.get(SETTINGS), "Settings");
    assert_eq!(now["host"]["max_sessions"], limit);
    device
        .patch(SETTINGS, r#"{"nope":1}"#)
        .refused(400, "bad_json");
}

#[test]
fn test_settings_patch_is_busy_while_the_auth_store_is_held() {
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let _held = requests::hold(&world.ctx()).unwrap();
    patch_local(&svc, r#"{"web":{"access_requests":true}}"#).refused(409, "busy");
}

#[test]
fn test_settings_patch_says_unit_failed() {
    covers!("R-SET-11");
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "enable"])
        .ran(1, "", "nope");
    world
        .run()
        .on("systemctl", ["--user", "disable"])
        .ran(1, "", "nope");
    programs(&world);
    let svc = serve(&world);
    patch_local(&svc, r#"{"web":{"lan":false}}"#).refused(500, "unit_failed");
}

fn until(what: &str, done: impl FnMut() -> bool) {
    wait::until(what, done);
}

#[test]
fn test_lan_switch_opens_and_closes_the_listener() {
    covers!("R-SET-11", "F-SVC-02");
    crate::calls!("settings.patch", "settings.service");
    let world = World::new();
    programs(&world);
    let serve_opts = ServeOpts {
        tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
        ..opts()
    };
    let svc = serve_with(
        &world,
        "schema = 1\n\n[web]\nlan = false\n",
        None,
        serve_opts,
    );
    let ip = |svc: &podstage_service::Running| -> Option<IpAddr> { svc.tcp_addr().map(|a| a.ip()) };
    assert!(ip(&svc).unwrap().is_loopback());
    let status = sample(
        &local(&svc, &Request::get("/api/v1/service")),
        "ServiceStatus",
    );
    assert_eq!(status["lan"], false);
    assert_eq!(status["addresses"], json!([]));

    sample(&patch_local(&svc, r#"{"web":{"lan":true}}"#), "Settings");
    until("the LAN listener", || {
        ip(&svc).is_some_and(|a| a.is_unspecified())
    });
    let enabled = |verb: &str| {
        world
            .run()
            .calls()
            .iter()
            .any(|c| c.program == "systemctl" && c.args.iter().any(|a| a == verb))
    };
    assert!(enabled("enable"));
    let status = sample(
        &local(&svc, &Request::get("/api/v1/service")),
        "ServiceStatus",
    );
    assert_eq!(status["lan"], true);
    assert_eq!(status["port"], json!(svc.tcp_addr().unwrap().port()));
    assert_eq!(status["unit_installed"], true);

    sample(&patch_local(&svc, r#"{"web":{"lan":false}}"#), "Settings");
    until("the loopback listener", || {
        ip(&svc).is_some_and(|a| a.is_loopback())
    });
    assert!(enabled("disable"));
}

/// A port no program holds now, outside every port block of [`CONFIG`].
fn free_port() -> u16 {
    loop {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        if !(47_900..48_300).contains(&port) {
            return port;
        }
    }
}

#[test]
fn test_a_port_change_moves_the_listener_and_a_busy_port_keeps_it() {
    covers!("R-SET-11", "F-SVC-02");
    let world = World::new();
    programs(&world);
    let first = free_port();
    let config = format!(
        "schema = 1\n\n[web]\nlan = false\nport = {first}\n\n\
         [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n"
    );
    // No bind of the options: the config's port is the one served.
    let svc = serve_with(&world, &config, None, ServeOpts::default());
    let port = |svc: &podstage_service::Running| svc.tcp_addr().map(|a| a.port());
    assert_eq!(port(&svc), Some(first));

    let second = free_port();
    let moved = patch_local(&svc, &format!(r#"{{"web":{{"port":{second}}}}}"#));
    assert_eq!(sample(&moved, "Settings")["web"]["port"], second);
    until("the listener on the new port", || {
        port(&svc) == Some(second)
    });
    assert!(
        TcpStream::connect(("127.0.0.1", first)).is_err(),
        "the old port serves"
    );
    assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);

    // A port another program holds: refused, nothing written, the web UI
    // stays where it is. Held in the process table the probe asks.
    let busy = free_port();
    let held = Port {
        proto: Proto::Tcp,
        port: busy,
    };
    world.procs().hold_port(held);
    let refused = patch_local(&svc, &format!(r#"{{"web":{{"port":{busy}}}}}"#));
    refused.refused(409, "port_busy");
    assert_eq!(refused.json()["error"]["port"], busy);
    assert_eq!(refused.json()["error"]["proto"], "tcp");
    let now = sample(&local(&svc, &Request::get(SETTINGS)), "Settings");
    assert_eq!(now["web"]["port"], second);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(port(&svc), Some(second));
    assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);
    assert!(open_url(svc.shared(), None).is_ok());
    world.procs().release_port(held);
}

/// With the config's port and the served one apart (a hand edit to a
/// held port left the listener where it was), a patch back to the served
/// port is no port in use: the service holds it itself.
#[test]
fn test_a_patch_back_to_the_served_port_is_answered() {
    covers!("R-SET-11", "F-SVC-02");
    let world = World::new();
    programs(&world);
    let served = free_port();
    let config = |port: u16| {
        format!(
            "schema = 1\n\n[web]\nlan = false\nport = {port}\n\n\
             [[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n"
        )
    };
    let svc = serve_with(&world, &config(served), None, ServeOpts::default());
    let holder = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = holder.local_addr().unwrap().port();
    world.config(&config(busy));
    svc.shared().follow_config();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(svc.tcp_addr().map(|a| a.port()), Some(served));

    // The service holds the port it serves, and the probe's table says so:
    // only the served-port exception answers this patch.
    let own = Port {
        proto: Proto::Tcp,
        port: served,
    };
    world.procs().hold_port(own);
    let back = patch_local(&svc, &format!(r#"{{"web":{{"port":{served}}}}}"#));
    assert_eq!(sample(&back, "Settings")["web"]["port"], served);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(svc.tcp_addr().map(|a| a.port()), Some(served));
    assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);
    world.procs().release_port(own);
    drop(holder);
}

#[test]
fn test_the_service_status_reads_the_unit() {
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "is-active"])
        .no_answer();
    world
        .run()
        .on("systemctl", ["--user", "is-enabled"])
        .ran(1, "disabled\n", "");
    world
        .run()
        .on("ip", [""; 0])
        .ok("2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let status = sample(&device.get("/api/v1/service"), "ServiceStatus");
    assert_eq!(status["unit_installed"], false);
    assert_eq!(status["unit_enabled"], false);
    assert_eq!(status["unit_active"], Value::Null);
    assert_eq!(status["lan"], true);
    assert_eq!(status["addresses"], json!(["192.168.1.50"]));
    assert_eq!(status["discovery"], false);
}

#[test]
fn test_the_hint_is_dismissed() {
    crate::calls!("settings.hint_dismiss");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    sample(&device.post("/api/v1/hint/dismiss", "{}"), "Empty");
    assert!(world.paths().state_dir().join("hints.json").is_file());
    device
        .post("/api/v1/hint/dismiss", r#"{"x":1}"#)
        .refused(400, "bad_json");
}

const PLACE: &str = "/api/v1/appimage/place";

#[test]
fn test_appimage_place_refuses_without_an_appimage() {
    covers!("F-SET-08");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    local(&svc, &Request::post(PLACE, "{}")).refused(404, "not_found");
}

#[test]
fn test_appimage_place_is_a_job_in_the_maintenance_lane() {
    covers!("F-SET-08");
    let world = World::new();
    programs(&world);
    let svc = serve_with(&world, CONFIG, Some("Downloads/podstage.AppImage"), opts());
    let (id, release) = held(svc.jobs(), spec("setup.fix_all", None));
    let busy = local(&svc, &Request::post(PLACE, "{}"));
    busy.refused(409, "busy");
    assert_eq!(busy.json()["error"]["job"], json!(id));
    drop(release);
    wait_done(svc.jobs(), &id);
    let job = job_of(&local(&svc, &Request::post(PLACE, "{}")));
    let done = wait_done(svc.jobs(), &job);
    assert_eq!(done.state, JobState::Done, "{done:?}");
    assert_eq!(done.lane, "maintenance");
    let target = world
        .paths()
        .home
        .unwrap()
        .join("Applications/podstage.AppImage");
    assert_eq!(fs::read(target).unwrap(), b"appimage");
}

#[test]
fn test_appimage_place_refusals_of_the_file() {
    covers!("F-SET-08");
    let world = World::new();
    programs(&world);
    let placed = Some("home/Applications/podstage.AppImage");
    let svc = serve_with(&world, CONFIG, placed, opts());
    local(&svc, &Request::post(PLACE, "{}")).refused(409, "nothing_to_fix");
    svc.stop().unwrap();

    let world = World::new();
    programs(&world);
    let dir = world.root().join("home/Applications");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("podstage.AppImage"), "another").unwrap();
    let svc = serve_with(&world, CONFIG, Some("Downloads/podstage.AppImage"), opts());
    let job = job_of(&local(&svc, &Request::post(PLACE, "{}")));
    let done = wait_done(svc.jobs(), &job);
    assert_eq!(done.state, JobState::Failed);
    assert_eq!(done.code, Some(Code::TargetExists), "{done:?}");
}

#[test]
fn test_appimage_place_fails_the_job_when_the_file_cannot_be_put() {
    covers!("F-SET-08");
    let world = World::new();
    programs(&world);
    // ~/Applications is a file: nothing can be put into it.
    fs::create_dir_all(world.root().join("home")).unwrap();
    fs::write(world.root().join("home/Applications"), "file").unwrap();
    let svc = serve_with(&world, CONFIG, Some("Downloads/podstage.AppImage"), opts());
    let job = job_of(&local(&svc, &Request::post(PLACE, "{}")));
    let done = wait_done(svc.jobs(), &job);
    assert_eq!(done.code, Some(Code::MoveFailed), "{done:?}");
}

/// A code no core path produces is not listed: the prune never asks about
/// the older version's session, and the place's start never looks at the
/// target.
#[test]
fn test_no_route_lists_a_code_it_cannot_answer() {
    let route = |id: &str| *ROUTES.iter().find(|r| r.id == id).unwrap();
    let prune = route("setup.image_prune");
    assert!(!prune.codes.contains(&Code::OtherSession));
    assert!(!prune.job_codes.contains(&Code::OtherSession));
    let place = route("settings.appimage_place");
    assert!(!place.codes.contains(&Code::TargetExists));
    assert!(place.job_codes.contains(&Code::TargetExists));
}
