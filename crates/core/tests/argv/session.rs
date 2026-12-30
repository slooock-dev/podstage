//! What every session container gets: name, labels, share dir, the
//! environment, the log driver, the ports; and the runtime session, which
//! only the local `runtime start` builds.

use std::collections::BTreeMap;
use std::net::{TcpListener, UdpSocket};
use std::path::Path;
use std::time::Duration;

use podstage_core::podman::argv::{self, Bind, Mode, Parts};
use podstage_core::podman::ports::{self, Port, Proto};
use podstage_core::sys::SystemProcs;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

use super::scene::{dests, dir, env_of, put, scene, scene_with, script_managed, sid, values};

#[test]
fn test_name_label_and_share_dir_per_sid() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let mut parts = s.parts();
    parts.mounts.clear();
    parts.binds.clear();
    let args = argv::args(&s.stream(parts));
    assert_eq!(values(&args, "--name"), ["podstage-session-stream-a"]);
    assert_eq!(
        values(&args, "--label"),
        ["io.podstage.session=stream-a", "io.podstage.instance="]
    );
    let share = s.w.ctx.paths.share_dir(&sid("stream-a"));
    assert!(values(&args, "-v").contains(&format!("{}:/run/podstage", share.display())));
    assert_eq!(env_of(&args)["PS_SESSION"], "stream-a");
    let at = args.len() - 2;
    assert_eq!(args[at..], ["localhost/podstage-session:latest", "stream"]);
    // podman never replaces a container of the same name, and the image
    // brings its own init.
    assert!(!args.iter().any(|a| a == "--replace" || a == "--init"));

    // Another instance: its own name, instance label, share dir and image.
    let mut s = scene_with(
        "amd",
        "[[sandbox]]\nname = \"stream-b\"\nport_base = 52300\n",
    );
    dir(&s.w.homes().join("stream-b"));
    s.w.ctx.paths.instance = "dev".into();
    let share = s.w.ctx.paths.share_dir(&sid("stream-b"));
    dir(&share);
    let args = argv::args(
        &s.gather(&sid("stream-b"), Mode::Stream, Parts::default())
            .unwrap(),
    );
    assert_eq!(values(&args, "--name"), ["podstage-session-stream-b-dev"]);
    assert_eq!(
        values(&args, "--label"),
        ["io.podstage.session=stream-b", "io.podstage.instance=dev"]
    );
    assert!(
        share
            .to_string_lossy()
            .contains("podstage-sessions-dev/stream-b")
    );
    assert!(values(&args, "-v").contains(&format!("{}:/run/podstage", share.display())));
    assert_eq!(
        args[args.len() - 2],
        "localhost/podstage-session-dev:latest"
    );
}

#[test]
fn test_only_listed_env_reaches_the_container() {
    covers!("F-RUN-01", "T-RUN-17");
    let s = scene("amd");
    s.config(&format!(
        "[experimental]\nhdr = true\n\n{}",
        s.w.file_text().trim_start_matches("schema = 1\n")
    ));
    let env = env_of(&argv::args(&s.stream(s.parts())));
    let keys: Vec<&str> = env.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "DISABLE_GAMESCOPE_WSI",
            "PS_DATA_DIR",
            "PS_HDR",
            "PS_SESSION",
            "PS_STARTED",
            "SDL_JOYSTICK_DISABLE_UDEV",
            "STEAM_COMPAT_MOUNTS",
        ]
    );
    assert_eq!(env["PS_HDR"], "enabled");
    assert_eq!(env["PS_STARTED"], "1765000000");
    // The one exception: podman's own proxy passthrough stays, so
    // the proxy variables of podman's process reach the container beside
    // the list, as in 0.10; a proxy user keeps the proxy in the session.
    let args = argv::args(&s.stream(s.parts()));
    assert!(
        !args.iter().any(|a| a.starts_with("--http-proxy")),
        "{args:?}"
    );
    // No ntsync variable: Proton decides (T-RUN-17).
    assert!(
        !env.keys()
            .any(|k| k.to_ascii_lowercase().contains("ntsync"))
    );

    // A variable the session does not take, and one the host sets itself,
    // are refused for a sandbox.
    for (key, value) in [
        ("FOO", "1"),
        ("PS_SESSION", "stream-b"),
        ("PS_DATA_DIR", "/elsewhere"),
        ("PS_HDR", "x"),
    ] {
        let mut parts = s.parts();
        parts.env.insert(key.into(), value.into());
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{key}: {e}");
        assert!(e.detail.contains(key), "{e}");
    }
    let mut parts = s.parts();
    parts.env.insert("BAD-NAME".into(), "1".into());
    assert_eq!(s.refused(parts).code, Code::Invalid);

    // The runtime session takes a diagnostic variable (`runtime start
    // --env`), never one the host sets.
    let home = dir(&s.root().join("runtime-home"));
    let wait = BTreeMap::from([("PS_GAMESCOPE_WAIT_S".into(), "30".into())]);
    let spec = s
        .gather(
            &Sid::RUNTIME,
            Mode::Shell,
            Parts::runtime(home.clone(), wait),
        )
        .unwrap();
    assert_eq!(env_of(&argv::args(&spec))["PS_GAMESCOPE_WAIT_S"], "30");
    let host = BTreeMap::from([("STEAM_COMPAT_MOUNTS".into(), "/".into())]);
    let e = s
        .gather_bare(&Sid::RUNTIME, Mode::Shell, Parts::runtime(home, host))
        .unwrap_err();
    assert_eq!(e.code, Code::Invalid);
}

#[test]
fn test_log_driver_is_pinned() {
    covers!("F-RUN-01");
    for mode in [Mode::Stream, Mode::Healthcheck, Mode::Shell] {
        let s = scene("intel");
        let args = argv::args(&s.gather(&sid("stream-a"), mode, Parts::default()).unwrap());
        let image = args.len() - 2;
        let at: Vec<usize> = (0..image)
            .filter(|&i| args[i].starts_with("--log-driver"))
            .collect();
        assert_eq!(at.len(), 1, "{args:?}");
        assert_eq!(args[at[0]], "--log-driver=journald");
        assert!(!args.iter().any(|a| a == "--log-opt"));
    }
}

#[test]
fn test_home_cache_folder_is_not_bound_over() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let args = argv::args(&s.stream(s.parts()));
    for dest in dests(&args) {
        assert!(
            !Path::new(&dest).starts_with("/home/player/.cache"),
            "{dest}"
        );
    }
    let file = s.root().join("data/own/thumb.png");
    put(&file, b"");
    for dest in [
        "/home/player/.cache/podstage",
        "/home/player/.cache/podstage/thumb.png",
        "/home/player/.cache/../.cache/podstage/client-mode",
        "/home/player",
        "/home",
        "/run/podstage/session.json",
    ] {
        let mut parts = s.parts();
        parts.binds.push(Bind {
            host: file.clone(),
            dest: dest.into(),
            read_only: true,
        });
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{dest}: {e}");
    }
}

/// T-RUN-12: the session start probes `RunSpec::ports` and `args`
/// publishes that same list, each port once: a port pasta binds was
/// probed, and a held one is named before podman runs.
#[test]
fn test_published_ports_are_the_probed_ports() {
    covers!("T-RUN-12", "F-HST-09");
    let held = TcpListener::bind("[::]:0").unwrap();
    let tcp = Port {
        proto: Proto::Tcp,
        port: held.local_addr().unwrap().port(),
    };
    let udp = Port {
        proto: Proto::Udp,
        port: UdpSocket::bind("[::]:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port(),
    };
    let s = scene("amd");
    let mut parts = s.parts();
    parts.ports = vec![tcp, udp, tcp];
    let spec = s.stream(parts);
    assert_eq!(spec.ports, [tcp, udp]);
    let args = argv::args(&spec);
    // pasta's map-guest address pinned to the value `session.json` hands
    // the streamer: a client on the host reaches RTSP from it.
    assert_eq!(argv::MAP_GUEST_ADDR.to_string(), "169.254.1.2");
    assert_eq!(
        values(&args, "--network"),
        [format!("pasta:--map-guest-addr,{}", argv::MAP_GUEST_ADDR)]
    );
    let published: Vec<String> = [tcp, udp]
        .iter()
        .map(|p| format!("{0}:{0}/{1}", p.port, p.proto.as_str()))
        .collect();
    assert_eq!(values(&args, "-p"), published);
    let e = ports::probe_on(&SystemProcs::new(), &spec.ports, Duration::ZERO).unwrap_err();
    assert_eq!(e.code, Code::PortBusy, "{e}");
    assert_eq!(e.extra["port"], u64::from(tcp.port));
}

/// `Parts::runtime` is the one way to the runtime session's HOME and its
/// wide environment rule, built by the local `runtime start` only. A sid
/// `_runtime` from anywhere else (a request: `Sid`'s `Deserialize` takes
/// it) is refused.
#[test]
fn test_runtime_session_is_built_by_the_local_runtime_start_only() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let home = dir(&s.root().join("runtime-home"));
    let parts = Parts::runtime(home.clone(), BTreeMap::new());
    let spec = s.gather(&Sid::RUNTIME, Mode::Shell, parts).unwrap();
    let args = argv::args(&spec);
    assert_eq!(values(&args, "--name"), ["podstage-session-_runtime"]);
    assert!(args.contains(&"-it".to_owned()));
    assert!(values(&args, "-v").contains(&format!("{}:/home/player", home.display())));
    assert_eq!(args.last().unwrap(), "shell");

    // `_runtime` without the marker, as a request would spell it.
    let asked: Sid = serde_json::from_str("\"_runtime\"").unwrap();
    assert_eq!(asked, Sid::RUNTIME);
    for parts in [Parts::default(), s.parts()] {
        let e = s.gather_bare(&asked, Mode::Stream, parts).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{e}");
    }
    // The marker for a sandbox, and a sandbox that is not configured.
    let e = s.refused(Parts::runtime(home, BTreeMap::new()));
    assert_eq!(e.code, Code::Invalid, "{e}");
    let e = s
        .gather_bare(&sid("stream-c"), Mode::Stream, Parts::default())
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

/// podman refuses a slice as the parent under cgroupfs: no start at all.
#[test]
fn test_only_the_systemd_cgroup_manager_gets_the_slice() {
    covers!("F-RUN-01");
    for (manager, want) in [
        (Some("systemd"), true),
        (Some("cgroupfs"), false),
        (None, false),
    ] {
        let s = scene("amd");
        script_managed(&s.w.fake, s.root(), false, manager);
        let spec = s
            .gather_bare(&sid("stream-a"), Mode::Stream, Parts::default())
            .unwrap();
        let args = argv::args(&spec);
        let parent = args.iter().position(|a| a == "--cgroup-parent");
        assert_eq!(
            parent.map(|at| args[at + 1].as_str()),
            want.then_some("podstage.slice"),
            "{manager:?}"
        );
        // A containers.conf that disables cgroups would leave the
        // container in conmon's, among the forwarders.
        assert_eq!(
            args.iter().any(|a| a == "--cgroups=enabled"),
            want,
            "{manager:?}"
        );
    }
}
