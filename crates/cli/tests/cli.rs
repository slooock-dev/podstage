//! The command line as a process: host setup, settings, the web commands
//! and the command set as a whole. No service runs.

#[path = "cli/pairing.rs"]
mod pairing;
mod support;

use podstage_core::auth::{devices, invite};
use podstage_testkit::covers;
use support::{CERT, Cli};

#[test]
fn test_doctor_prints_the_checks_and_exits_by_the_result() {
    covers!("F-CLI-01");
    let cli = Cli::new();
    let ran = cli.run(&["doctor"]);
    assert!(ran.out.starts_with("podstage doctor\n"), "{ran:?}");
    let blocked = ran.out.contains("blocking issue(s)");
    assert_eq!(ran.code, i32::from(blocked), "{ran:?}");
}

#[test]
fn test_doctor_and_setup_name_an_old_config_until_dismissed() {
    covers!("F-CFG-13");
    let cli = Cli::new();
    let guide = "docs/migrating-with-an-agent.md";
    let ran = cli.run(&["doctor"]);
    assert!(!ran.out.contains(guide), "{ran:?}");

    let old = cli.config_file().with_file_name("config.toml");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, "never read {").unwrap();
    for command in ["doctor", "setup"] {
        let ran = cli.run(&[command]);
        assert!(ran.out.contains(guide), "{command}: {ran:?}");
        assert!(ran.out.contains("empty settings"), "{command}: {ran:?}");
    }

    let state = cli.data().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("hints.json"),
        r#"{"schema":1,"old_config_dismissed":true}"#,
    )
    .unwrap();
    let ran = cli.run(&["doctor"]);
    assert!(!ran.out.contains(guide), "{ran:?}");
}

#[test]
fn test_setup_stages_the_rules_and_never_elevates() {
    covers!("F-CLI-02");
    let cli = Cli::new();
    let ran = cli.ok(&["setup"]);
    assert!(ran.out.contains("podstage setup: preflight"), "{ran:?}");
    assert!(ran.out.contains("Host udev rules"), "{ran:?}");
    assert!(cli.data().join("setup").is_dir(), "{ran:?}");
    cli.ok(&["setup", "--applied"]);
    let fixed = cli.run(&["setup", "--fix-all"]);
    assert!(fixed.code < 2, "{fixed:?}");
    let calls = cli.calls();
    assert!(!calls.contains("sudo "), "{calls}");
    assert!(!calls.contains("pkexec "), "{calls}");
}

#[test]
fn test_uninstall_dry_run_prompt_and_options() {
    covers!("F-CLI-03", "T-CLI-05");
    let cli = Cli::new();
    cli.two();
    let dry = cli.ok(&["uninstall", "--dry-run"]);
    assert!(dry.out.contains("Dry run: nothing removed."), "{dry:?}");
    assert!(dry.out.contains("stream-a"), "{dry:?}");

    let no = cli.run_with_input(&["uninstall"], "no\n");
    assert_eq!(no.code, 1, "{no:?}");
    assert!(no.out.contains("Aborted."), "{no:?}");

    let kept = cli.ok(&["uninstall", "--yes"]);
    assert!(kept.out.contains("kept"), "{kept:?}");
    assert!(cli.config_file().exists());

    let usage = cli.run(&["uninstall", "--sandbox-ids=stream-a"]);
    assert_eq!(usage.code, 2, "{usage:?}");

    // By hand with the sandboxes: the ids are listed and confirmed.
    let asked = cli.run_with_input(&["uninstall", "--sandboxes"], "no\n");
    assert_eq!(asked.code, 1, "{asked:?}");
    assert!(asked.out.contains("stream-a, stream-b"), "{asked:?}");

    let gone = cli.ok(&[
        "uninstall",
        "--yes",
        "--sandboxes",
        "--sandbox-ids=stream-b,stream-c",
    ]);
    assert!(gone.out.contains("stream-c"), "{gone:?}");
    let config = std::fs::read_to_string(cli.config_file()).unwrap();
    assert!(config.contains("stream-a"), "{config}");
    assert!(!config.contains("stream-b"), "{config}");
    let calls = cli.calls();
    assert!(!calls.contains("sudo "), "{calls}");
    assert!(!calls.contains("pkexec "), "{calls}");
}

#[test]
fn test_experimental_lists_and_toggles() {
    covers!("F-CLI-07");
    let cli = Cli::new();
    let list = cli.ok(&["experimental"]);
    assert!(
        list.out.contains("hdr") && list.out.contains("disabled"),
        "{list:?}"
    );
    let on = cli.ok(&["experimental", "enable", "hdr"]);
    assert_eq!(on.out, "hdr enabled (applies at the next session start)\n");
    assert!(cli.ok(&["experimental", "list"]).out.contains("enabled "));
    cli.ok(&["experimental", "disable", "hdr"]);
    assert!(cli.ok(&["experimental", "list"]).out.contains("disabled"));
    let unknown = cli.run(&["experimental", "enable", "nothing"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.err.contains("nothing"), "{unknown:?}");
    assert_eq!(cli.run(&["experimental", "enable"]).code, 2);
}

#[test]
fn test_config_prints_and_sets() {
    covers!("F-CLI-08");
    let cli = Cli::new();
    assert_eq!(cli.ok(&["config", "perf-metrics"]).out, "on\n");
    cli.ok(&["config", "perf-metrics", "off"]);
    assert_eq!(cli.ok(&["config", "perf-metrics"]).out, "off\n");
    assert_eq!(cli.ok(&["config", "mouse-keyboard"]).out, "on\n");
    assert_eq!(cli.ok(&["config", "max-sessions"]).out, "3\n");
    let set = cli.ok(&["config", "max-sessions", "2"]);
    assert_eq!(
        set.out,
        "max-sessions 2 (applies at the next session start)\n"
    );
    cli.ok(&["config", "same-account", "on"]);
    assert_eq!(cli.ok(&["config", "same-account"]).out, "on\n");
    cli.ok(&["config", "host-name", "podstage-two"]);
    assert_eq!(cli.ok(&["config", "host-name"]).out, "podstage-two\n");
    // An empty name is the machine's again.
    let reset = cli.ok(&["config", "host-name", ""]);
    let machine = cli.ok(&["config", "host-name"]).out;
    assert!(!machine.trim().is_empty() && machine != "podstage-two\n");
    assert_eq!(
        reset.out,
        format!(
            "host-name {} (applies at the next session start)\n",
            machine.trim()
        )
    );
    let zero = cli.run(&["config", "max-sessions", "0"]);
    assert_eq!(zero.code, 1, "{zero:?}");
    assert!(
        zero.err.contains("invalid") && zero.err.contains("max_sessions"),
        "{zero:?}"
    );
    assert_eq!(cli.run(&["config", "max-sessions", "x"]).code, 2);
    assert_eq!(cli.run(&["config"]).code, 2);
}

#[test]
fn test_desktop_entries_and_the_tray_flag() {
    covers!("F-CLI-09", "T-CLI-11");
    let cli = Cli::new();
    let status = cli.ok(&["desktop"]);
    assert!(
        status.out.contains("menu") && status.out.contains("autostart"),
        "{status:?}"
    );
    cli.ok(&["desktop", "menu", "on"]);
    assert_eq!(cli.ok(&["desktop", "menu"]).out, "on\n");
    cli.ok(&["desktop", "menu", "off"]);
    assert_eq!(cli.ok(&["desktop", "menu"]).out, "off\n");
    cli.ok(&["desktop", "autostart", "tray"]);
    assert_eq!(cli.ok(&["desktop", "autostart"]).out, "tray\n");
    cli.ok(&["desktop", "autostart", "off"]);
    assert_eq!(cli.ok(&["desktop", "autostart"]).out, "off\n");
    assert_eq!(cli.run(&["desktop", "menu", "tray"]).code, 2);
    let fresh = cli.ok(&["desktop", "refresh"]);
    assert_eq!(fresh.out, "entries already start this install\n");

    // An entry of 0.10 whose program is gone keeps its `--tray`.
    let on = cli.ok(&["desktop", "menu", "on"]);
    let entry = on.out.split(['(', ')']).nth(1).unwrap().to_owned();
    let text = std::fs::read_to_string(&entry).unwrap();
    let old: Vec<String> = text
        .lines()
        .map(|l| match l.starts_with("Exec=") {
            true => "Exec=/nonexistent/podstage --tray".to_owned(),
            false => l.to_owned(),
        })
        .collect();
    std::fs::write(&entry, old.join("\n")).unwrap();
    let rewritten = cli.ok(&["desktop", "refresh"]);
    assert!(rewritten.out.starts_with("rewrote "), "{rewritten:?}");
    let text = std::fs::read_to_string(&entry).unwrap();
    let exec = text.lines().find(|l| l.starts_with("Exec=")).unwrap();
    assert!(exec.ends_with(" --tray"), "{exec}");
    assert!(!exec.contains("nonexistent"), "{exec}");
}

#[test]
fn test_web_enable_disable_and_status() {
    covers!("F-CLI-11");
    let cli = Cli::new();
    cli.program(
        "ip",
        "echo '2: eth0 inet 192.168.1.50/24 scope global eth0'",
    );
    let on = cli.ok(&["web", "enable"]);
    assert!(
        on.out
            .starts_with("Web service enabled (podstage-dev.service).\n"),
        "{on:?}"
    );
    assert!(on.out.contains("http://192.168.1.50:47800"), "{on:?}");
    let status = cli.ok(&["web", "status"]);
    assert!(status.out.starts_with("Web service: on\n"), "{status:?}");
    cli.ok(&["web", "disable"]);
    let off = cli.ok(&["web", "status"]);
    assert!(off.out.starts_with("Web service: off\n"), "{off:?}");
}

#[test]
fn test_web_invite_devices_and_revoke() {
    covers!("F-CLI-12");
    let cli = Cli::new();
    cli.program(
        "ip",
        "echo '2: eth0 inet 192.168.1.50/24 scope global eth0'",
    );
    let invite = cli.ok(&["web", "invite"]);
    assert!(invite.out.starts_with("Invite code: "), "{invite:?}");
    assert!(invite.out.contains("/i/"), "{invite:?}");
    assert!(invite.out.contains("valid 15 minutes"), "{invite:?}");
    // LAN access is off: the code opens on this machine only.
    assert!(invite.out.contains("podstage web enable"), "{invite:?}");
    assert_eq!(cli.ok(&["web", "devices"]).out, "No devices signed in.\n");
    let unknown = cli.run(&["web", "revoke", "tablet"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(
        unknown.err.contains("not_found") || unknown.err.contains("bad_device"),
        "{unknown:?}"
    );
}

/// A Moonlight device and a signed-in one in the register.
fn two_devices(cli: &Cli) {
    let ctx = cli.ctx();
    devices::add_moonlight(&ctx, "steamdeck", CERT).unwrap();
    let invite = invite::create(&ctx, None).unwrap();
    invite::redeem(&ctx, invite.code.as_str(), "tablet").unwrap();
}

/// The row of `device list` for `name`, split into its columns.
fn row(list: &str, name: &str) -> Vec<String> {
    list.lines()
        .map(|l| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .find(|c| c.first().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("no row for {name} in {list}"))
}

#[test]
fn test_device_list_names_kind_last_seen_and_sandboxes() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    assert_eq!(cli.ok(&["device", "list"]).out, "No devices signed in.\n");
    two_devices(&cli);
    let list = cli.ok(&["device", "list"]).out;
    let head: Vec<&str> = list.lines().next().unwrap().split_whitespace().collect();
    assert_eq!(head, ["NAME", "KIND", "LAST-SEEN", "SANDBOXES"], "{list}");
    assert_eq!(
        row(&list, "steamdeck"),
        ["steamdeck", "moonlight", "-", "all"]
    );
    assert_eq!(row(&list, "tablet")[1], "web");
}

#[test]
fn test_device_allow_sets_all_or_a_list() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    two_devices(&cli);
    cli.ok(&["device", "allow", "steamdeck", "--sandbox", "stream-b"]);
    let list = cli.ok(&["device", "list"]).out;
    assert_eq!(row(&list, "steamdeck")[3], "stream-b", "{list}");
    // One value per flag, repeated; the flags and the name in either order.
    for args in [
        &[
            "steamdeck",
            "--sandbox",
            "stream-a",
            "--sandbox",
            "stream-b",
        ][..],
        &[
            "--sandbox",
            "stream-a",
            "--sandbox",
            "stream-b",
            "steamdeck",
        ],
    ] {
        cli.ok(&["device", "allow", "steamdeck", "--all"]);
        cli.ok(&[&["device", "allow"], args].concat());
        let list = cli.ok(&["device", "list"]).out;
        assert_eq!(row(&list, "steamdeck")[3], "stream-a,stream-b", "{args:?}");
    }
    cli.ok(&["device", "allow", "--sandbox", "stream-b", "steamdeck"]);
    let list = cli.ok(&["device", "list"]).out;
    assert_eq!(row(&list, "steamdeck")[3], "stream-b", "{list}");
    let help = cli.ok(&["device", "allow", "--help"]).out;
    assert!(
        help.contains("<--all|--sandbox <SANDBOX>> <NAME>"),
        "{help}"
    );
    cli.ok(&["device", "allow", "steamdeck", "--all"]);
    assert_eq!(row(&cli.ok(&["device", "list"]).out, "steamdeck")[3], "all");
    let unknown = cli.run(&["device", "allow", "podstage", "--all"]);
    assert_eq!(unknown.code, 1, "{unknown:?}");
    assert!(unknown.err.contains("not_found"), "{unknown:?}");
    for args in [
        &["device", "allow", "steamdeck"][..],
        &[
            "device",
            "allow",
            "steamdeck",
            "--all",
            "--sandbox",
            "stream-a",
        ],
    ] {
        assert_eq!(cli.run(args).code, 2, "{args:?}");
    }
}

#[test]
fn test_device_allow_unknown_sandbox_exits_2() {
    covers!("F-DEV-11");
    let cli = Cli::new();
    cli.two();
    two_devices(&cli);
    let ran = cli.run(&[
        "device",
        "allow",
        "steamdeck",
        "--sandbox",
        "stream-a",
        "--sandbox",
        "stream-c",
    ]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.err.contains("stream-c"), "{ran:?}");
    // Nothing was written.
    assert_eq!(row(&cli.ok(&["device", "list"]).out, "steamdeck")[3], "all");
}

#[test]
fn test_device_remove_and_web_revoke_are_one_action() {
    covers!("F-DEV-11", "F-CLI-12");
    let cli = Cli::new();
    two_devices(&cli);
    let ran = cli.ok(&["device", "remove", "steamdeck"]);
    assert!(ran.out.contains("steamdeck"), "{ran:?}");
    cli.ok(&["web", "revoke", "tablet"]);
    assert_eq!(cli.ok(&["web", "devices"]).out, "No devices signed in.\n");
    let gone = cli.run(&["device", "remove", "steamdeck"]);
    assert_eq!(gone.code, 1, "{gone:?}");
    assert!(gone.err.contains("not_found"), "{gone:?}");
}

#[test]
fn test_web_allow_is_refused_while_requests_are_off() {
    covers!("F-CLI-13", "T-CLI-08");
    let cli = Cli::new();
    assert_eq!(
        cli.ok(&["web", "requests"]).out,
        "No device is asking for access.\n"
    );
    let missing = cli.run(&["web", "deny", "0000"]);
    assert_eq!(missing.code, 1, "{missing:?}");
    cli.config("schema = 1\n\n[web]\naccess_requests = false\n");
    let refused = cli.run(&["web", "allow", "0000"]);
    assert_eq!(refused.code, 1, "{refused:?}");
    assert!(refused.err.contains("requests_off"), "{refused:?}");
}

#[test]
fn test_moved_verbs_and_bare_groups_exit_2() {
    covers!("T-CLI-01", "T-CLI-02");
    let cli = Cli::new();
    for args in [
        &["session", "gamepad-reconnect"][..],
        &["session", "add", "stream-a"],
        &["sandbox", "start", "stream-a"],
        &["runtime", "build", "--backend", "x"],
        &["sandbox"],
        &["session"],
        &["runtime"],
        &["web"],
        &[],
    ] {
        let ran = cli.run(args);
        assert_eq!(ran.code, 2, "{args:?}: {ran:?}");
    }
    assert!(cli.ok(&["--version"]).out.starts_with("podstage "));
}

#[test]
fn test_usage_errors_exit_2() {
    covers!("F-CLI-01", "T-CLI-04");
    let cli = Cli::new();
    assert_eq!(cli.run(&["doctor", "--nope"]).code, 2);
    assert_eq!(cli.run(&["provision", "x", "stream-a"]).code, 2);
    assert_eq!(cli.run(&["session", "stop", "Not A Name"]).code, 2);
    assert_eq!(
        cli.run(&["sandbox", "add", "stream-a", "--apps", "x"]).code,
        2
    );
}

#[test]
fn test_refusal_prints_code_and_detail_and_exits_1() {
    covers!("T-CLI-04");
    let cli = Cli::new();
    cli.config("schema = 1\nnonsense = 3\n");
    let ran = cli.run(&["sandbox", "list"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.starts_with("podstage: config_invalid: "), "{ran:?}");
    assert!(
        ran.err.contains("podstage does not overwrite it"),
        "{ran:?}"
    );
    assert!(ran.err.contains("podstage.toml"), "{ran:?}");
}

#[test]
fn test_a_busy_lock_is_one_line() {
    covers!("T-CLI-03");
    let cli = Cli::new();
    cli.config("schema = 1\n");
    let lock = std::fs::File::create(cli.config_file().with_extension("toml.lock")).unwrap();
    lock.lock().unwrap();
    let ran = cli.run(&["config", "same-account", "on"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert_eq!(ran.err.lines().count(), 1, "{ran:?}");
    assert!(ran.err.starts_with("podstage: busy: "), "{ran:?}");
    assert!(ran.err.ends_with("; try again in a moment\n"), "{ran:?}");
}

#[test]
fn test_cli_works_without_the_service() {
    covers!("F-CLI-16");
    let cli = Cli::new();
    cli.two();
    cli.ok(&["sandbox", "list"]);
    cli.ok(&["session", "list"]);
    cli.ok(&["config", "max-sessions", "2"]);
    assert!(!cli.root().join("run/podstage-api-dev").exists());
    assert!(!cli.calls().contains("podstage.service"), "{}", cli.calls());
}

/// The command list leaves out the in-session roles and is hidden from
/// help. `cargo xtask surface` checks every surface path against it.
#[test]
fn test_the_command_list_leaves_out_the_session_roles() {
    covers!("F-CLI-10");
    let cli = Cli::new();
    let listed = cli.ok(&["__commands"]).out;
    let lines: Vec<&str> = listed.lines().collect();
    assert!(lines.len() > 30, "{listed}");
    for role in ["game-run", "healthcheck", "saves"] {
        assert!(!lines.contains(&role), "{role} is no surface command");
    }
    assert!(!cli.ok(&["--help"]).out.contains("__commands"));
}
