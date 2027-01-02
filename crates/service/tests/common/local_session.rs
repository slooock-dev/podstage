//! Shared by the local web session tests (`local.rs`, `local_caller.rs`):
//! a service with LAN access off and stand-ins on the local routes, the
//! ticket over the unix socket, its trade on loopback, and the requests a
//! page sends with the session cookie.

use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use podstage_service::local::OwnerLookup;
use podstage_service::{Running, ServeOpts};
use podstage_testkit::net::free_port;
use podstage_testkit::{World, wait};

use super::{Answer, Request, echo, local, start_with, tcp};

/// The routes only a local caller may use, served by later tasks: a
/// stand-in answers for each.
pub const LOCAL_ROUTES: [(&str, &str); 7] = [
    (
        "sandboxes.host_login_prepare",
        "/api/v1/sandboxes/stream-a/host-login/prepare",
    ),
    (
        "sandboxes.host_login_finish",
        "/api/v1/sandboxes/stream-a/host-login/finish",
    ),
    ("settings.quit", "/api/v1/service/quit"),
    ("settings.appimage_place", "/api/v1/appimage/place"),
    (
        "sandboxes.host_login_run",
        "/api/v1/sandboxes/stream-a/host-login/run",
    ),
    ("setup.fix_run", "/api/v1/doctor/fix-run"),
    ("setup.uninstall_run", "/api/v1/uninstall/run"),
];

pub const LAN_OFF: &str = "schema = 1\n\n[web]\nlan = false\n";

/// The uid this test runs as: the owner of a file it just made.
pub fn own_uid(world: &World) -> u32 {
    let probe = world.root().join("uid-probe");
    fs::write(&probe, "").unwrap();
    fs::metadata(&probe).unwrap().uid()
}

/// An owner lookup that answers what `owner` holds; `u32::MAX` is "not
/// readable".
pub fn fake_owner(owner: &Arc<AtomicU32>) -> OwnerLookup {
    let owner = owner.clone();
    Arc::new(move |_, _| match owner.load(Ordering::SeqCst) {
        u32::MAX => None,
        uid => Some(uid),
    })
}

/// A service with LAN access off, stand-ins on the local routes, and
/// `owner` as the owner lookup (the real one over `/proc` when None).
///
/// The port is one the kernel hands out to nobody: the LAN bind at it fails
/// while another test has it on any address, and is not tried again.
pub fn start_local(world: &World, owner: Option<OwnerLookup>) -> Running {
    world.config(LAN_OFF);
    start_with(
        world,
        ServeOpts {
            tcp: Some(SocketAddr::from(([0, 0, 0, 0], free_port()))),
            stand_ins: LOCAL_ROUTES
                .iter()
                .map(|(id, _)| (*id, echo as _))
                .collect(),
            owner,
            ..ServeOpts::default()
        },
    )
}

/// The ticket and URL `auth.local_ticket` answers over the unix socket.
pub fn ticket(svc: &Running, body: &str) -> (String, String) {
    let answer = local(svc, &Request::post("/api/v1/auth/local-ticket", body));
    assert_eq!(
        answer.status,
        200,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    let json = answer.json();
    let t = json["ticket"].as_str().unwrap().to_owned();
    let url = json["url"].as_str().unwrap().to_owned();
    (t, url)
}

/// The Host a browser sends for the loopback listener.
pub fn host_of(svc: &Running) -> String {
    format!("127.0.0.1:{}", svc.tcp_addr().unwrap().port())
}

pub fn loopback(svc: &Running) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], svc.tcp_addr().unwrap().port()))
}

/// `GET /local?t=<t>` as the browser sends it.
pub fn trade(svc: &Running, t: &str) -> Answer {
    tcp(
        loopback(svc),
        &Request::get(&format!("/local?t={t}")).set("Host", &host_of(svc)),
    )
}

/// Where the page of a successful trade sends the browser; None for any
/// other answer, a redirect included: a running Firefox that gets the
/// address from another program leaves a SameSite=Strict cookie out of a
/// redirect's request, so `/` would answer the sign-in page.
pub fn forward_of(answer: &Answer) -> Option<String> {
    if answer.status != 200 || answer.header("Location").is_some() {
        return None;
    }
    let text = String::from_utf8_lossy(&answer.body);
    let to = text
        .split(r#"http-equiv="refresh" content="0;url="#)
        .nth(1)?;
    Some(to.split('"').next()?.to_owned())
}

/// The `name=value` of the session cookie a successful trade set.
pub fn cookie_of(answer: &Answer) -> String {
    assert!(
        forward_of(answer).is_some(),
        "{}: {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    let set = answer.header("Set-Cookie").expect("a session cookie");
    set.split(';').next().unwrap().to_owned()
}

/// A local session's cookie, traded on `svc`.
pub fn session(svc: &Running) -> String {
    let (t, _) = ticket(svc, "{}");
    cookie_of(&trade(svc, &t))
}

/// The answer that refuses a trade: the sign-in page, no cookie.
pub fn assert_sign_in_page(answer: &Answer) {
    assert_eq!(answer.status, 200);
    assert!(
        answer
            .header("Content-Type")
            .unwrap()
            .starts_with("text/html")
    );
    assert_eq!(answer.header("Set-Cookie"), None);
    assert_eq!(answer.header("Cache-Control"), Some("no-store"));
    assert_eq!(answer.header("Referrer-Policy"), Some("no-referrer"));
}

/// `play.state` over loopback with `cookie`: its status and, on 200, the
/// caller it names.
pub fn state_with(svc: &Running, cookie: &str) -> (u16, Option<String>) {
    let answer = tcp(
        loopback(svc),
        &Request::get("/api/v1/state")
            .set("Host", &host_of(svc))
            .header("Cookie", cookie),
    );
    let caller =
        (answer.status == 200).then(|| answer.json()["caller"].as_str().unwrap().to_owned());
    (answer.status, caller)
}

/// A POST to a local route over loopback, as the page sends it.
pub fn post_local(svc: &Running, path: &str, cookie: Option<&str>, origin: Option<&str>) -> Answer {
    let mut req = Request::post(path, "{}").set("Host", &host_of(svc));
    if let Some(c) = cookie {
        req = req.header("Cookie", c);
    }
    if let Some(o) = origin {
        req = req.header("Origin", o);
    }
    tcp(loopback(svc), &req)
}

pub fn origin(svc: &Running) -> String {
    format!("http://{}", host_of(svc))
}

pub fn wait_for(what: &str, done: impl FnMut() -> bool) {
    wait::until(what, done);
}
