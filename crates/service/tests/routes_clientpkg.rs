//! The client package routes and the install script, over TCP.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use podstage_testkit::{World, covers, logs, wait};
use serde_json::Value;

use crate::common;
use crate::common::invites::{assert_never_logged, invite_code, pair, sample};
use crate::common::tls::tls;
use crate::common::{Answer, LAN_ON, Request, send, start};

/// A checkout's built package below `root`, served because the service's
/// executable lies in that checkout's `target` folder.
fn package(world: &World) -> PathBuf {
    let checkout = world.root().join("checkout");
    fs::create_dir_all(checkout.join("dist")).unwrap();
    fs::write(checkout.join("Cargo.toml"), "[workspace]\n").unwrap();
    let name = format!("podstage-{}-x86_64.AppImage", env!("CARGO_PKG_VERSION"));
    let file = checkout.join("dist").join(name);
    fs::write(&file, b"the package").unwrap();
    file
}

/// A service on `world` whose executable lies in the checkout of [`package`].
fn start_in_checkout(world: &World) -> podstage_service::Running {
    world.config(LAN_ON);
    let mut ctx = world.ctx();
    ctx.paths.exe = Some(world.root().join("checkout/target/release/podstage"));
    world.run().podman();
    podstage_service::start(ctx, common::opts()).expect("start the service")
}

fn disposition(answer: &Answer) -> &str {
    answer.header("Content-Disposition").expect("a disposition")
}

#[test]
fn test_download_route_takes_no_path_from_the_request() {
    covers!("T-CLK-01", "F-UPD-01", "F-PKG-04");
    crate::calls!(
        "open.client_package",
        "open.client_download",
        "open.client",
        "open.hello"
    );
    let world = World::new();
    let file = package(&world);
    fs::write(world.root().join("secret"), b"secret").unwrap();
    let svc = start_in_checkout(&world);
    for target in [
        "/client/podstage.AppImage",
        "/client/podstage-client.AppImage",
        "/client",
        "/client/podstage.AppImage?path=../secret&file=/etc/passwd",
    ] {
        let answer = send(&svc, &Request::get(target));
        assert_eq!(answer.status, 200, "{target}: {answer:?}");
        assert_eq!(answer.body, b"the package", "{target}");
        assert_eq!(
            disposition(&answer),
            "attachment; filename=\"podstage-client.AppImage\""
        );
        assert_eq!(answer.header("Content-Length"), Some("11"));
    }
    // The one path the client fetches it from answers over TLS as well.
    let secure = tls(
        svc.tcp_addr().unwrap(),
        &Request::get("/client/podstage.AppImage"),
    );
    assert_eq!((secure.status, &*secure.body), (200, &b"the package"[..]));
    for target in [
        "/client/../secret",
        "/client/%2e%2e%2fsecret",
        "/client/secret",
        "/client/podstage.AppImage/../../secret",
    ] {
        let answer = send(&svc, &Request::get(target));
        assert_ne!(answer.body, b"secret", "{target}");
        assert_eq!(answer.status, 404, "{target}: {answer:?}");
    }
    // hello names the package the routes serve.
    let hello = sample(&send(&svc, &Request::get("/api/v1/hello")), "Hello");
    assert_eq!(hello["client"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(hello["client"]["size"], 11);
    assert_eq!(hello["client"]["sha256"].as_str().unwrap().len(), 64);
    fs::remove_file(file).unwrap();
    send(&svc, &Request::get("/client")).refused(404, "no_client_package");
    let hello = send(&svc, &Request::get("/api/v1/hello"));
    assert_eq!(hello.json()["client"], Value::Null);
    svc.stop().unwrap();
}

#[test]
fn test_invite_client_download_without_a_package_keeps_the_invite() {
    covers!("T-API-12", "F-UPD-01");
    crate::calls!("open.invite_client", "auth.pair");
    let world = World::new();
    let svc = start(&world);
    let code = invite_code(&svc);
    let wrong = if code == "AAAAAA" { "BBBBBB" } else { "AAAAAA" };
    for _ in 0..7 {
        send(&svc, &Request::get(&format!("/i/{wrong}/client"))).refused(404, "no_client_package");
    }
    sample(&pair(&svc, &code, "steamdeck"), "Token");
    svc.stop().unwrap();
}

#[test]
fn test_invite_client_is_named_after_host_port_and_code() {
    covers!("F-PKG-04", "T-AUT-08");
    crate::calls!("open.invite_client");
    logs::capture();
    let world = World::new();
    package(&world);
    let svc = start_in_checkout(&world);
    let code = invite_code(&svc);
    let port = svc.tcp_addr().unwrap().port();
    let lower = code.to_lowercase();
    let answer = send(&svc, &Request::get(&format!("/i/{lower}/client")));
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.body, b"the package");
    assert_eq!(answer.header("Cache-Control"), Some("no-store"));
    assert_eq!(
        disposition(&answer),
        format!("attachment; filename=\"podstage-client_localhost_{port}_{code}.AppImage\"")
    );
    // The download spends nothing; a guess does.
    let wrong = if code == "AAAAAA" { "BBBBBB" } else { "AAAAAA" };
    for _ in 0..5 {
        send(&svc, &Request::get(&format!("/i/{wrong}/client"))).refused(404, "not_found");
    }
    send(&svc, &Request::get(&format!("/i/{code}/client"))).refused(404, "not_found");
    assert_never_logged(&[&code]);
    svc.stop().unwrap();
}

#[test]
fn test_install_script_guesses_spend_the_invites_tries() {
    covers!("T-AUT-08", "R-SRV-05");
    crate::calls!("open.install_script", "auth.pair");
    logs::capture();
    let world = World::new();
    package(&world);
    let svc = start_in_checkout(&world);
    let code = invite_code(&svc);
    let port = svc.tcp_addr().unwrap().port();
    let script = |target: String| send(&svc, &Request::get(&target));
    // The live code in lower case, with the port filled in.
    let answer = script(format!("/i/{}/install.sh", code.to_lowercase()));
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("Cache-Control"), Some("no-store"));
    assert_eq!(
        answer.header("Content-Type"),
        Some("text/x-shellscript; charset=utf-8")
    );
    let text = String::from_utf8(answer.body).unwrap();
    assert!(
        text.contains(&format!("host='localhost:{port}'\n")),
        "{text}"
    );
    assert!(text.contains(&format!("code='{code}'\n")), "{text}");
    // A code that is no code is not looked at.
    for junk in ["ABC", "ABCDEFG", "ABCDE1"] {
        let answer = script(format!("/i/{junk}/install.sh"));
        assert_eq!(answer.status, 200, "{junk}: {answer:?}");
        assert!(String::from_utf8(answer.body).unwrap().contains("exit 1"));
    }
    let wrong = if code == "AAAAAA" { "BBBBBB" } else { "AAAAAA" };
    for _ in 0..5 {
        let answer = script(format!("/i/{wrong}/install.sh"));
        assert_eq!(answer.status, 200, "a dead code still answers 200");
        let text = String::from_utf8(answer.body).unwrap();
        assert!(text.contains("expired or was used"), "{text}");
        assert!(
            !text.contains(wrong) && !text.contains("localhost"),
            "{text}"
        );
    }
    let text = String::from_utf8(script(format!("/i/{code}/install.sh")).body).unwrap();
    assert!(
        text.contains("exit 1"),
        "five guesses kill the invite: {text}"
    );
    pair(&svc, &code, "tablet").refused(403, "no_invite");
    assert_never_logged(&[&code]);
    svc.stop().unwrap();
}

#[test]
fn test_install_script_refuses_a_host_with_shell_metacharacters() {
    covers!("T-AUT-08", "R-SRV-05");
    crate::calls!("open.install_script");
    let world = World::new();
    package(&world);
    let svc = start_in_checkout(&world);
    let code = invite_code(&svc);
    for host in [
        "localhost';id;'",
        "$(id)",
        "localhost:1';id",
        "localhost:x",
        "localhost:99999999",
    ] {
        let answer = send(
            &svc,
            &Request::get(&format!("/i/{code}/install.sh")).set("Host", host),
        );
        answer.refused(421, "wrong_host");
    }
    svc.stop().unwrap();
}

#[test]
fn test_install_script_without_a_package_says_so_and_keeps_the_invite() {
    covers!("T-API-12", "F-UPD-01");
    crate::calls!("open.install_script", "auth.pair");
    let world = World::new();
    let svc = start(&world);
    let code = invite_code(&svc);
    for _ in 0..7 {
        let answer = send(&svc, &Request::get(&format!("/i/{code}/install.sh")));
        assert_eq!(answer.status, 200, "{answer:?}");
        let text = String::from_utf8(answer.body).unwrap();
        assert!(text.contains("no client package to install"), "{text}");
        assert!(text.contains("podstage web fetch-client"), "{text}");
        assert!(text.ends_with("exit 1\n"), "{text}");
        assert!(!text.contains(&code), "{text}");
    }
    sample(&pair(&svc, &code, "steamdeck"), "Token");
    svc.stop().unwrap();
}

/// A package download on `stream` that reads nothing past the status line:
/// the rest stays in the socket buffers and the service's send waits.
fn download(svc: &podstage_service::Running) -> (TcpStream, String) {
    let mut stream = TcpStream::connect(svc.tcp_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .write_all(b"GET /client/podstage.AppImage HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut head = [0u8; 12];
    stream.read_exact(&mut head).unwrap();
    (stream, String::from_utf8_lossy(&head).into_owned())
}

#[test]
fn test_one_address_holds_two_package_downloads() {
    // A slow download holds its connection as long as the file lasts: one
    // address keeps two open, a third answers too_many, and a download
    // that ends gives its place back.
    covers!("T-CLK-01", "R-HST-05");
    crate::calls!("open.client_package", "open.invite_client");
    let world = World::new();
    let file = package(&world);
    // Larger than the socket buffers of both ends: the send blocks.
    fs::write(&file, vec![0u8; 32 << 20]).unwrap();
    let svc = start_in_checkout(&world);
    let held = [download(&svc), download(&svc)];
    for (_, head) in &held {
        assert_eq!(head, "HTTP/1.1 200", "{head}");
    }
    // Only the status: a failed check would print the whole package.
    let third = send(&svc, &Request::get("/client/podstage.AppImage"));
    assert_eq!(third.status, 429);
    let body: Value = serde_json::from_slice(&third.body).unwrap();
    assert_eq!(body["error"]["code"], "too_many");
    // The invite's download counts with them.
    let code = invite_code(&svc);
    let invite = send(&svc, &Request::get(&format!("/i/{code}/client")));
    assert_eq!(invite.status, 429);

    drop(held);
    wait::until("the places come back", || {
        let (stream, head) = download(&svc);
        drop(stream);
        head == "HTTP/1.1 200"
    });
    svc.stop().unwrap();
}
