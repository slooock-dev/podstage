//! What a session runs and gets from the host: no passed descriptor, the
//! host binary bound read-only outside the HOME that the entrypoint's
//! watcher and every `podman exec` run, and the folders of the host's own
//! containers no session sees.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use podstage_core::games::mounts::Cause;
use podstage_core::podman::argv::{self, Bind, Mode, Parts};
use podstage_core::saves::host as save_host;
use podstage_core::saves::reconcile::{self, SESSION_BIN};
use podstage_core::session::files;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

use super::scene::{dests, dir, env_of, mounts, put, scene, values};
use podstage_testkit::fake_run::{ANY, ran};

/// Where the host binds its binary in every session.
const EXEC_TARGET: &str = "/run/podstage-bin/podstage";

/// A session hears pads through inotify: no descriptor beside stdio goes
/// into a container, and no variable names one.
#[test]
fn test_session_args_pass_no_descriptor() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let home = dir(&s.root().join("runtime-home"));
    let runtime = |mode| {
        let parts = Parts::runtime(home.clone(), Default::default());
        s.gather(&Sid::RUNTIME, mode, parts).unwrap()
    };
    for spec in [
        s.stream(s.parts()),
        runtime(Mode::Healthcheck),
        runtime(Mode::Shell),
    ] {
        let args = argv::args(&spec);
        assert!(values(&args, "--preserve-fds").is_empty(), "{args:?}");
        assert!(values(&args, "--preserve-fd").is_empty(), "{args:?}");
        assert!(!env_of(&args).contains_key("PS_UDEV_FD"), "{args:?}");
    }
}

#[test]
fn test_exec_binary_is_bound_read_only_outside_home() {
    covers!("F-RUN-01");
    let mut s = scene("amd");
    let bin = s.w.ctx.paths.session_binary();
    let home = s.w.homes().join("stream-a");
    assert!(!bin.starts_with(&home));
    assert_eq!(SESSION_BIN, EXEC_TARGET);

    // Every mode binds it read-only at the one target, outside the HOME.
    let runtime_home = dir(&s.root().join("runtime-home"));
    let specs = [
        s.stream(s.parts()),
        s.gather(
            &Sid::RUNTIME,
            Mode::Healthcheck,
            Parts::runtime(runtime_home.clone(), Default::default()),
        )
        .unwrap(),
        s.gather(
            &Sid::RUNTIME,
            Mode::Shell,
            Parts::runtime(runtime_home, Default::default()),
        )
        .unwrap(),
    ];
    for spec in &specs {
        let args = argv::args(spec);
        let want = format!("{}:{EXEC_TARGET}:ro", bin.display());
        let binds: Vec<String> = values(&args, "-v")
            .into_iter()
            .filter(|v| v.contains(EXEC_TARGET))
            .collect();
        assert_eq!(binds, [want], "{:?}", spec.mode);
        assert!(!EXEC_TARGET.starts_with("/home/"));
    }

    // No bind or row a caller names reaches the binary's folder: a
    // session that could write it would choose what `podman exec` runs.
    let folder = bin.parent().unwrap().to_path_buf();
    put(&bin, b"\x7fELF");
    for host in [bin.clone(), folder.clone()] {
        let mut parts = Parts::default();
        parts.binds.push(Bind {
            host: host.clone(),
            dest: PathBuf::from("/run/podstage-saves/x"),
            read_only: false,
        });
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{}: {e}", host.display());
    }
    let spec = s.stream(mounts(&[(&folder, true)]));
    assert_eq!(spec.left_out.len(), 1, "{:?}", spec.left_out);
    assert!(!dests(&argv::args(&spec)).contains(&folder.display().to_string()));

    // Every start copies the running program there: 0755, through a
    // rename, and only when it differs (a running session keeps its
    // inode).
    let exe = s.root().join("build/podstage");
    put(&exe, b"build one");
    s.w.ctx.paths.exe = Some(exe.clone());
    fs::remove_file(&bin).unwrap();
    files::stage_session_binary(&s.w.ctx).unwrap();
    assert_eq!(fs::read(&bin).unwrap(), b"build one");
    let meta = fs::metadata(&bin).unwrap();
    assert_eq!(meta.permissions().mode() & 0o7777, 0o755);
    files::stage_session_binary(&s.w.ctx).unwrap();
    assert_eq!(fs::metadata(&bin).unwrap().ino(), meta.ino(), "unchanged");
    put(&exe, b"build two");
    files::stage_session_binary(&s.w.ctx).unwrap();
    assert_eq!(fs::read(&bin).unwrap(), b"build two");
    assert_ne!(fs::metadata(&bin).unwrap().ino(), meta.ino(), "renamed");
    assert!(!folder.join("podstage.tmp").exists());
}

/// Every `podman exec` of the host runs the read-only binary: the final
/// and the explicit reconcile, and the engine's resolve and restore.
#[test]
fn test_every_exec_uses_the_read_only_binary() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let container = "podstage-session-stream-a";
    let vault = Path::new("/srv/data/saves/stream-a/demo-racer");
    let exec = |tail: &[&str]| {
        let mut argv = vec!["podman", "exec", "-u", ANY, "--", container, EXEC_TARGET];
        argv.extend_from_slice(tail);
        argv.iter()
            .map(|a| (*a).to_owned())
            .collect::<Vec<String>>()
    };
    let roots = [vault.to_path_buf()];
    let calls = [
        exec(&["saves", "reconcile", vault.to_str().unwrap(), "--final"]),
        exec(&["saves", "resolve", vault.to_str().unwrap(), "host"]),
        exec(&["saves", "restore", vault.to_str().unwrap(), "snap-1"]),
    ];
    for call in &calls {
        let argv: Vec<&str> = call.iter().map(String::as_str).collect();
        s.w.fake.expect(&argv, ran(0, ""));
    }
    reconcile::exec(&s.w.ctx, container, reconcile::argv(&roots, &[], true)).unwrap();
    save_host::engine(&s.w.ctx, container, "resolve", vault, "host").unwrap();
    save_host::engine(&s.w.ctx, container, "restore", vault, "snap-1").unwrap();
    s.w.fake.finish();
    assert_eq!(reconcile::argv(&roots, &[], false)[0], EXEC_TARGET);
}

/// The head's socket folder reaches the head container only. A
/// session that saw it could pair devices and answer launches.
#[test]
fn test_session_args_never_mount_the_head_socket_folder() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let socket = s.w.ctx.paths.head_socket();
    let folder = dir(socket.parent().unwrap());
    let identity = dir(&s.w.ctx.paths.identity_dir());
    let spot = |args: &[String]| {
        let text = args.join("\n");
        assert!(!text.contains("/run/podstage-head"), "{text}");
        assert!(!text.contains(folder.to_str().unwrap()), "{text}");
        assert!(!text.contains(identity.to_str().unwrap()), "{text}");
    };
    spot(&argv::args(&s.stream(s.parts())));
    let home = dir(&s.root().join("runtime-home"));
    for mode in [Mode::Healthcheck, Mode::Shell] {
        let spec = s
            .gather(
                &Sid::RUNTIME,
                mode,
                Parts::runtime(home.clone(), Default::default()),
            )
            .unwrap();
        spot(&argv::args(&spec));
    }

    // Named by a caller, as a bind source or a row, it is refused or left
    // out, also the folder that holds it.
    for host in [
        folder.clone(),
        identity.clone(),
        folder.parent().unwrap().to_path_buf(),
    ] {
        let mut parts = Parts::default();
        parts.binds.push(Bind {
            host: host.clone(),
            dest: PathBuf::from("/run/podstage-saves/x"),
            read_only: true,
        });
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{}: {e}", host.display());
        let spec = s.stream(mounts(&[(&host, false)]));
        assert_eq!(spec.left_out.len(), 1, "{}", host.display());
        spot(&argv::args(&spec));
    }
}

/// The app sees its share dir read-only but for `app` (the streamer's
/// sandbox binds). Named by a caller, as a bind source or a row, the
/// shares folder, a share dir or a folder in one is refused or left out:
/// mounted, it would hand the app a writable path around that view, and
/// the share dirs of the other sessions.
#[test]
fn test_session_args_never_mount_the_shares_folder() {
    covers!("F-RUN-01");
    let s = scene("amd");
    let shares = s.w.ctx.paths.shares_dir();
    let own = dir(&s.w.ctx.paths.share_dir(&Sid::parse("stream-a").unwrap()));
    let app = dir(&own.join("app"));
    let other = dir(&s.w.ctx.paths.share_dir(&Sid::parse("stream-b").unwrap()));
    for host in [shares.clone(), own, app, other] {
        let mut parts = Parts::default();
        parts.binds.push(Bind {
            host: host.clone(),
            dest: PathBuf::from("/run/podstage-saves/x"),
            read_only: false,
        });
        let e = s.refused(parts);
        assert_eq!(e.code, Code::Invalid, "{}: {e}", host.display());
        assert!(e.detail.contains(shares.to_str().unwrap()), "{e}");
        let spec = s.stream(mounts(&[(&host, true)]));
        let left: Vec<_> = spec.left_out.iter().map(|l| (&l.path, &l.cause)).collect();
        assert_eq!(left, [(&host, &Cause::OwnFolder(shares.clone()))]);
    }
}
