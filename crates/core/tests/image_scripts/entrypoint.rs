//! `entrypoint.sh`: the modes, the runtime dir, the save watcher, the
//! share dir it cleans, and the development variant's stream host.

use super::*;

/// The read-only binary, never the HOME copy: that one is the session's to
/// change, and the healthcheck runs outside the app sandbox.
#[test]
fn test_healthcheck_mode_execs_the_read_only_binary() {
    let scene = Scene::new();
    scene.recorder(EXEC, "podstage", 7);
    scene.recorder(STAGED, "copy", 0);
    let run = scene.run("entrypoint.sh", &["healthcheck", "--extra"]);
    assert!(scene.recorded("copy").is_none(), "the HOME copy ran");
    let (pid, args) = scene
        .recorded("podstage")
        .expect("the read-only binary ran");
    assert_eq!(args, ["healthcheck", "--extra"]);
    assert_eq!(
        pid, run.pid,
        "exec, not a child: the binary takes the script's place under the init"
    );
    assert_eq!(run.code, Some(7), "its exit status is the container's");
}

/// The healthcheck and the stream mode's watcher run the read-only binary,
/// also with an executable HOME copy in place.
#[test]
fn test_mode_without_an_executable_binary_names_its_path() {
    for (mode, binary) in [("healthcheck", EXEC), ("stream", EXEC)] {
        for executable in [None, Some(false)] {
            let scene = Scene::new();
            scene.host(0);
            scene.recorder(STAGED, "podstage", 0);
            if executable.is_some() {
                fs::create_dir_all(scene.path(binary).parent().expect("parent")).expect("dir");
                fs::write(scene.path(binary), "#!/bin/sh\nexit 0\n").expect("binary");
                fs::set_permissions(scene.path(binary), fs::Permissions::from_mode(0o644))
                    .expect("chmod");
            }
            let _sock = scene.fill_share();
            let run = scene.run("entrypoint.sh", &[mode]);
            let case = format!("{mode}, {executable:?}");
            assert_eq!(run.code, Some(1), "{case}: {}", run.stderr);
            assert_eq!(run.stderr.lines().count(), 1, "{case}: {}", run.stderr);
            assert!(
                run.stderr
                    .contains(&scene.path(binary).display().to_string()),
                "{case}: {}",
                run.stderr
            );
            assert!(scene.recorded("host").is_none(), "{case}");
            assert!(scene.recorded("podstage").is_none(), "{case}");
            assert!(
                scene.path("share").join(OWN).exists(),
                "{case} changes nothing"
            );
            assert!(!scene.path("runtime").exists(), "{case} changes nothing");
        }
    }
}

#[test]
fn test_shell_mode_execs_bash_with_its_arguments() {
    let scene = Scene::new();
    scene.recorder("bin/bash", "bash", 0);
    let run = scene.run("entrypoint.sh", &["shell", "-c", "echo two words"]);
    let (pid, args) = scene.recorded("bash").expect("bash ran");
    assert_eq!(args, ["-c", "echo two words"]);
    assert_eq!(pid, run.pid, "exec, not a child");
    assert_eq!(run.code, Some(0), "{}", run.stderr);
}

#[test]
fn test_runtime_dir_is_created_private_before_the_mode_runs() {
    let scene = Scene::new();
    scene.recorder("bin/bash", "bash", 0);
    let run = scene.run("entrypoint.sh", &["shell"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let meta = fs::metadata(scene.path("runtime")).expect("runtime dir created");
    assert!(meta.is_dir());
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
}

#[test]
fn test_runtime_dir_falls_back_to_xdg_uid_in_tmpdir() {
    let scene = Scene::new();
    fs::write(scene.path("file"), "").expect("file");
    let rec = scene.path("record");
    scene.exe(
        "bin/bash",
        &format!("echo \"$XDG_RUNTIME_DIR\" > '{}/xdg'\n", rec.display()),
    );
    let run = scene.run_env(
        "entrypoint.sh",
        &["shell"],
        &[("XDG_RUNTIME_DIR", scene.path("file/run"))],
    );
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let uid = Command::new("id").arg("-u").output().expect("id -u").stdout;
    let uid = String::from_utf8_lossy(&uid).trim().to_string();
    let want = scene.path(&format!("tmp/xdg-{uid}"));
    let got = fs::read_to_string(scene.path("record/xdg")).expect("bash ran");
    assert_eq!(got.trim(), want.display().to_string());
    let meta = fs::metadata(&want).expect("fallback created");
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
}

#[test]
fn test_runtime_dir_that_cannot_be_made_ends_the_mode() {
    let scene = Scene::new();
    fs::write(scene.path("file"), "").expect("file");
    scene.recorder("bin/bash", "bash", 0);
    let _sock = scene.fill_share();
    let run = scene.run_env(
        "entrypoint.sh",
        &["shell"],
        &[
            ("XDG_RUNTIME_DIR", scene.path("file/run")),
            ("TMPDIR", scene.path("file/tmp")),
        ],
    );
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert_eq!(run.stderr.lines().count(), 1, "{}", run.stderr);
    assert!(run.stderr.contains("error"), "{}", run.stderr);
    assert!(scene.recorded("bash").is_none(), "the mode never ran");
}

#[test]
fn test_unknown_mode_fails_with_usage() {
    let cases: [&[&str]; 3] = [&["desktop"], &["Shell", "-c", "true"], &[]];
    for args in cases {
        let scene = Scene::new();
        scene.recorder(STAGED, "podstage", 0);
        scene.recorder("bin/bash", "bash", 0);
        let _sock = scene.fill_share();
        let run = scene.run("entrypoint.sh", args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.stderr);
        assert!(
            run.stderr.contains("usage: podstage-entrypoint"),
            "{args:?}: {}",
            run.stderr
        );
        for mode in ["healthcheck", "shell", "stream", "head", "caps", "identity"] {
            assert!(run.stderr.contains(mode), "{args:?} names {mode}");
        }
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        assert!(scene.recorded("podstage").is_none(), "{args:?}");
        assert!(scene.recorded("bash").is_none(), "{args:?}");
        assert!(
            scene.path("share").join(OWN).exists(),
            "{args:?} changes nothing"
        );
        assert!(!scene.path("runtime").exists(), "{args:?} changes nothing");
    }
}

/// The modes that run the stream host, with the arguments the host passes.
const HOST_MODES: [(&str, &[&str]); 4] = [
    ("stream", &[]),
    (
        "head",
        &[
            "--identity",
            "/run/podstage-head/identity",
            "--socket",
            "/run/podstage-head/sock/head.sock",
            "--port-base",
            "52000",
        ],
    ),
    ("caps", &[]),
    ("identity", &["new", "--dir", "/run/podstage-head/identity"]),
];

#[test]
fn test_host_modes_without_the_stream_host_fail_naming_it() {
    for (mode, args) in HOST_MODES {
        for executable in [None, Some(false)] {
            let scene = Scene::new();
            scene.staged_watcher(0);
            fs::create_dir_all(scene.path(HEAD).join("identity")).expect("identity mount");
            if executable.is_some() {
                fs::create_dir_all(scene.path(HOST).parent().expect("parent")).expect("dir");
                fs::write(scene.path(HOST), "#!/bin/sh\nexit 0\n").expect("host");
                fs::set_permissions(scene.path(HOST), fs::Permissions::from_mode(0o644))
                    .expect("chmod");
            }
            let _sock = scene.fill_share();
            let argv: Vec<&str> = [mode].into_iter().chain(args.iter().copied()).collect();
            let run = scene.run("entrypoint.sh", &argv);
            let case = format!("{mode}, {executable:?}");
            assert_eq!(run.code, Some(1), "{case}: {}", run.stderr);
            let lines: Vec<&str> = run.stderr.lines().collect();
            assert_eq!(lines.len(), 1, "{case}: one line: {}", run.stderr);
            assert!(
                lines[0].contains(&scene.path(HOST).display().to_string()),
                "{case}: {}",
                lines[0]
            );
            // The host's detail of a died session is the last journal line
            // that matches `error`.
            assert!(lines[0].contains("error"), "{case}: {}", lines[0]);
            assert!(run.stdout.is_empty(), "{case}: {}", run.stdout);
            assert!(scene.calls("staged").is_empty(), "{case}: no watcher");
            assert!(
                scene.path("share").join(OWN).exists(),
                "{case}: a refused start changes nothing"
            );
            assert!(!scene.path("runtime").exists(), "{case}: no runtime dir");
        }
    }
}

#[test]
fn test_stream_mode_execs_the_host_session_after_starting_the_watcher() {
    podstage_testkit::covers!("F-SAV-05");
    // No arguments: the session reads the file the host wrote into the
    // share dir. Arguments replace that default.
    let cases: [&[&str]; 2] = [&[], &["--flag", "two words"]];
    for args in cases {
        let scene = Scene::new();
        scene.staged_watcher(0);
        // The HOME copy is the session's to change: the watcher never runs it.
        scene.recorder(STAGED, "podstage", 0);
        scene.host(1);
        let _sock = scene.fill_share();
        let argv: Vec<&str> = ["stream"].into_iter().chain(args.iter().copied()).collect();
        let run = scene.run("entrypoint.sh", &argv);
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
        let want: Vec<String> = if args.is_empty() {
            let config = scene.path("share").join("session.json");
            vec![
                "session".into(),
                "--config".into(),
                config.display().to_string(),
            ]
        } else {
            ["session"]
                .iter()
                .chain(args)
                .map(|a| a.to_string())
                .collect()
        };
        let (pid, got) = scene.recorded("host").expect("the stream host ran");
        assert_eq!(got, want, "{args:?}");
        assert_eq!(pid, run.pid, "{args:?}: exec, not a child");
        assert!(
            scene.path("record/host.saw").exists(),
            "{args:?}: the watcher ran while the host did"
        );
        assert_eq!(
            scene.calls("staged").first().map(String::as_str),
            Some("saves watch")
        );
        assert!(scene.recorded("podstage").is_none(), "the HOME copy ran");
        assert!(!scene.path("share").join(OWN).exists(), "{OWN} removed");
        scene.assert_others_kept("stream");
        let meta = fs::metadata(scene.path("runtime")).expect("runtime dir");
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    }
}

#[test]
fn test_watcher_restarts_after_it_exits() {
    podstage_testkit::covers!("F-SAV-05");
    let scene = Scene::new();
    scene.staged_watcher(3);
    scene.host(3);
    let run = scene.run("entrypoint.sh", &["stream"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(scene.path("record/host.saw").exists(), "three watcher runs");
    let calls = scene.calls("staged");
    assert!(calls.len() >= 3, "{calls:?}");
    assert!(calls.iter().all(|c| c == "saves watch"), "{calls:?}");
    let log = fs::read_to_string(scene.path("runtime/saves-watch.log")).expect("watch log");
    assert!(log.contains("watch out"), "the watcher's output: {log}");
    let restarts = log
        .lines()
        .filter(|l| l.contains("saves watch exited with 3"))
        .count();
    assert!(restarts >= 2, "one line per restart: {log}");
    assert!(
        run.stderr.is_empty(),
        "the loop logs to its file: {}",
        run.stderr
    );
}

#[test]
fn test_head_and_identity_refuse_without_the_identity_mount() {
    for (mode, args) in [HOST_MODES[1], HOST_MODES[3]] {
        // No head folder, no identity folder in it, a file in its place.
        for setup in ["none", "head only", "file"] {
            let scene = Scene::new();
            scene.recorder(HOST, "host", 0);
            match setup {
                "head only" => fs::create_dir_all(scene.path(HEAD)).expect("head"),
                "file" => {
                    fs::create_dir_all(scene.path(HEAD)).expect("head");
                    fs::write(scene.path(HEAD).join("identity"), "").expect("file");
                }
                _ => {}
            }
            let _sock = scene.fill_share();
            let argv: Vec<&str> = [mode].into_iter().chain(args.iter().copied()).collect();
            let run = scene.run("entrypoint.sh", &argv);
            let case = format!("{mode}, {setup}");
            assert_eq!(run.code, Some(1), "{case}: {}", run.stderr);
            let lines: Vec<&str> = run.stderr.lines().collect();
            assert_eq!(lines.len(), 1, "{case}: {}", run.stderr);
            let mount = scene.path(HEAD).join("identity");
            assert!(
                lines[0].contains(&mount.display().to_string()),
                "{case}: {}",
                lines[0]
            );
            assert!(lines[0].contains("error"), "{case}: {}", lines[0]);
            assert!(
                scene.recorded("host").is_none(),
                "{case}: the host never ran"
            );
            assert!(
                scene.path("share").join(OWN).exists(),
                "{case} changes nothing"
            );
            assert!(!scene.path("runtime").exists(), "{case} changes nothing");
        }
    }
}

/// The head refuses without the socket folder the host mounts: its socket
/// would land in the container's own folder, where no service reaches it.
#[test]
fn test_head_refuses_without_the_socket_folder() {
    let (mode, args) = HOST_MODES[1];
    for setup in ["none", "file"] {
        let scene = Scene::new();
        scene.recorder(HOST, "host", 0);
        fs::create_dir_all(scene.path(HEAD).join("identity")).expect("identity mount");
        if setup == "file" {
            fs::write(scene.path(HEAD).join("sock"), "").expect("file");
        }
        let _sock = scene.fill_share();
        let argv: Vec<&str> = [mode].into_iter().chain(args.iter().copied()).collect();
        let run = scene.run("entrypoint.sh", &argv);
        assert_eq!(run.code, Some(1), "{setup}: {}", run.stderr);
        let lines: Vec<&str> = run.stderr.lines().collect();
        assert_eq!(lines.len(), 1, "{setup}: {}", run.stderr);
        let mount = scene.path(HEAD).join("sock");
        assert!(
            lines[0].contains(&mount.display().to_string()),
            "{setup}: {}",
            lines[0]
        );
        assert!(lines[0].contains("error"), "{setup}: {}", lines[0]);
        assert!(
            scene.recorded("host").is_none(),
            "{setup}: the host never ran"
        );
        assert!(
            scene.path("share").join(OWN).exists(),
            "{setup} changes nothing"
        );
        assert!(!scene.path("runtime").exists(), "{setup} changes nothing");
    }
}

/// The paths the entrypoint checks are the ones the host's arguments
/// mount and name: a flag beside a checked path passes the check and acts
/// on the container's own layer.
#[test]
fn test_entrypoint_paths_are_the_host_args_paths() {
    use podstage_core::podman::argv::{HEAD_TARGET, IDENTITY_TARGET, SOCKET_TARGET};
    use podstage_core::saves::reconcile::SESSION_BIN;
    let text = fs::read_to_string(script("entrypoint.sh")).expect("entrypoint.sh");
    assert!(
        text.contains(&format!("head_dir=${{PS_HEAD_DIR:-{HEAD_TARGET}}}")),
        "the head folder's default"
    );
    assert_eq!(IDENTITY_TARGET, format!("{HEAD_TARGET}/identity"));
    assert_eq!(SOCKET_TARGET, format!("{HEAD_TARGET}/sock"));
    assert!(text.contains("\"$head_dir/identity\""));
    assert!(text.contains("\"$head_dir/sock\""));
    assert!(
        text.contains(&format!("bin=${{PS_EXEC_BIN:-{SESSION_BIN}}}")),
        "the read-only binary's default"
    );
}

#[test]
fn test_head_caps_and_identity_exec_the_host_with_their_arguments() {
    for (mode, args) in &HOST_MODES[1..] {
        let scene = Scene::new();
        // These modes need neither the staged binary nor the watcher.
        let rec = scene.path("record");
        scene.exe(
            HOST,
            &format!(
                "echo \"$$\" > '{rec}/host.pid'\n\
                 for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{rec}/host.args'\n\
                 echo '{{\"codecs\":1,\"hdr\":false,\"pyrowave\":false}}'\n\
                 exit 5\n",
                rec = rec.display()
            ),
        );
        fs::create_dir_all(scene.path(HEAD).join("identity")).expect("identity mount");
        fs::create_dir_all(scene.path(HEAD).join("sock")).expect("socket folder mount");
        let _sock = scene.fill_share();
        let argv: Vec<&str> = [*mode].into_iter().chain(args.iter().copied()).collect();
        let run = scene.run("entrypoint.sh", &argv);
        let (pid, got) = scene.recorded("host").expect("the host ran");
        assert_eq!(got, argv, "{mode}: the full flags as the host passed them");
        assert_eq!(pid, run.pid, "{mode}: exec, not a child");
        assert_eq!(
            run.code,
            Some(5),
            "{mode}: the host's exit is the container's"
        );
        // `caps` answers on stdout: nothing of the entrypoint goes there.
        assert_eq!(
            run.stdout, "{\"codecs\":1,\"hdr\":false,\"pyrowave\":false}\n",
            "{mode}"
        );
        assert!(run.stderr.is_empty(), "{mode}: {}", run.stderr);
        assert!(scene.calls("staged").is_empty(), "{mode}: no watcher");
        assert!(
            !scene.path("share").join(OWN).exists(),
            "{mode}: {OWN} removed"
        );
        scene.assert_others_kept(mode);
    }
}

#[test]
fn test_entrypoint_removes_only_its_own_share_files() {
    for mode in ["healthcheck", "shell"] {
        let scene = Scene::new();
        scene.recorder(EXEC, "podstage", 0);
        scene.recorder("bin/bash", "bash", 0);
        let _sock = scene.fill_share();
        let run = scene.run("entrypoint.sh", &[mode]);
        assert_eq!(run.code, Some(0), "{mode}: {}", run.stderr);
        assert!(
            !scene.path("share").join(OWN).exists(),
            "{mode}: {OWN} stays"
        );
        scene.assert_others_kept(mode);
    }
}

#[test]
fn test_start_without_a_share_dir_creates_none() {
    let scene = Scene::new();
    fs::remove_dir(scene.path("share")).expect("remove share dir");
    scene.recorder("bin/bash", "bash", 0);
    let run = scene.run("entrypoint.sh", &["shell"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    assert!(!scene.path("share").exists());
}

/// The development variant's stream host: the heredoc of
/// `Containerfile.fake` installed as `podstage-host`.
fn fake_host_wrapper() -> String {
    let text = fs::read_to_string(script("Containerfile.fake")).expect("Containerfile.fake");
    assert!(
        !text.lines().any(|l| l.starts_with("ENTRYPOINT")),
        "every mode of the variant goes through the main entrypoint"
    );
    let mut lines = text.lines().skip_while(|l| {
        !l.starts_with("COPY") || !l.contains("<<'EOF' /usr/local/bin/podstage-host")
    });
    assert!(lines.next().is_some(), "heredoc of the host wrapper");
    let body: Vec<&str> = lines.take_while(|l| *l != "EOF").collect();
    assert!(!body.is_empty(), "heredoc body");
    body.join("\n") + "\n"
}

#[test]
fn test_fake_variant_session_runs_the_fake_streamer_on_the_share_dir() {
    let body = fake_host_wrapper();
    // `session` with or without the entrypoint's default config: the fake
    // streamer on the share dir with the rest of the arguments.
    let cases: [&[&str]; 2] = [
        &["session", "--config", "/run/podstage/session.json"],
        &["session", "--die-after", "3"],
    ];
    for args in cases {
        let scene = Scene::new();
        scene.recorder("bin/fake-streamer", "fake", 0);
        let run = scene.run_sh(
            &["-c".into(), body.clone(), "podstage-host".into()],
            args,
            &[("PS_HOST_CONTRACT", PathBuf::from("4"))],
        );
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
        let (pid, got) = scene.recorded("fake").expect("the fake streamer ran");
        let mut want = vec!["--share", "/run/podstage", "--contract", "4"];
        if args.contains(&"--die-after") {
            want.extend(["--die-after", "3"]);
        }
        assert_eq!(got, want, "{args:?}");
        assert_eq!(pid, run.pid, "{args:?}: exec, not a child");
    }
    // Every other mode runs the image's own host, moved aside.
    let scene = Scene::new();
    scene.recorder("bin/fake-streamer", "fake", 0);
    let run = scene.run_sh(
        &["-c".into(), body, "podstage-host".into()],
        &["caps"],
        &[("PS_HOST_CONTRACT", PathBuf::from("4"))],
    );
    assert_ne!(run.code, Some(0));
    assert!(
        run.stderr.contains("/usr/local/lib/podstage/podstage-host"),
        "{}",
        run.stderr
    );
    assert!(scene.recorded("fake").is_none());
}

/// Runs `podstage-entrypoint launcher` with `launcher` as the launcher.
fn launcher_run(s: &Scene, launcher: &str) -> Run {
    s.run_env(
        "entrypoint.sh",
        &["launcher"],
        &[
            ("PS_LAUNCHER", s.path(launcher)),
            ("PS_LAUNCHER_RESTART_DELAY", PathBuf::from("0")),
        ],
    )
}

#[test]
fn wrapper_gives_up_after_five_starts_in_60_s() {
    podstage_testkit::covers!("F-IMG-06", "F-LCH-01", "R-LCH-09", "T-LCH-05");
    let s = Scene::new();
    let count = s.path("record/count");
    s.exe(
        "launcher/podstage-launcher",
        &format!("echo x >> '{}'\nexit 0\n", count.display()),
    );
    let run = launcher_run(&s, "launcher/podstage-launcher");
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    let starts = std::fs::read_to_string(&count).expect("starts");
    assert_eq!(
        starts.lines().count(),
        5,
        "exit 0 restarts too: {}",
        run.stderr
    );
    assert!(run.stderr.contains("giving up"), "{}", run.stderr);
}

#[test]
fn test_wrapper_gives_up_at_once_without_the_launcher() {
    podstage_testkit::covers!("R-LCH-09");
    let s = Scene::new();
    let run = launcher_run(&s, "launcher/missing");
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("launcher/missing"), "{}", run.stderr);
}
