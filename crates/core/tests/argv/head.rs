//! The `podman run` arguments of the host's own containers from the
//! session image: the head, the GPU probe and the identity's one run.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use podstage_core::podman::argv::{
    self, CAPS_TARGET, IDENTITY_TARGET, Listen, Mode, Parts, SOCKET_TARGET,
};
use podstage_proto::Code;
use podstage_testkit::covers;

use super::scene::{CTK, dir, put, scene, sid, values};
use podstage_testkit::fake_run::ran;

/// The arguments after the mode.
fn after_mode<'a>(args: &'a [String], mode: &str) -> &'a [String] {
    let at = args.iter().position(|a| a == mode).unwrap();
    &args[at + 1..]
}

#[test]
fn test_head_args_have_host_network_and_no_device_or_gpu() {
    covers!("F-RUN-01");
    // NVIDIA: the vendor whose sessions get the most GPU flags.
    let mut s = scene("nvidia");
    let paths = &s.w.ctx.paths;
    let identity = dir(&paths.identity_dir());
    let caps = paths.caps_file();
    let socket = paths.head_socket();
    let folder = socket.parent().unwrap().to_path_buf();

    // Without the identity folder or the caps file nothing runs: podman
    // would create either empty.
    let e = argv::head(&s.w.ctx, &s.w.cfg(), true, Listen::Lan).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains(caps.to_str().unwrap()), "{e}");
    put(&caps, b"{\"codecs\":1,\"hdr\":false,\"pyrowave\":false}\n");
    fs::remove_dir(&identity).unwrap();
    let e = argv::head(&s.w.ctx, &s.w.cfg(), true, Listen::Lan).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{e}");
    assert!(e.detail.contains(identity.to_str().unwrap()), "{e}");
    assert!(!identity.exists(), "a refusal creates nothing");
    dir(&identity);

    let args = argv::head(&s.w.ctx, &s.w.cfg(), true, Listen::Lan).unwrap();
    assert!(s.w.fake.calls().is_empty(), "no podman or nvidia-ctk call");
    assert_eq!(&args[..3], ["run", "-d", "--rm"]);
    assert_eq!(values(&args, "--name")[0], "podstage-host");
    assert_eq!(
        values(&args, "--label"),
        ["io.podstage.head=1", "io.podstage.instance="]
    );
    assert_eq!(values(&args, "--network"), ["host"]);
    assert_eq!(values(&args, "--cgroup-parent"), ["podstage.slice"]);
    for flag in ["--read-only", "--log-driver=journald", "--userns=keep-id"] {
        assert!(args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }
    for absent in [
        "--device",
        "--cdi-spec-dir",
        "--preserve-fds",
        "--replace",
        "-p",
    ] {
        assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
    }
    let text = args.join("\n");
    assert!(!text.contains("/dev"), "{text}");
    assert!(!text.contains("nvidia"), "{text}");
    assert_eq!(
        values(&args, "-v"),
        [
            format!("{}:{IDENTITY_TARGET}:ro", identity.display()),
            format!("{}:{SOCKET_TARGET}", folder.display()),
            format!("{}:{CAPS_TARGET}:ro", caps.display()),
        ]
    );
    // The flags name exactly the mounted paths: the entrypoint checks
    // those, and a flag beside them acts on the container's own layer.
    let image = args.iter().position(|a| a == "head").unwrap() - 1;
    assert_eq!(args[image], "localhost/podstage-session:latest");
    assert_eq!(
        after_mode(&args, "head"),
        [
            "--identity",
            IDENTITY_TARGET,
            "--socket",
            &format!("{SOCKET_TARGET}/head.sock"),
            "--port-base",
            "47989",
            "--name",
            "podstage",
            "--caps",
            CAPS_TARGET,
        ]
    );
    assert_eq!(IDENTITY_TARGET, "/run/podstage-head/identity");
    assert_eq!(SOCKET_TARGET, "/run/podstage-head/sock");
    // The socket's folder is made private.
    let mode = fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);

    // Closed: the same head without a network, and nothing else differs.
    let mut closed = argv::head(&s.w.ctx, &s.w.cfg(), true, Listen::Closed).unwrap();
    assert_eq!(values(&closed, "--network"), ["none"]);
    let at = closed.iter().position(|a| a == "none").unwrap();
    closed[at] = "host".to_owned();
    assert_eq!(closed, args);

    // Another instance and the config's name and port base.
    s.w.ctx.paths.instance = "dev".into();
    s.config("[host]\nname = \"podstage\"\nport_base = 48100\n");
    dir(&s.w.ctx.paths.identity_dir());
    put(s.w.ctx.paths.caps_file(), b"{}");
    let args = argv::head(&s.w.ctx, &s.w.cfg(), true, Listen::Lan).unwrap();
    assert_eq!(values(&args, "--name")[0], "podstage-host-dev");
    assert!(args.contains(&"io.podstage.instance=dev".to_owned()));
    assert_eq!(values(&args, "--port-base"), ["48100"]);
    assert_eq!(
        args[args.iter().position(|a| a == "head").unwrap() - 1],
        "localhost/podstage-session-dev:latest"
    );
}

#[test]
fn test_caps_args_carry_the_session_gpu_flags() {
    covers!("F-RUN-01");
    for vendor in ["nvidia", "amd", "intel"] {
        let s = scene(vendor);
        let nvidia = vendor == "nvidia";
        let session = argv::args(&s.stream(s.parts()));
        if nvidia {
            s.w.fake.expect_with(CTK, ran(0, ""), |cmd| {
                fs::write(cmd.args.last().unwrap(), "cdiVersion: 0.5.0\n").unwrap();
            });
        }
        let args = argv::caps(&s.w.ctx).unwrap();
        s.w.fake.finish();
        assert_eq!(
            values(&args, "--device"),
            values(&session, "--device"),
            "{vendor}"
        );
        assert_eq!(
            values(&args, "--cdi-spec-dir"),
            values(&session, "--cdi-spec-dir"),
            "{vendor}"
        );
        assert_eq!(values(&args, "--cdi-spec-dir").len(), usize::from(nvidia));
        let run = args.iter().position(|a| a == "run").unwrap();
        assert_eq!(args[run + 1], "--rm", "{vendor}");
        assert_eq!(values(&args, "--network"), ["none"], "{vendor}");
        assert!(values(&args, "-v").is_empty(), "no host folder: {args:?}");
        assert!(!args.iter().any(|a| a == "-d"), "foreground: {args:?}");
        assert_eq!(
            args[args.len() - 2..],
            ["localhost/podstage-session:latest", "caps"]
        );
    }
}

#[test]
fn test_identity_args_mount_only_the_identity_dir() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let identity = s.w.ctx.paths.identity_dir();
    assert!(!identity.exists());
    let args = argv::identity_new(&s.w.ctx).unwrap();
    assert!(s.w.fake.calls().is_empty());
    // The folder exists, private, before the run: podman would make it
    // with its own mode, and `identity new` writes only into it.
    for folder in [&identity, &s.w.ctx.paths.host_dir()] {
        let mode = fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{}", folder.display());
    }
    assert_eq!(
        values(&args, "-v"),
        [format!("{}:{IDENTITY_TARGET}", identity.display())]
    );
    for flag in ["--rm", "--read-only"] {
        assert!(args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }
    assert_eq!(values(&args, "--network"), ["none"]);
    for absent in ["--device", "--cdi-spec-dir", "-d", "--preserve-fds"] {
        assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
    }
    assert_eq!(
        after_mode(&args, "identity"),
        ["new", "--dir", IDENTITY_TARGET]
    );
    // An identity in place stays: `identity new` refuses a folder with
    // anything in it.
    put(identity.join("cert.pem"), b"kept");
    argv::identity_new(&s.w.ctx).unwrap();
    assert_eq!(fs::read(identity.join("cert.pem")).unwrap(), b"kept");
}

/// A `podman run` of a missing image pulls its name from a registry.
#[test]
fn test_head_and_session_runs_never_pull() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let paths = &s.w.ctx.paths;
    dir(&paths.identity_dir());
    put(paths.caps_file(), b"{}");
    let mut runs = vec![
        argv::head(&s.w.ctx, &s.w.cfg(), true, Listen::Lan).unwrap(),
        argv::caps(&s.w.ctx).unwrap(),
        argv::identity_new(&s.w.ctx).unwrap(),
    ];
    for mode in [Mode::Stream, Mode::Healthcheck, Mode::Shell] {
        let spec = s.gather(&sid("stream-a"), mode, Parts::default()).unwrap();
        runs.push(argv::args(&spec));
    }
    for args in runs {
        let run = args.iter().position(|a| a == "run").unwrap();
        let image = args
            .iter()
            .position(|a| a.starts_with("localhost/"))
            .unwrap();
        let pull = args.iter().position(|a| a == "--pull=never");
        assert!(pull.is_some_and(|p| run < p && p < image), "{args:?}");
    }
}
