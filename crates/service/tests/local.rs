//! The local web session: the ticket over the unix socket, its trade on
//! loopback, the TCP listener with and without LAN access, and the life
//! of the sessions. The caller rule is `local_caller.rs`.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use hyper::header::HeaderMap;
use podstage_service::ServeOpts;
use podstage_service::guards::{Authority, Peer};
use podstage_service::local::{LOCAL_COOKIE, SESSION_MAX_AGE, Tickets};
use podstage_testkit::net::free_port;
use podstage_testkit::{World, covers, lan_ip};

use crate::common;
use crate::common::local_session::*;
use crate::common::{Request, local, send, start_with, tcp};

#[test]
fn test_ticket_is_single_use_and_times_out() {
    covers!("R-LOC-02", "R-LOC-11");
    let world = World::new();
    let svc = start_local(&world, None);

    let (t, url) = ticket(&svc, "{}");
    assert_eq!(t.len(), 64);
    assert!(
        t.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(url, format!("http://{}/local?t={t}", host_of(&svc)));

    let first = trade(&svc, &t);
    assert_eq!(forward_of(&first).as_deref(), Some("/"));
    // A page without an icon makes the browser ask for /favicon.ico, a 404.
    let page = String::from_utf8_lossy(&first.body);
    assert!(page.contains(r#"<link rel="icon" href="/static/podstage.svg""#));
    let html = first.header("Content-Type").unwrap();
    assert!(html.starts_with("text/html"), "{html}");
    let text = String::from_utf8_lossy(&first.body);
    assert!(!text.contains(&t), "the page does not repeat the ticket");
    assert_eq!(first.header("Cache-Control"), Some("no-store"));
    assert_eq!(first.header("Referrer-Policy"), Some("no-referrer"));
    let set = first.header("Set-Cookie").unwrap();
    let flags: Vec<&str> = set.split("; ").skip(1).collect();
    assert_eq!(flags, ["HttpOnly", "SameSite=Strict", "Path=/"]);
    let value = cookie_of(&first);
    assert!(value.starts_with(&format!("{LOCAL_COOKIE}=")));
    assert!(!value.contains(&t), "the session is a new value");

    // Used, unknown, malformed, missing: the same sign-in page.
    let used = trade(&svc, &t);
    assert_sign_in_page(&used);
    for bad in ["0".repeat(64), "zz".to_owned(), String::new()] {
        let answer = trade(&svc, &bad);
        assert_sign_in_page(&answer);
        assert_eq!(answer.body, used.body);
    }
    let bare = tcp(
        loopback(&svc),
        &Request::get("/local").set("Host", &host_of(&svc)),
    );
    assert_sign_in_page(&bare);

    // Past 60 s on the service's clock a ticket is spent.
    let (old, _) = ticket(&svc, "{}");
    world.advance(Duration::from_secs(61));
    assert_sign_in_page(&trade(&svc, &old));
    let (fresh, _) = ticket(&svc, "{}");
    world.advance(Duration::from_secs(59));
    cookie_of(&trade(&svc, &fresh));

    // The page the ticket names is where the trade sends the browser.
    let (t, _) = ticket(&svc, r#"{"page": "setup"}"#);
    assert_eq!(forward_of(&trade(&svc, &t)).as_deref(), Some("/#setup"));
    let bad = local(
        &svc,
        &Request::post("/api/v1/auth/local-ticket", r#"{"page": "x"}"#),
    );
    assert_eq!(bad.status, 400);

    // At most eight open tickets: the oldest leaves.
    let tickets: Vec<String> = (0..9).map(|_| ticket(&svc, "{}").0).collect();
    assert_sign_in_page(&trade(&svc, &tickets[0]));
    for t in &tickets[1..] {
        cookie_of(&trade(&svc, t));
    }
    svc.stop().unwrap();
}

#[test]
fn test_trade_needs_loopback_peer_and_own_user() {
    covers!("R-LOC-03");
    let world = World::new();
    let ctx = world.ctx();
    let me = own_uid(&world);
    let tickets = Tickets::new();
    let host = Authority {
        name: "127.0.0.1".to_owned(),
        port: Some(47900),
    };
    let headers = HeaderMap::new();
    let lo = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let good = Peer {
        addr: lo(40000),
        local: Some(lo(47900)),
        owner: Some(me),
    };
    let t = tickets.issue(&ctx, None, None).unwrap();
    let refused = [
        Peer {
            owner: Some(me + 1),
            ..good
        },
        Peer {
            owner: None,
            ..good
        },
        Peer {
            addr: "192.168.1.50:40000".parse().unwrap(),
            owner: None,
            ..good
        },
        Peer {
            local: Some("192.168.1.50:47900".parse().unwrap()),
            ..good
        },
        Peer {
            local: None,
            ..good
        },
    ];
    for peer in refused {
        let e = tickets
            .trade(&ctx, t.as_str(), Some(&peer), me, &headers, &host)
            .unwrap_err();
        assert_eq!(e.code, podstage_proto::Code::Unauthorized, "{peer:?}");
    }
    assert!(
        tickets
            .trade(&ctx, t.as_str(), None, me, &headers, &host)
            .is_err()
    );
    // A refused peer spent nothing: the ticket still trades once.
    let session = tickets
        .trade(&ctx, t.as_str(), Some(&good), me, &headers, &host)
        .unwrap();
    assert!(tickets.live(&ctx, [session.value()]));
    assert!(
        tickets
            .trade(&ctx, t.as_str(), Some(&good), me, &headers, &host)
            .is_err()
    );

    // The same over the wire, with the owner lookup a fake. The Host guard
    // knows 192.168.1.50 as this machine's LAN address.
    world
        .run()
        .on("ip", ["-4", "-o", "addr", "show", "scope", "global"])
        .ok("2: eth0    inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n");
    let owner = Arc::new(AtomicU32::new(me + 1));
    let svc = start_local(&world, Some(fake_owner(&owner)));
    let (t, _) = ticket(&svc, "{}");
    assert_sign_in_page(&trade(&svc, &t));
    owner.store(u32::MAX, Ordering::SeqCst);
    assert_sign_in_page(&trade(&svc, &t));
    // A foreign Origin or a Host header that names no loopback address
    // fails the trade too, before the ticket is spent.
    owner.store(me, Ordering::SeqCst);
    let foreign = tcp(
        loopback(&svc),
        &Request::get(&format!("/local?t={t}"))
            .set("Host", &host_of(&svc))
            .header("Origin", "http://example.org"),
    );
    assert_sign_in_page(&foreign);
    // A Host that names this machine's LAN address passes the Host guard
    // (no 421) but is no loopback name: the trade refuses it.
    let lan_host = tcp(
        loopback(&svc),
        &Request::get(&format!("/local?t={t}")).set(
            "Host",
            &format!("192.168.1.50:{}", svc.tcp_addr().unwrap().port()),
        ),
    );
    assert_sign_in_page(&lan_host);
    // X-Forwarded-For or Forwarded never make a peer.
    owner.store(me + 1, Ordering::SeqCst);
    let forwarded = tcp(
        loopback(&svc),
        &Request::get(&format!("/local?t={t}"))
            .set("Host", &host_of(&svc))
            .header("X-Forwarded-For", "127.0.0.1")
            .header("Forwarded", "for=127.0.0.1"),
    );
    assert_sign_in_page(&forwarded);
    owner.store(me, Ordering::SeqCst);
    cookie_of(&trade(&svc, &t));

    // A LAN peer, where this machine has a LAN address.
    svc.stop().unwrap();
    let owner = Arc::new(AtomicU32::new(me));
    world.config(common::LAN_ON);
    let svc = start_with(
        &world,
        ServeOpts {
            tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
            owner: Some(fake_owner(&owner)),
            ..ServeOpts::default()
        },
    );
    if let Some(ip) = lan_ip() {
        let (t, _) = ticket(&svc, "{}");
        let port = svc.tcp_addr().unwrap().port();
        let answer = tcp(
            SocketAddr::new(ip, port),
            &Request::get(&format!("/local?t={t}")).set("Host", "localhost"),
        );
        assert_sign_in_page(&answer);
        cookie_of(&trade(&svc, &t));
    }
    svc.stop().unwrap();
}

#[test]
fn test_listener_is_loopback_only_without_lan_access() {
    covers!("R-LOC-01", "F-API-01", "F-SVC-05");
    for config in [None, Some(LAN_OFF), Some("not a config")] {
        let world = World::new();
        if let Some(text) = config {
            world.config(text);
        }
        let svc = start_with(
            &world,
            ServeOpts {
                tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
                ..ServeOpts::default()
            },
        );
        let addr = svc.tcp_addr().expect("the loopback listener");
        assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST), "{config:?}");
        assert_eq!(send(&svc, &Request::get("/api/v1/hello")).status, 200);
        assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
        assert_eq!(svc.shared().discovery.wanted(), None, "{config:?}");
        if let Some(ip) = lan_ip() {
            assert!(std::net::TcpStream::connect(SocketAddr::new(ip, addr.port())).is_err());
        }
        svc.stop().unwrap();
    }

    // The loopback port in use refuses the start.
    let world = World::new();
    world.config(LAN_OFF);
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let e = podstage_service::start(
        world.ctx(),
        ServeOpts {
            tcp: Some(taken.local_addr().unwrap()),
            ..ServeOpts::default()
        },
    )
    .err()
    .expect("the port is taken");
    assert_eq!(e.code, podstage_proto::Code::PortBusy);
}

#[test]
fn test_a_config_that_does_not_load_opens_no_lan_listener() {
    covers!("R-LOC-01", "F-SVC-05", "F-SVC-06");
    // `serve --bind lan` (the control container's entrypoint) and a plain
    // `serve` alike: a config that does not load, or a `[web] lan` that
    // does not read, is loopback only.
    let broken = ["[web\nlan = ", "schema = 1\n\n[web]\nlan = \"yes\"\n"];
    for (lan, config) in [Some(true), None]
        .into_iter()
        .flat_map(|lan| broken.map(|c| (lan, c)))
    {
        let world = World::new();
        world.config(config);
        let svc = start_with(
            &world,
            ServeOpts {
                tcp: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
                lan,
                ..ServeOpts::default()
            },
        );
        let addr = svc.tcp_addr().expect("the loopback listener");
        assert_eq!(
            addr.ip(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            "{lan:?} {config:?}"
        );
        assert_eq!(svc.shared().discovery.wanted(), None, "{lan:?} {config:?}");
        if let Some(ip) = lan_ip() {
            assert!(std::net::TcpStream::connect(SocketAddr::new(ip, addr.port())).is_err());
        }
        assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
        svc.stop().unwrap();
    }

    // Once the config loads, `--bind lan` opens the LAN bind at the port
    // the loopback listener holds.
    let world = World::new();
    world.config(broken[0]);
    let svc = start_with(
        &world,
        ServeOpts {
            tcp: Some(SocketAddr::from(([0, 0, 0, 0], free_port()))),
            lan: Some(true),
            ..ServeOpts::default()
        },
    );
    let port = svc.tcp_addr().unwrap().port();
    world.config(LAN_OFF);
    svc.shared().follow_config();
    wait_for("the LAN bind", || {
        svc.tcp_addr().is_some_and(|a| a.ip().is_unspecified())
    });
    assert_eq!(svc.tcp_addr().unwrap().port(), port);
    assert_eq!(svc.shared().discovery.wanted(), Some(port));
    svc.stop().unwrap();
}

#[test]
fn test_lan_switch_keeps_the_local_session() {
    covers!("R-LOC-01", "R-LOC-06");
    let world = World::new();
    let svc = start_local(&world, None);
    let port = svc.tcp_addr().unwrap().port();
    let cookie = session(&svc);

    // On, told at once: the LAN bind at the same port, the record asked.
    world.config(common::LAN_ON);
    svc.shared().follow_config();
    wait_for("the LAN bind", || {
        svc.tcp_addr().is_some_and(|a| a.ip().is_unspecified())
    });
    assert_eq!(svc.tcp_addr().unwrap().port(), port);
    assert_eq!(svc.shared().discovery.wanted(), Some(port));
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));

    // Off, without a nudge: the next look at the config's revision.
    world.config(LAN_OFF);
    wait_for("the loopback bind", || {
        svc.tcp_addr()
            .is_some_and(|a| a.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST))
    });
    assert_eq!(svc.tcp_addr().unwrap().port(), port);
    assert_eq!(svc.shared().discovery.wanted(), None);
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    svc.stop().unwrap();
}

#[test]
fn test_sessions_end_with_the_process() {
    covers!("R-LOC-06");
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    let value = cookie.split_once('=').unwrap().1.to_owned();
    assert_eq!(state_with(&svc, &cookie).1.as_deref(), Some("local"));
    svc.stop().unwrap();
    // Nothing of it was written anywhere.
    let mut stack = vec![world.root().to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                stack.push(path);
            } else if let Ok(text) = fs::read(&path) {
                let text = String::from_utf8_lossy(&text);
                assert!(!text.contains(&value), "{}", path.display());
            }
        }
    }
    let svc = start_local(&world, None);
    assert_eq!(state_with(&svc, &cookie).0, 401);
    svc.stop().unwrap();

    // At most sixteen sessions: the oldest leaves.
    let ctx = world.ctx();
    let tickets = Tickets::new();
    let me = 1000;
    let lo = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let peer = Peer {
        addr: lo(40000),
        local: Some(lo(47900)),
        owner: Some(me),
    };
    let host = Authority {
        name: "localhost".to_owned(),
        port: None,
    };
    let values: Vec<String> = (0..17)
        .map(|_| {
            let t = tickets.issue(&ctx, None, None).unwrap();
            let s = tickets
                .trade(&ctx, t.as_str(), Some(&peer), me, &HeaderMap::new(), &host)
                .unwrap();
            s.value().to_owned()
        })
        .collect();
    assert_eq!(tickets.sessions(), 16);
    assert!(!tickets.live(&ctx, [values[0].as_str()]));
    assert!(values[1..].iter().all(|v| tickets.live(&ctx, [v.as_str()])));
}

#[test]
fn test_a_session_ends_a_day_after_its_trade() {
    covers!("R-LOC-06");
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    world.advance(SESSION_MAX_AGE - Duration::from_secs(1));
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    world.advance(Duration::from_secs(1));
    assert_eq!(state_with(&svc, &cookie).0, 401);
    // A new ticket trades a new session.
    let cookie = session(&svc);
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    svc.stop().unwrap();
}

#[test]
fn test_a_session_ends_a_day_after_its_trade_in_wall_time_too() {
    // The monotonic clock stands while the machine sleeps: a laptop that
    // slept through the day would keep the session alive, silently. A wall
    // clock set forward counts the same and ends the session early, which
    // fails closed (a new ticket opens a new one).
    covers!("R-LOC-06");
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    world.suspend(SESSION_MAX_AGE - Duration::from_secs(1));
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    world.suspend(Duration::from_secs(1));
    assert_eq!(state_with(&svc, &cookie).0, 401);
    svc.stop().unwrap();
}

#[test]
fn test_a_wall_clock_set_back_keeps_the_session_to_its_monotonic_day() {
    // A wall clock set back counts as no time passed: the session lives on
    // and still ends a day after its trade on the monotonic clock. Read as
    // expired, every clock correction would sign the person out.
    covers!("R-LOC-06");
    let world = World::new();
    let svc = start_local(&world, None);
    let cookie = session(&svc);
    world.set_wall_back(Duration::from_secs(3 * 86_400));
    world.advance(Duration::from_secs(60));
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    world.advance(SESSION_MAX_AGE - Duration::from_secs(61));
    assert_eq!(state_with(&svc, &cookie), (200, Some("local".to_owned())));
    world.advance(Duration::from_secs(1));
    assert_eq!(state_with(&svc, &cookie).0, 401);
    svc.stop().unwrap();
}
