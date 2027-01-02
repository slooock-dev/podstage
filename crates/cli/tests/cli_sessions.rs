//! The command line as a process: sandboxes, sessions and the runtime.

mod support;

use std::process::Stdio;

use podstage_core::config::Surface;
use podstage_core::paths::Paths;
use podstage_core::session::Kind;
use podstage_core::session::state::{self, Record};
use podstage_proto::Sid;
use podstage_proto::api::Origin;
use podstage_testkit::{covers, wait};
use support::{Cli, wait_for};

#[test]
fn test_runtime_start_refuses_by_usage_and_by_code() {
    covers!("F-CLI-04");
    let cli = Cli::new();
    assert_eq!(cli.run(&["runtime", "start", "--mode", "shell"]).code, 2);
    let home = cli.root().join("home");
    let home = home.to_str().unwrap();
    let mode = cli.run(&["runtime", "start", "--home", home, "--mode", "desktop"]);
    assert_eq!(mode.code, 2, "{mode:?}");
    let pair = cli.run(&[
        "runtime", "start", "--home", home, "--mode", "shell", "--env", "NOVALUE",
    ]);
    assert_eq!(pair.code, 2, "{pair:?}");
    // No image: the start is blocked.
    let blocked = cli.run(&["runtime", "start", "--home", home, "--mode", "healthcheck"]);
    assert_eq!(blocked.code, 1, "{blocked:?}");
    assert!(blocked.err.contains("image_missing"), "{blocked:?}");
}

#[test]
fn test_runtime_build_prints_the_image() {
    covers!("F-CLI-05");
    let cli = Cli::new();
    let ran = cli.ok(&["runtime", "build"]);
    assert!(ran.out.contains("Image built."), "{ran:?}");
    assert!(cli.calls().contains("podman build"), "{}", cli.calls());
    // No prebuilt files beside this binary: said before the build.
    let first = ran.out.lines().next().unwrap_or_default();
    assert!(first.contains("compiled here"), "{ran:?}");
    cli.program(
        "podman",
        "case \"$1\" in build) exit 3 ;; image) exit 1 ;; *) echo '[]' ;; esac",
    );
    let failed = cli.run(&["runtime", "build"]);
    assert_eq!(failed.code, 1, "{failed:?}");
    assert!(failed.err.contains("build_failed"), "{failed:?}");
}

#[test]
fn test_runtime_prune_refuses_while_a_session_runs() {
    covers!("F-CLI-06", "T-CLI-06");
    let cli = Cli::new();
    let ran = cli.ok(&["runtime", "prune-images"]);
    assert!(
        ran.out.contains("No superseded podstage images."),
        "{ran:?}"
    );
    cli.program(
        "podman",
        r#"case "$1" in
  ps) echo '[{"Id":"c1","Names":["podstage-session-stream-a-dev"],"State":"running","Labels":{"io.podstage.session":"stream-a","io.podstage.instance":"dev"}}]' ;;
  container) echo "Error: no such container" >&2; exit 125 ;;
  *) echo '[]' ;;
esac"#,
    );
    let refused = cli.run(&["runtime", "prune-images"]);
    assert_eq!(refused.code, 1, "{refused:?}");
    assert!(refused.err.contains("session_running"), "{refused:?}");
}

#[test]
fn test_runtime_stop_and_status_without_a_session() {
    covers!("F-CLI-06");
    let cli = Cli::new();
    cli.two();
    assert_eq!(cli.ok(&["runtime", "status"]).out, "stopped\n");
    assert_eq!(cli.ok(&["runtime", "stop"]).out, "was not running\n");
    assert_eq!(
        cli.ok(&["runtime", "stop", "--all"]).out,
        "No session runs.\n"
    );
    let one = cli.ok(&["runtime", "stop", "stream-a"]);
    assert_eq!(one.out, "Session 'stream-a' was not running.\n");
    assert_eq!(cli.run(&["runtime", "stop", "stream-a", "--all"]).code, 2);
    cli.program("podman", "exit 1");
    let silent = cli.run(&["runtime", "status"]);
    assert_eq!(silent.code, 1, "{silent:?}");
    assert!(silent.err.contains("no_answer"), "{silent:?}");
}

#[test]
fn test_runtime_stop_picks_the_one_session_or_asks() {
    covers!("F-CLI-06");
    let cli = Cli::new();
    cli.two();
    cli.program(
        "podman",
        r#"case "$1" in
  ps) echo '[{"Id":"c1","Names":["a"],"State":"running","Labels":{"io.podstage.session":"stream-a","io.podstage.instance":"dev"}},{"Id":"c2","Names":["b"],"State":"running","Labels":{"io.podstage.session":"stream-b","io.podstage.instance":"dev"}}]' ;;
  container) echo "Error: no such container" >&2; exit 125 ;;
  *) exit 0 ;;
esac"#,
    );
    let two = cli.run(&["runtime", "stop"]);
    assert_eq!(two.code, 2, "{two:?}");
    assert!(two.err.contains("--all"), "{two:?}");
    let status = cli.ok(&["runtime", "status"]);
    assert_eq!(status.out.lines().count(), 2, "{status:?}");
    let list = cli.ok(&["session", "list"]);
    assert!(list.out.contains("stream-b"), "{list:?}");
    let running = cli.ok(&["session", "status", "stream-a"]);
    assert!(running.out.starts_with("running\n"), "{running:?}");
    let all = cli.ok(&["runtime", "stop", "--all"]);
    assert!(all.out.contains("Session 'stream-a' stopped."), "{all:?}");
    assert!(cli.calls().contains("podman stop"), "{}", cli.calls());
}

/// An autostart entry of 0.10 runs `<launcher> --tray`: with the service
/// up it opens nothing.
#[test]
fn test_the_tray_flag_starts_no_browser() {
    covers!("T-CLI-11");
    let cli = Cli::new();
    let port = podstage_testkit::net::free_port();
    cli.config(&format!("schema = 1\n\n[web]\nport = {port}\n"));
    let log = cli.root().join("serve.log");
    let mut serve = cli
        .command(&["serve"])
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let socket = cli.root().join("run/podstage-api-dev/api.sock");
    wait_for(&mut serve, || {
        std::os::unix::net::UnixStream::connect(&socket).is_ok()
    });
    let ran = cli.run(&["--tray"]);
    // An answer that never came has its reason in the service.
    let ended = serve.try_wait().unwrap();
    let _ = serve.kill();
    serve.wait().unwrap();
    let said = std::fs::read_to_string(&log).unwrap();
    assert_eq!(ran.code, 0, "{ran:?}, the service ended: {ended:?}\n{said}");
    assert!(!cli.calls().contains("xdg-open"), "{}", cli.calls());
}

#[test]
fn test_provision_shares_a_desktop_app() {
    covers!("F-CLI-15");
    let cli = Cli::new();
    cli.two();
    let _steam = cli
        .world
        .host_steam()
        .logged_in("player_one")
        .app(1234, "Example Game");
    std::fs::create_dir_all(
        cli.data()
            .join("homes/stream-a/.local/share/Steam/steamapps"),
    )
    .unwrap();
    let ran = cli.ok(&["provision", "1234", "stream-a"]);
    assert!(
        ran.out
            .starts_with("Provisioned 1234 (Example Game) into 'stream-a'."),
        "{ran:?}"
    );
    let unknown = cli.run(&["provision", "9", "stream-a"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.err.contains("not_found"), "{unknown:?}");
}

#[test]
fn test_sandbox_add_list_edit_remove() {
    covers!("F-CLI-16", "F-CLI-17", "F-CLI-18", "F-CLI-19", "T-CLI-10");
    let cli = Cli::new();
    cli.config("schema = 1\n");
    let added = cli.ok(&["sandbox", "add", "stream-a", "--port", "52000"]);
    assert!(
        added.out.starts_with(
            "Sandbox 'stream-a' created (resolution=Automatic (from the device), otherwise 1080p60, port=52000).\n"
        ),
        "{added:?}"
    );
    assert!(
        added.out.contains("podstage sandbox setup stream-a"),
        "{added:?}"
    );
    let home = cli.root().join("adopted");
    std::fs::create_dir_all(&home).unwrap();
    let adopted = cli.ok(&[
        "sandbox",
        "add",
        "stream-b",
        "--home",
        home.to_str().unwrap(),
        "--no-steam",
        "--resolution",
        "ask",
        "--port",
        "53000",
    ]);
    assert!(
        adopted
            .out
            .contains("Next: podstage session start stream-b"),
        "{adopted:?}"
    );
    assert!(
        adopted.out.contains("(resolution=Choose at the start,"),
        "{adopted:?}"
    );
    let list = cli.ok(&["sandbox", "list"]);
    assert!(
        list.out.contains("stream-a") && list.out.contains("port=52000"),
        "{list:?}"
    );
    // The words of the web UI and the client.
    let row = |name: &str| list.out.lines().find(|l| l.contains(name)).unwrap();
    assert!(
        row("stream-a").contains(" Automatic (from the device)  whole library"),
        "{list:?}"
    );
    assert!(
        row("stream-b").contains(" Choose at the start "),
        "{list:?}"
    );

    let dup = cli.run(&["sandbox", "add", "stream-a", "--port", "53300"]);
    assert_eq!(dup.code, 1, "{dup:?}");
    assert!(
        dup.err.contains("invalid") && dup.err.contains("name: "),
        "{dup:?}"
    );

    let before = std::fs::read(cli.config_file()).unwrap();
    assert_eq!(cli.run(&["sandbox", "edit", "stream-a"]).code, 2);
    assert_eq!(
        cli.run(&[
            "sandbox",
            "edit",
            "stream-a",
            "--no-steam",
            "--surface",
            "bigpicture"
        ])
        .code,
        2
    );
    assert_eq!(
        cli.run(&["sandbox", "edit", "stream-a", "--steam", "--no-steam"])
            .code,
        2
    );
    let missing = cli.run(&["sandbox", "edit", "stream-c", "--steam"]);
    assert_eq!(missing.code, 1, "{missing:?}");
    assert!(missing.err.contains("not_found"), "{missing:?}");
    assert_eq!(std::fs::read(cli.config_file()).unwrap(), before);
    let edited = cli.ok(&[
        "sandbox",
        "edit",
        "stream-a",
        "--no-steam",
        "--surface",
        "podstage",
    ]);
    assert_eq!(
        edited.out,
        "Sandbox 'stream-a' changed; applied at the next session start.\n"
    );
    let text = std::fs::read_to_string(cli.config_file()).unwrap();
    assert!(text.contains("steam = false"), "{text}");

    let declined = cli.run_with_input(&["sandbox", "remove", "stream-a", "--data"], "other\n");
    assert_eq!(declined.code, 1, "{declined:?}");
    assert!(declined.out.contains("aborted"), "{declined:?}");
    let kept = cli.ok(&["sandbox", "remove", "stream-a"]);
    assert!(kept.out.contains("(sandbox HOME kept)"), "{kept:?}");
    // Only a folder below the sandbox root goes with its data.
    let adopted = cli.run(&["sandbox", "remove", "stream-b", "--data", "--yes"]);
    assert_eq!(adopted.code, 1, "{adopted:?}");
    cli.ok(&["sandbox", "add", "stream-c", "--port", "54000"]);
    std::fs::create_dir_all(cli.data().join("homes/stream-c")).unwrap();
    let gone = cli.run_with_input(&["sandbox", "remove", "stream-c", "--data"], "stream-c\n");
    assert_eq!(gone.code, 0, "{gone:?}");
    assert!(gone.out.contains("(including data)"), "{gone:?}");
    assert!(!cli.data().join("homes/stream-c").exists());
}

#[test]
fn test_sandbox_setup_runs_steam_and_finishes() {
    covers!("F-CLI-20");
    let cli = Cli::new();
    cli.two();
    cli.program("steam", "exit 0");
    let ran = cli.ok(&["sandbox", "setup", "stream-a"]);
    assert!(cli.calls().contains("steam "), "{}", cli.calls());
    assert!(ran.out.contains("Sandbox 'stream-a': "), "{ran:?}");
    let unknown = cli.run(&["sandbox", "setup", "stream-c"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
}

/// A HOME adopted on a drive that is not connected: the setup refuses
/// with the HOME's config key and its missing folder, makes nothing and
/// runs no Steam.
#[test]
fn test_sandbox_setup_names_a_home_whose_folder_is_missing() {
    covers!("F-CLI-20", "F-SBX-09");
    let cli = Cli::new();
    let disk = cli.root().join("disk");
    let home = disk.join("stream-a");
    cli.config(&format!(
        "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\nhome = {:?}\n",
        home.to_str().unwrap()
    ));
    cli.program("steam", "exit 0");
    let ran = cli.run(&["sandbox", "setup", "stream-a"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err.starts_with("podstage: invalid: the HOME "),
        "{ran:?}"
    );
    let field = format!(
        "  sandbox[0].home: its folder {} is missing",
        disk.display()
    );
    assert!(ran.err.contains(&field), "{ran:?}");
    assert!(!disk.exists());
    assert!(!cli.calls().contains("steam "), "{}", cli.calls());
}

#[test]
fn test_sandbox_clear_overlay() {
    covers!("F-CLI-20");
    let cli = Cli::new();
    cli.two();
    let ran = cli.ok(&["sandbox", "clear-overlay", "stream-a"]);
    assert!(
        ran.out.contains("Overlay writes of 'stream-a' cleared"),
        "{ran:?}"
    );
    assert_eq!(cli.run(&["sandbox", "clear-overlay", "stream-c"]).code, 1);
}

#[test]
fn test_session_stop_and_status() {
    covers!("F-CLI-22");
    let cli = Cli::new();
    cli.two();
    assert_eq!(cli.ok(&["session", "list"]).out, "No session runs.\n");
    assert_eq!(cli.ok(&["session", "status", "stream-a"]).out, "stopped\n");
    assert_eq!(
        cli.ok(&["session", "stop", "stream-a"]).out,
        "Session 'stream-a' was not running.\n"
    );
    for verb in ["status", "stop"] {
        let unknown = cli.run(&["session", verb, "stream-c"]);
        assert_eq!(unknown.code, 1, "{unknown:?}");
        assert!(unknown.err.contains("podstage: not_found: "), "{unknown:?}");
    }
}

#[test]
fn test_blocked_start_lists_blockers_and_their_flags() {
    covers!("F-CLI-21", "T-CLI-09");
    let cli = Cli::new();
    cli.config("schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\nresolution = \"ask\"\ndynamic_resolution = false\n");
    let ran = cli.run(&["session", "start", "stream-a"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.starts_with("podstage: blocked: "), "{ran:?}");
    assert!(ran.err.contains("  image_missing: "), "{ran:?}");
    assert!(ran.err.contains("  resolution_needed: "), "{ran:?}");
    assert!(ran.err.contains("--resolution"), "{ran:?}");

    let both = cli.run(&[
        "session",
        "start",
        "stream-a",
        "--no-steam",
        "--surface",
        "bigpicture",
    ]);
    assert_eq!(both.code, 2, "{both:?}");
    let surface = cli.run(&["session", "start", "stream-a", "--surface", "desktop"]);
    assert_eq!(surface.code, 2, "{surface:?}");
}

#[test]
fn test_sandbox_login_refuses_by_usage_and_by_code() {
    covers!("F-SES-02", "T-CLI-09");
    let cli = Cli::new();
    cli.config("schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\nresolution = \"ask\"\ndynamic_resolution = false\n");
    assert_eq!(cli.run(&["sandbox", "login", "Not A Name"]).code, 2);
    let unknown = cli.run(&["sandbox", "login", "stream-z"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(
        unknown.err.starts_with("podstage: not_found: "),
        "{unknown:?}"
    );
    let size = cli.run(&["sandbox", "login", "stream-a", "--resolution", "large"]);
    assert_eq!(size.code, 1, "{size:?}");
    assert!(size.err.starts_with("podstage: invalid: "), "{size:?}");
    // No image: the login is blocked before anything starts.
    let ran = cli.run(&["sandbox", "login", "stream-a", "--resolution", "1080p60"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.starts_with("podstage: blocked: "), "{ran:?}");
    assert!(ran.err.contains("  image_missing: "), "{ran:?}");
    assert!(!cli.calls().contains("podman run"), "{}", cli.calls());
}

/// The runner puts each program into its own process group, so an
/// interrupt at the terminal does not reach it on its own.
#[test]
fn test_an_interrupt_ends_the_programs_started() {
    covers!("F-CLI-05");
    let cli = Cli::new();
    let marker = cli.root().join("survived");
    let started = cli.root().join("started");
    // The build names its pid and outlives every wait of the test: only
    // the interrupt ends it before it writes the marker.
    let outlives = wait::LIVENESS.as_secs() * 2;
    cli.program(
        "podman",
        &format!(
            "case \"$1\" in build) echo $$ > {started}.part; mv {started}.part {started}; \
             sleep {outlives}; : > {marker} ;; image) exit 1 ;; *) echo '[]' ;; esac",
            started = started.display(),
            marker = marker.display()
        ),
    );
    let mut child = cli
        .command(&["runtime", "build"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&mut child, || started.exists());
    let build: u32 = std::fs::read_to_string(&started)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let pid = rustix::process::Pid::from_child(&child);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130), "{status:?}");
    wait::until("the interrupted build ends", || !runs(build));
    assert!(!marker.exists(), "the build went on after the interrupt");
}

/// Whether `pid` runs: listed and not a zombie. Nobody reaps the build
/// once its parent exited, so it stays a zombie after its end.
fn runs(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| state != "Z" && state != "X")
    })
}

/// A state record of `stream-a`, written as a start would.
fn record(cli: &Cli, sid: &str) {
    let base = cli.root().to_path_buf();
    let paths = Paths::from_vars(|name| match name {
        "HOME" => Some(base.join("home").into_os_string()),
        "XDG_CONFIG_HOME" => Some(base.join("cfg").into_os_string()),
        "XDG_DATA_HOME" => Some(base.join("dat").into_os_string()),
        "XDG_RUNTIME_DIR" => Some(base.join("run").into_os_string()),
        "PODSTAGE_INSTANCE" => Some("dev".into()),
        _ => None,
    })
    .unwrap();
    let mut ctx = cli.world.ctx();
    ctx.paths = paths;
    let record = Record {
        owner: "0123456789abcdef".to_owned(),
        started: 1_800_000_000,
        origin: Origin::Surface,
        kind: Kind::Play,
        surface: Surface::Bigpicture,
        resolution: "1920x1080@60".to_owned(),
        container: Some("c1".to_owned()),
        home: base.join("home"),
        library_rw: false,
        writes: None,
        prefixes: Vec::new(),
        kept: Vec::new(),
        app: None,
        ends_with_app: false,
        mouse_keyboard: true,
        lan: None,
    };
    state::save(&ctx, &Sid::parse(sid).unwrap(), &record).unwrap();
}

#[test]
fn test_a_silent_podman_is_never_read_as_stopped() {
    covers!("F-CLI-22", "F-CLI-06");
    let cli = Cli::new();
    cli.two();
    record(&cli, "stream-a");
    cli.program("podman", "exit 1");
    let other = cli.run(&["session", "status", "stream-b"]);
    assert_eq!(other.code, 1, "{other:?}");
    assert!(other.err.contains("no_answer"), "{other:?}");
    assert!(!other.out.contains("stopped"), "{other:?}");
    let own = cli.ok(&["session", "status", "stream-a"]);
    assert!(own.out.starts_with("no_answer\n"), "{own:?}");
    for args in [&["session", "list"][..], &["runtime", "status"]] {
        let ran = cli.ok(args);
        assert!(ran.out.contains("stream-a"), "{ran:?}");
        assert!(ran.out.contains("the list is incomplete"), "{ran:?}");
    }
    let stop = cli.run(&["runtime", "stop"]);
    assert_eq!(stop.code, 1, "{stop:?}");
    assert!(stop.err.contains("no_answer"), "{stop:?}");
}

#[test]
fn test_stop_of_an_unknown_name_is_not_found_and_makes_no_lock() {
    covers!("F-CLI-06", "F-CLI-22");
    let cli = Cli::new();
    cli.two();
    for group in ["runtime", "session"] {
        let ran = cli.run(&[group, "stop", "nosuch"]);
        assert_eq!(ran.code, 1, "{ran:?}");
        assert!(ran.err.contains("not_found"), "{ran:?}");
    }
    let locks = cli.data().join("locks");
    let made: Vec<_> = std::fs::read_dir(&locks)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("nosuch"))
        .collect();
    assert!(made.is_empty(), "{made:?}");
    // A session whose sandbox left the config is still stopped by name.
    cli.program(
        "podman",
        r#"case "$1" in
  ps) echo '[{"Id":"c1","Names":["a"],"State":"running","Labels":{"io.podstage.session":"gone","io.podstage.instance":"dev"}}]' ;;
  container) echo "Error: no such container" >&2; exit 125 ;;
  *) exit 0 ;;
esac"#,
    );
    let ran = cli.run(&["runtime", "stop"]);
    assert_eq!(ran.code, 0, "{ran:?}");
}

#[test]
fn test_stop_all_names_a_session_of_another_version() {
    covers!("F-CLI-06");
    let cli = Cli::new();
    cli.two();
    cli.program(
        "podman",
        r#"case "$1" in
  ps) echo '[{"Id":"old","Names":["podstage-runtime"],"State":"running","Labels":{}}]' ;;
  *) exit 0 ;;
esac"#,
    );
    let all = cli.ok(&["runtime", "stop", "--all"]);
    assert_eq!(
        all.out,
        "running  (a session of another podstage version)\n"
    );
}

#[test]
fn test_session_pair_is_device_pair() {
    covers!("F-CLI-23");
    let cli = Cli::new();
    cli.two();
    let head = cli.head_pairs("steamdeck");
    let ran = cli.ok(&["session", "pair", "stream-a", "0042", "--request", "r1"]);
    assert_eq!(
        ran.out,
        "Pairing 192.168.1.50 (name: \"steamdeck\").\nPaired 'steamdeck'; it opens: stream-a.\n"
    );
    assert_eq!(head.pins(), [("r1".to_owned(), "0042".to_owned())]);
    let list = cli.ok(&["device", "list"]).out;
    assert!(list.contains("steamdeck"), "{list}");
    // NAME must name a sandbox; the PIN goes to nobody otherwise.
    let unknown = cli.run(&["session", "pair", "stream-c", "0042"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.err.contains("not_found"), "{unknown:?}");
    assert_eq!(head.pins().len(), 1);
}
