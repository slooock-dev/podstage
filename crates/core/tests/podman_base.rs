//! The podman calls (what runs, inspect, stop, exec), the GPU vendor and
//! the port probe.
//!
//! podman never runs here: a scripted runner (`support`) answers in its
//! place. The port probe binds real sockets on ports the kernel hands out.

#[path = "support/podman.rs"]
mod fixtures;
mod support;

use std::fs;
use std::net::{Ipv6Addr, SocketAddrV6, TcpListener, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use fixtures::{IMAGE, PS, code, ps_json, ps_row, scene, scene_of, session_row};
use podstage_core::podman::calls::{self, Inspect, PsRow, Stopped};
use podstage_core::podman::gpu::{self, Vendor};
use podstage_core::podman::ports::{self, Port, Proto};
use podstage_core::podman::{self, image};
use podstage_core::run::Outcome;
use podstage_core::sys::SystemProcs;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;
use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, listen, socket_with, sockopt};
use serde_json::json;
use support::{failed, ran};

fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

fn inspect_of(name: &str) -> Vec<&str> {
    vec![
        "podman",
        "container",
        "inspect",
        "--format",
        "{{.State.Status}}",
        name,
    ]
}

// ---- inspect, ps, stop, exec -------------------------------------------------

#[test]
fn test_timeout_is_no_answer_not_gone() {
    covers!("R-RUN-05");
    let s = scene();
    let name = "podstage-session-stream-a";
    let t = Duration::from_secs(3);

    // inspect: a timeout, a podman that cannot start, a missing podman and
    // a broken podman whose error says "no such file" are no answer.
    s.fake.expect(&inspect_of(name), Outcome::NoAnswer);
    assert_eq!(calls::inspect(&s.ctx, name, t), Inspect::NoAnswer);
    assert_eq!(s.fake.calls()[0].timeout, t);
    s.fake.expect(&inspect_of(name), Outcome::NotFound);
    assert_eq!(calls::inspect(&s.ctx, name, t), Inspect::NoAnswer);
    s.fake.expect(
        &inspect_of(name),
        failed(
            125,
            "Error: cannot open /run/user/1000/libpod/tmp/alive.lck: no such file or directory",
        ),
    );
    assert_eq!(calls::inspect(&s.ctx, name, t), Inspect::NoAnswer);
    s.fake.finish();

    // ps and everything built on it: an error, never an empty list.
    s.fake.expect(PS, Outcome::NoAnswer);
    let e = calls::ps_sessions(&s.ctx).unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    s.fake.expect(PS, Outcome::NoAnswer);
    assert_eq!(code(podman::running(&s.ctx).unwrap_err()), Code::NoAnswer);
    // Every listing call carries a bound.
    assert!(
        s.fake
            .calls()
            .iter()
            .all(|c| c.timeout <= Duration::from_secs(15))
    );
    s.fake.finish();

    // stop passes the silence on as no answer, with podman's own bound
    // plus 40 s.
    s.fake.expect(
        &["podman", "stop", "-t", "7", "--", name],
        Outcome::NoAnswer,
    );
    assert_eq!(calls::stop(&s.ctx, name, 7), Stopped::NoAnswer);
    assert_eq!(s.fake.calls()[0].timeout, Duration::from_secs(47));
    s.fake.finish();

    // An image check that gets no answer is no "image missing".
    s.fake
        .expect(&["podman", "image", "exists", IMAGE], Outcome::NoAnswer);
    let e = image::label(&s.ctx, IMAGE, "io.podstage.src-hash").unwrap_err();
    assert_eq!(e.code, Code::NoAnswer);
    s.fake
        .expect(&["podman", "image", "exists", IMAGE], Outcome::NoAnswer);
    assert_eq!(code(image::is_stale(&s.ctx).unwrap_err()), Code::NoAnswer);
    s.fake.finish();
}

#[test]
fn test_inspect_states() {
    covers!("R-RUN-05");
    let s = scene();
    let name = "podstage-session-stream-a";
    let t = Duration::from_secs(15);
    let cases: &[(Outcome, Inspect)] = &[
        (ran(0, "running\n"), Inspect::Running),
        (ran(0, "exited\n"), Inspect::Dead),
        (ran(0, "stopped\n"), Inspect::Dead),
        (ran(0, "dead\n"), Inspect::Dead),
        // Never started: a failed start leaves it there for good.
        (ran(0, "created\n"), Inspect::Dead),
        (ran(0, "configured\n"), Inspect::Dead),
        (ran(0, "initialized\n"), Inspect::Dead),
        // On its way out, or a state this code does not know: not gone,
        // so nothing clears its state.
        (ran(0, "paused\n"), Inspect::Running),
        (ran(0, "stopping\n"), Inspect::Running),
        (ran(0, "removing\n"), Inspect::Running),
        (ran(0, "hibernating\n"), Inspect::Running),
        (
            failed(125, &format!("Error: no such container {name}\n")),
            Inspect::Absent,
        ),
        // Exit 0 without a state says nothing.
        (ran(0, "\n"), Inspect::NoAnswer),
        (
            failed(125, "Error: something else went wrong\n"),
            Inspect::NoAnswer,
        ),
    ];
    for (answer, want) in cases {
        s.fake.expect(&inspect_of(name), answer.clone());
        assert_eq!(calls::inspect(&s.ctx, name, t), *want, "{answer:?}");
    }
    s.fake.finish();
}

#[test]
fn test_old_container_without_the_label_is_foreign() {
    covers!("R-RUN-05");
    let listing = ps_json(&[
        session_row(
            "aaa",
            "podstage-session-stream-a",
            "running",
            "stream-a",
            "",
        ),
        session_row("bbb", "podstage-session-stream-b", "exited", "stream-b", ""),
        session_row(
            "ccc",
            "podstage-session-stream-c-dev",
            "running",
            "stream-c",
            "dev",
        ),
        // Without the instance label: the default instance's.
        ps_row(
            "ddd",
            "podstage-session-stream-d",
            "created",
            json!({ "io.podstage.session": "stream-d" }),
        ),
        // 0.10's container, in the same listing.
        ps_row("eee", "podstage-runtime", "running", json!({})),
    ]);

    // The default instance lists its own rows; the other instance's
    // session is neither listed nor foreign. A running podstage-runtime
    // (0.10, no session label) is foreign.
    let s = scene();
    s.fake.expect(PS, ran(0, &listing));
    let rows = calls::ps_sessions(&s.ctx).unwrap();
    let names: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r.sid.as_str(), r.state.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("stream-a", "running"),
            ("stream-b", "exited"),
            ("stream-d", "created")
        ]
    );
    assert_eq!(rows[0].name, "podstage-session-stream-a");
    assert_eq!(rows[0].id, "aaa");
    s.fake.expect(PS, ran(0, &listing));
    let now = podman::running(&s.ctx).unwrap();
    assert!(now.foreign);
    let live: Vec<&Sid> = now.sessions.iter().map(|r| &r.sid).collect();
    assert_eq!(
        live,
        [&sid("stream-a")],
        "neither the exited nor the never started row runs"
    );
    s.fake.finish();

    // The development instance sees its own session only. The 0.10
    // container is foreign for every instance: it shares the data dir.
    let s = scene_of("dev");
    s.fake.expect(PS, ran(0, &listing));
    let now = podman::running(&s.ctx).unwrap();
    assert!(now.foreign);
    let live: Vec<&str> = now.sessions.iter().map(|r| r.sid.as_str()).collect();
    assert_eq!(live, ["stream-c"]);
    s.fake.finish();

    // A dead, never started or absent 0.10 container is not foreign; one
    // in a state this code does not know is. It is never a session.
    let s = scene();
    let old = |state: &str| ps_json(&[ps_row("eee", "podstage-runtime", state, json!({}))]);
    for (listing, foreign) in [
        (old("exited"), false),
        (old("created"), false),
        (ps_json(&[]), false),
        (old("hibernating"), true),
        (old("paused"), true),
    ] {
        s.fake.expect(PS, ran(0, &listing));
        let now = podman::running(&s.ctx).unwrap();
        assert_eq!(now.foreign, foreign, "{listing}");
        assert!(now.sessions.is_empty() && now.dead.is_empty());
    }
    s.fake.finish();

    // The runtime session's id round-trips; a session label that is no
    // sandbox id is refused, not skipped.
    let s = scene();
    let rt = session_row(
        "rrr",
        "podstage-session-_runtime",
        "running",
        "_runtime",
        "",
    );
    s.fake.expect(PS, ran(0, &ps_json(&[rt])));
    let rows: Vec<PsRow> = calls::ps_sessions(&s.ctx).unwrap();
    assert_eq!(rows[0].sid, Sid::RUNTIME);
    assert!(rows[0].live());
    let bad = session_row("xxx", "odd", "running", "../x", "");
    s.fake.expect(PS, ran(0, &ps_json(&[bad])));
    assert!(calls::ps_sessions(&s.ctx).is_err());
    s.fake.finish();
}

#[test]
fn test_silent_podman_is_not_no_sessions() {
    covers!("R-RUN-05");
    let s = scene();
    let refusals: &[(Outcome, Code)] = &[
        (Outcome::NoAnswer, Code::NoAnswer),
        (Outcome::NotFound, Code::NotFound),
        (failed(125, "Error: database is locked"), Code::Internal),
        (ran(0, ""), Code::Internal),
        (ran(0, "not json"), Code::Internal),
        (ran(0, "[{\"Names\": [\"x\"]}]"), Code::Internal),
        (
            Outcome::Ran {
                status: 0,
                out: "[{\"Id\": \"aaa\", \"State\": \"running\"".to_owned(),
                err: String::new(),
                truncated: true,
            },
            Code::Internal,
        ),
    ];
    for (answer, want) in refusals {
        s.fake.expect(PS, answer.clone());
        let e = calls::ps_sessions(&s.ctx).unwrap_err();
        assert_eq!(e.code, *want, "{answer:?}: {e}");
        s.fake.expect(PS, answer.clone());
        let e = podman::running(&s.ctx).unwrap_err();
        assert_eq!(e.code, *want, "{answer:?}: {e}");
    }
    // An empty list is an answer, and fields podman adds are ignored.
    s.fake.expect(PS, ran(0, "[]\n"));
    assert!(calls::ps_sessions(&s.ctx).unwrap().is_empty());
    s.fake.finish();
}

#[test]
fn test_stop_and_exec_carry_their_timeouts() {
    covers!("F-RUN-03");
    let s = scene();
    let name = "podstage-session-stream-a";
    s.fake.expect(
        &["podman", "stop", "-t", "20", "--", name],
        ran(0, "done\n"),
    );
    assert_eq!(calls::stop(&s.ctx, name, 20), Stopped::Done);
    assert_eq!(s.fake.calls()[0].timeout, Duration::from_secs(60));
    s.fake.finish();
    // podman's "no such container" and nothing else is absent.
    s.fake.expect(
        &["podman", "stop", "-t", "20", "--", name],
        failed(
            125,
            &format!("Error: no container with name or ID \"{name}\" found: no such container\n"),
        ),
    );
    assert_eq!(calls::stop(&s.ctx, name, 20), Stopped::Absent);
    s.fake.finish();
    let broken = failed(125, "Error: no such file or directory\n");
    s.fake
        .expect(&["podman", "stop", "-t", "20", "--", name], broken.clone());
    assert_eq!(calls::stop(&s.ctx, name, 20), Stopped::Failed(broken));
    s.fake.finish();

    // exec runs as the host user: under keep-id the uid Steam runs as, so
    // what the command writes keeps its owner.
    let user = format!(
        "{}:{}",
        rustix::process::getuid().as_raw(),
        rustix::process::getgid().as_raw()
    );
    s.fake.expect(
        &[
            "podman",
            "exec",
            "-u",
            &user,
            "--",
            name,
            "podstage",
            "saves",
            "reconcile",
        ],
        failed(3, "nothing to do"),
    );
    let t = Duration::from_secs(60);
    let out = calls::exec(&s.ctx, name, ["podstage", "saves", "reconcile"], t);
    assert_eq!(out, failed(3, "nothing to do"));
    assert_eq!(s.fake.calls()[0].timeout, t);
    s.fake.finish();
}

// ---- GPU vendor ----------------------------------------------------------------

/// A `/sys` with one `class/drm/<card>/device/vendor` per entry.
fn sys_with(cards: &[(&str, &str)]) -> tempfile::TempDir {
    let sys = tempfile::tempdir().unwrap();
    let drm = sys.path().join("class/drm");
    fs::create_dir_all(&drm).unwrap();
    for (card, vendor) in cards {
        let dev = drm.join(card).join("device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("vendor"), format!("{vendor}\n")).unwrap();
    }
    // A connector and a render node: no vendor file to read, or not a card.
    fs::create_dir_all(drm.join("card0-DP-1/device")).unwrap();
    fs::create_dir_all(drm.join("renderD128/device")).unwrap();
    fs::write(drm.join("renderD128/device/vendor"), "0x10de\n").unwrap();
    sys
}

#[test]
fn test_vendor_order_and_override() {
    covers!("F-RUN-06");
    let mut s = scene();
    let all = sys_with(&[
        ("card0", "0x8086"),
        ("card1", "0x1002"),
        ("card2", "0x10DE"),
    ]);
    assert_eq!(gpu::vendor_at(&s.ctx, all.path()), Vendor::Nvidia);
    let mesa = sys_with(&[("card0", "0x8086"), ("card1", "0x1002")]);
    assert_eq!(gpu::vendor_at(&s.ctx, mesa.path()), Vendor::Amd);
    let intel = sys_with(&[("card0", "0x8086")]);
    assert_eq!(gpu::vendor_at(&s.ctx, intel.path()), Vendor::Intel);

    // The override wins over detection; one it does not know is ignored.
    for (value, want) in [
        ("intel", Vendor::Intel),
        ("amd", Vendor::Amd),
        ("nvidia", Vendor::Nvidia),
    ] {
        s.ctx.paths.gpu_vendor_override = Some(value.to_owned());
        assert_eq!(gpu::vendor_at(&s.ctx, all.path()), want, "{value}");
        assert_eq!(gpu::vendor_at(&s.ctx, intel.path()), want, "{value}");
    }
    for value in ["unknown", "radeon", ""] {
        s.ctx.paths.gpu_vendor_override = Some(value.to_owned());
        assert_eq!(gpu::vendor_at(&s.ctx, mesa.path()), Vendor::Amd, "{value}");
    }
}

#[test]
fn test_unknown_vendor_is_its_own_value() {
    covers!("F-RUN-06");
    let s = scene();
    let virtio = sys_with(&[("card0", "0x1af4")]);
    assert_eq!(gpu::vendor_at(&s.ctx, virtio.path()), Vendor::Unknown);
    let none = sys_with(&[]);
    assert_eq!(gpu::vendor_at(&s.ctx, none.path()), Vendor::Unknown);
    let missing = tempfile::tempdir().unwrap();
    assert_eq!(gpu::vendor_at(&s.ctx, missing.path()), Vendor::Unknown);
    assert_ne!(Vendor::Unknown, Vendor::Nvidia);
}

// ---- ports -------------------------------------------------------------------------

#[test]
fn test_port_probe_names_proto_and_port() {
    covers!("R-RUN-11");
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let tcp_port = tcp.local_addr().unwrap().port();
    let udp_port = udp.local_addr().unwrap().port();
    let free = {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let p = |proto, port| Port { proto, port };

    // Free ports pass.
    ports::probe_on(
        &SystemProcs::new(),
        &[p(Proto::Tcp, free), p(Proto::Udp, free)],
        Duration::ZERO,
    )
    .unwrap();

    // A held port is named with its protocol, the first held one first.
    let e = ports::probe_on(
        &SystemProcs::new(),
        &[
            p(Proto::Tcp, free),
            p(Proto::Udp, udp_port),
            p(Proto::Tcp, tcp_port),
        ],
        Duration::ZERO,
    )
    .unwrap_err();
    assert_eq!(e.code, Code::PortBusy);
    assert_eq!(e.extra["proto"], "udp");
    assert_eq!(e.extra["port"], u64::from(udp_port));
    let e = ports::probe_on(
        &SystemProcs::new(),
        &[p(Proto::Tcp, tcp_port)],
        Duration::ZERO,
    )
    .unwrap_err();
    assert_eq!(e.extra["proto"], "tcp");
    assert_eq!(e.extra["port"], u64::from(tcp_port));
    assert!(e.detail.contains(&tcp_port.to_string()), "{e}");

    // The probe waits for a port that comes free within its bound.
    let started = Instant::now();
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(tcp);
    });
    ports::probe_on(
        &SystemProcs::new(),
        &[p(Proto::Tcp, tcp_port)],
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(started.elapsed() >= Duration::from_millis(300));
    releaser.join().unwrap();

    // It gives up at its bound.
    let started = Instant::now();
    let e = ports::probe_on(
        &SystemProcs::new(),
        &[p(Proto::Udp, udp_port)],
        Duration::from_millis(600),
    )
    .unwrap_err();
    assert_eq!(e.code, Code::PortBusy);
    assert!(started.elapsed() >= Duration::from_millis(600));
    drop(udp);
}

/// pasta binds a published port on one IPv6 socket that takes IPv4 too: a
/// holder of either family makes `podman run` fail with pasta's own
/// message. The probe binds the same way, so it names such a port first.
#[test]
fn test_probe_sees_a_port_held_on_ipv6_only() {
    covers!("R-RUN-11");
    for (proto, kind) in [
        (Proto::Udp, SocketType::DGRAM),
        (Proto::Tcp, SocketType::STREAM),
    ] {
        let port = UdpSocket::bind("[::]:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let holder = socket_with(AddressFamily::INET6, kind, SocketFlags::CLOEXEC, None).unwrap();
        sockopt::set_ipv6_v6only(&holder, true).unwrap();
        bind(
            &holder,
            &SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0),
        )
        .unwrap();
        if proto == Proto::Tcp {
            listen(&holder, 1).unwrap();
        }
        let e = ports::probe_on(&SystemProcs::new(), &[Port { proto, port }], Duration::ZERO)
            .unwrap_err();
        assert_eq!(e.code, Code::PortBusy, "{proto:?}: {e}");
        assert_eq!(e.extra["port"], u64::from(port));
        drop(holder);
        ports::probe_on(
            &SystemProcs::new(),
            &[Port { proto, port }],
            Duration::from_secs(2),
        )
        .unwrap();
    }
}
