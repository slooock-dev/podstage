//! `entrypoint.sh`'s D-Bus: the stream mode starts the session bus and the
//! system bus stub before the stream host and hands it the session bus's
//! address. Both daemons read the image's own bus config, which activates
//! nothing.

use super::*;

/// The stream host for the D-Bus tests: notes the session bus address it
/// got and whether both sockets were there when it ran, exits 0.
fn bus_host(scene: &Scene) {
    let rec = scene.path("record");
    let (rec, runtime, system) = (
        rec.display(),
        scene.path("runtime").display().to_string(),
        scene.path(SYSTEM_BUS).display().to_string(),
    );
    scene.exe(
        HOST,
        &format!(
            "echo \"${{DBUS_SESSION_BUS_ADDRESS:-none}}\" > '{rec}/host.bus'\n\
             [ -S '{runtime}/bus' ] && [ -S '{system}' ] && echo yes > '{rec}/host.sockets'\n\
             exit 0\n"
        ),
    );
}

#[test]
fn test_stream_mode_starts_the_session_bus_and_the_system_bus_stub_first() {
    podstage_testkit::covers!("F-IMG-03");
    let scene = Scene::new();
    scene.staged_watcher(0);
    bus_host(&scene);
    let run = scene.run("entrypoint.sh", &["stream"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let session = format!("unix:path={}", scene.path("runtime/bus").display());
    let system = format!("unix:path={}", scene.path(SYSTEM_BUS).display());
    let flags = "--nofork --nopidfile --syslog-only";
    // `--session` would load the stock session.conf, whose service
    // directories the app sandbox writes.
    let config = format!("--config-file={}", script("session-bus.conf").display());
    assert_eq!(
        scene.calls("dbus"),
        [
            format!("{config} --address={session} {flags} bus={session}"),
            format!("{config} --address={system} {flags} bus={session}"),
        ]
    );
    // Both buses were up before the stream host ran, which gets the
    // session bus's address for the app.
    assert!(scene.path("record/host.sockets").exists());
    let bus = fs::read_to_string(scene.path("record/host.bus")).unwrap();
    assert_eq!(bus.trim(), session);
}

#[test]
fn test_stream_mode_keeps_running_buses_and_runs_without_a_daemon() {
    podstage_testkit::covers!("F-IMG-03");
    // Sockets already there: kept, no daemon started, the address set.
    let scene = Scene::new();
    scene.staged_watcher(0);
    bus_host(&scene);
    fs::create_dir(scene.path("runtime")).unwrap();
    fs::create_dir(scene.path("sysbus")).unwrap();
    let _session = UnixListener::bind(scene.path("runtime/bus")).unwrap();
    let _system = UnixListener::bind(scene.path(SYSTEM_BUS)).unwrap();
    let run = scene.run("entrypoint.sh", &["stream"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    assert!(scene.calls("dbus").is_empty());
    let bus = fs::read_to_string(scene.path("record/host.bus")).unwrap();
    assert_eq!(
        bus.trim(),
        format!("unix:path={}", scene.path("runtime/bus").display())
    );

    // No daemon: logged, the stream host runs without a bus address.
    let scene = Scene::new();
    scene.staged_watcher(0);
    bus_host(&scene);
    let gone = scene.path("bin/no-dbus-daemon");
    let run = scene.run_env("entrypoint.sh", &["stream"], &[("PS_DBUS_DAEMON", gone)]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.contains("no session D-Bus"), "{}", run.stderr);
    let bus = fs::read_to_string(scene.path("record/host.bus")).unwrap();
    assert_eq!(bus.trim(), "none");

    // A daemon that never binds, the system bus folder not creatable:
    // the wait ends after its bound with a log line, the missing folder
    // is logged, the stream host runs.
    let scene = Scene::new();
    scene.staged_watcher(0);
    bus_host(&scene);
    scene.dbus(false);
    fs::write(scene.path("sysbus"), "a file").unwrap();
    let started = std::time::Instant::now();
    let run = scene.run("entrypoint.sh", &["stream"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(run.stderr.contains("after 3 s"), "{}", run.stderr);
    let folder = format!("cannot create {}", scene.path("sysbus").display());
    assert!(run.stderr.contains(&folder), "{}", run.stderr);
    assert_eq!(
        scene.calls("dbus").len(),
        1,
        "no system bus without its folder"
    );
    assert!(
        scene.path("record/host.bus").exists(),
        "the stream host ran"
    );
}

/// The entrypoint's default bus config is the file the image copies from
/// this folder.
#[test]
fn test_bus_config_is_the_image_file_of_this_folder() {
    podstage_testkit::covers!("F-IMG-03");
    let entry = fs::read_to_string(script("entrypoint.sh")).expect("entrypoint.sh");
    let default = default_of(&entry, "PS_DBUS_CONFIG");
    let recipe = fs::read_to_string(script("Containerfile")).expect("Containerfile");
    assert!(
        recipe
            .lines()
            .any(|l| l.starts_with("COPY ") && l.ends_with(&format!(" session-bus.conf {default}"))),
        "the Containerfile copies session-bus.conf to {default}"
    );
}

/// The bus config starts nothing: no service directory (the standard
/// session ones are writable from inside the app sandbox, and the daemon
/// runs outside it), no include that could bring one in, no helper. It
/// keeps the session bus's type, EXTERNAL authentication, the allow-all
/// policy Steam's programs need and the one listen element dbus-daemon
/// needs to start at all (the entrypoint's address replaces it). Nobody
/// owns `org.freedesktop.systemd1`: the stream library takes the next
/// app's base environment from that name, and the later rule wins.
#[test]
fn test_bus_config_names_no_service_directory() {
    podstage_testkit::covers!("F-IMG-03");
    let text = fs::read_to_string(script("session-bus.conf")).expect("session-bus.conf");
    let elements = xml_without_comments(&text);
    for banned in [
        "<standard_session_servicedirs",
        "<servicedir",
        "<include",
        "<includedir",
        "<servicehelper",
        "<user",
    ] {
        assert!(!elements.contains(banned), "{banned} in session-bus.conf");
    }
    for kept in [
        "<type>session</type>",
        "<auth>EXTERNAL</auth>",
        "<policy context=\"default\">",
        "<allow send_destination=\"*\" eavesdrop=\"true\"/>",
        "<allow own=\"*\"/>",
        "<deny own=\"org.freedesktop.systemd1\"/>",
    ] {
        assert!(
            elements.contains(kept),
            "{kept} missing in session-bus.conf"
        );
    }
    assert_eq!(elements.matches("<auth>").count(), 1, "EXTERNAL alone");
    assert_eq!(
        elements.matches("<listen>").count(),
        1,
        "one listen element"
    );
    let allow = elements.find("<allow own=\"*\"/>");
    let deny = elements.find("<deny own=\"org.freedesktop.systemd1\"/>");
    assert!(deny > allow, "the deny follows the allow");
}

/// `text` without its `<!-- -->` comments.
fn xml_without_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find("-->").expect("closed comment");
        rest = &rest[start + end + 3..];
    }
    out.push_str(rest);
    out
}

/// The default of `${VAR:-default}` in `text`, the one assignment that
/// reads `VAR`.
pub(super) fn default_of(text: &str, var: &str) -> String {
    let marker = format!("${{{var}:-");
    let mut found = text.lines().filter_map(|l| {
        let at = l.find(&marker)?;
        let rest = &l[at + marker.len()..];
        Some(rest[..rest.find('}')?].to_owned())
    });
    let first = found
        .next()
        .unwrap_or_else(|| panic!("no default of {var}"));
    assert!(found.next().is_none(), "{var} read twice");
    first
}
