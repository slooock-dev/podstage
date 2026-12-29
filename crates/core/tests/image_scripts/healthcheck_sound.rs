//! `healthcheck.sh`'s sound probe: PipeWire and WirePlumber, as the stream
//! host starts them for a session, come up without D-Bus and bind their
//! sockets.

use super::*;

/// The daemons the stream host starts for a session's sound: both have to
/// come up without D-Bus, or every stream of the image is silent.
#[test]
fn test_healthcheck_starts_the_sound_daemons_without_dbus() {
    podstage_testkit::covers!("F-DOC-07");
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(
        lines_of(&run.stdout, "audio"),
        ["audio\tok\tpipewire and wireplumber start with D-Bus disabled"]
    );
    let dropin = |daemon: &str| {
        fs::read_to_string(scene.path(&format!("record/{daemon}.conf"))).expect("drop-in")
    };
    // The session's WirePlumber profile: a default one would be judged on
    // parts no session runs.
    let profile: Vec<String> = dropin("wireplumber")
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    for part in [
        "monitor.alsa",
        "monitor.alsa-midi",
        "monitor.bluez",
        "monitor.bluez-midi",
        "monitor.bluez.seat-monitoring",
        "monitor.v4l2",
        "monitor.libcamera",
        "support.dbus",
        "support.reserve-device",
        "support.logind",
        "support.portal-permissionstore",
    ] {
        let line = format!("{part} = disabled");
        assert!(profile.contains(&line), "{line}: {profile:?}");
    }
    // The image's own pipewire.conf does not load the Pulse module.
    let server = dropin("pipewire");
    assert!(
        server.contains("{ name = libpipewire-module-protocol-pulse }"),
        "{server}"
    );
    // Without the address the module binds pulse/native-pipewire-0 and the
    // probe fails on every image.
    assert!(
        server.contains("server.address = [ \"unix:native\" ]"),
        "{server}"
    );
    for daemon in ["pipewire", "wireplumber"] {
        let calls = scene.calls(daemon);
        assert_eq!(calls.len(), 1, "{daemon}: {calls:?}");
        let fields: Vec<&str> = calls[0].split(' ').collect();
        // A folder of the probe's own, not the session's runtime folder.
        assert!(
            fields[0].starts_with(&scene.path("tmp").display().to_string()),
            "{daemon}: {calls:?}"
        );
        assert_eq!(fields[1], fields[0], "{daemon}");
        assert_eq!(fields[2], "disabled:", "{daemon}");
        // Config and state of the probe's folder, never of HOME.
        assert_eq!(fields[3], fields[0], "{daemon}");
        assert_eq!(fields[4], fields[0], "{daemon}");
        assert_eq!(fields[5], "false", "{daemon}");
        scene.assert_stopped(daemon);
    }

    // (stand-in, its script, a word of the detail)
    let broken = [
        ("pipewire", "echo 'no config' >&2\nexit 1\n", "no config"),
        (
            "wireplumber",
            "echo 'cannot connect' >&2\nexit 1\n",
            "cannot connect",
        ),
    ];
    for (daemon, body, word) in broken {
        let scene = Scene::new();
        passing_report(&scene);
        scene.probes("ok");
        scene.exe(&format!("bin/{daemon}"), body);
        let run = scene.run("healthcheck.sh", &[]);
        assert_eq!(run.code, Some(0), "the report's status: {}", run.stdout);
        let lines = lines_of(&run.stdout, "audio");
        assert_eq!(lines.len(), 1, "{}", run.stdout);
        assert!(lines[0].starts_with("audio\tfail\t"), "{}", lines[0]);
        assert!(lines[0].contains(daemon), "{}", lines[0]);
        assert!(lines[0].contains(word), "{}", lines[0]);
    }
}

/// The healthcheck's `audio` line when it is a failure.
fn audio_failure(run: &Run) -> String {
    assert_eq!(run.code, Some(0), "the report's status: {}", run.stdout);
    let lines = lines_of(&run.stdout, "audio");
    assert_eq!(lines.len(), 1, "{}", run.stdout);
    assert!(lines[0].starts_with("audio\tfail\t"), "{}", lines[0]);
    lines[0].to_owned()
}

#[test]
fn test_healthcheck_fails_the_sound_daemons_without_their_sockets() {
    podstage_testkit::covers!("F-DOC-07");
    // A server that runs and never binds: the wait ends and it is killed.
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    scene.exe(
        "bin/pipewire",
        &format!(
            "echo $$ > '{}'\nexec sleep 60\n",
            scene.path("record/pipewire.pids").display()
        ),
    );
    let line = audio_failure(&scene.run("healthcheck.sh", &[]));
    assert!(line.contains("pipewire"), "{line}");
    assert!(
        scene.calls("wireplumber").is_empty(),
        "no server to talk to"
    );
    scene.assert_stopped("pipewire");

    // A server without the Pulse socket: Steam would have no sound.
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    scene.exe(
        "bin/pipewire",
        &format!(
            "echo $$ > '{}'\n\
             exec /usr/bin/python3 -c 'import os, socket, time\n\
             os.chdir(os.environ[\"XDG_RUNTIME_DIR\"])\n\
             s = socket.socket(socket.AF_UNIX)\n\
             s.bind(\"pipewire-0\")\n\
             time.sleep(60)'\n",
            scene.path("record/pipewire.pids").display()
        ),
    );
    let line = audio_failure(&scene.run("healthcheck.sh", &[]));
    assert!(line.contains("Pulse"), "{line}");
    scene.assert_stopped("pipewire");
    scene.assert_stopped("wireplumber");
}

#[test]
fn test_healthcheck_names_a_sound_daemon_missing_from_path() {
    podstage_testkit::covers!("F-DOC-07");
    for missing in ["pipewire", "wireplumber"] {
        let scene = Scene::new();
        passing_report(&scene);
        scene.probes("ok");
        fs::remove_file(scene.path(&format!("bin/{missing}"))).expect("remove stand-in");
        // Only the tools the script runs: a daemon the machine has installed
        // is out of reach.
        fs::create_dir(scene.path("tools")).expect("tools");
        for tool in [
            "sh", "mktemp", "rm", "awk", "uname", "head", "mkdir", "sleep", "env", "cat",
        ] {
            let real = ["/usr/bin", "/bin"]
                .iter()
                .map(|d| Path::new(d).join(tool))
                .find(|p| p.exists())
                .unwrap_or_else(|| panic!("no {tool}"));
            std::os::unix::fs::symlink(real, scene.path("tools").join(tool)).expect("link");
        }
        let path = format!(
            "{}:{}",
            scene.path("bin").display(),
            scene.path("tools").display()
        );
        let run = scene.run_env("healthcheck.sh", &[], &[("PATH", PathBuf::from(path))]);
        assert_eq!(
            audio_failure(&run),
            format!("audio\tfail\tno {missing} on PATH")
        );
    }
}
