//! The input checks: the installed owner rule against the generated one,
//! the modules file, /dev/uinput and /dev/cuse, and what a desktop Steam
//! sees of session pads.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use podstage_core::config::Config;
use podstage_core::setup::{fix, udev};
use podstage_proto::api::CheckStatus::{Fail, Info, Ok, Warn};
use podstage_testkit::covers;

use crate::world::{USER, World, failed, ran};

const OWNER: &str = "/etc/udev/rules.d/71-podstage-input-owner.rules";
const MODULES: &str = "/etc/modules-load.d/podstage.conf";

/// The reference's recorded owner rule for user `player1`, with the stream
/// names the recorder replaced put back, and its modules file.
fn recorded() -> (String, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/udev/player1/expected/tree/data/setup");
    let owner = fs::read_to_string(dir.join("71-podstage-input-owner.rules"))
        .unwrap()
        .replace("Impl-A", "Sunshine")
        .replace("impl-a", "sunshine")
        .replace("impl-b", "moonshine");
    let modules = fs::read_to_string(dir.join("podstage.conf")).unwrap();
    (owner, modules)
}

/// The owner rule this version installs: the recording, then the lines
/// this version appends.
fn current() -> (String, String) {
    let (old, modules) = recorded();
    let owner = udev::generate(USER).unwrap().owner_rule;
    assert!(owner.starts_with(&old));
    (owner, modules)
}

/// The labels of the lines this version appends, as the check names them.
const APPENDED: [&str; 4] = [
    "streamer pads",
    "session DualSense hidraw",
    "session pads hidden from libinput",
    "proxy devices hidden from libinput",
];

fn installed(w: &World, owner: &str) {
    w.system_file(OWNER, owner);
}

#[test]
fn test_udev_rules_accept_the_recorded_owner_rule() {
    covers!("F-DOC-03");
    let w = World::new();
    let (owner, modules) = current();
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("not installed"), "{}", row.detail);
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "udev.install");
    assert!(fix.root && fix.all);

    installed(&w, &owner);
    w.system_file(MODULES, &modules);
    let row = w.row("udev-rules");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(row.fix.is_none());

    // Comments are no rules: the header and every other comment may differ.
    let rewritten: String = owner
        .lines()
        .map(|l| {
            if l.starts_with('#') {
                "# changed\n".to_owned()
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    installed(&w, &format!("# only a comment first\n\n{rewritten}"));
    assert_eq!(w.row("udev-rules").status, Ok);
}

#[test]
fn test_udev_rules_name_what_is_missing() {
    covers!("F-DOC-03");
    let w = World::new();
    let (owner, modules) = current();
    w.system_file(MODULES, &modules);

    // The rule grants another user.
    installed(&w, &owner.replace(USER, "someone-else"));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("another user"), "{}", row.detail);
    assert!(!row.detail.contains("someone-else") && !row.detail.contains(USER));

    // A device match without its line: the container cannot open it.
    let without = |needle: &str| -> String {
        owner
            .lines()
            .filter(|l| !l.contains(needle))
            .map(|l| format!("{l}\n"))
            .collect()
    };
    installed(&w, &without("id/vendor"));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    assert!(
        row.detail.contains("Steam pad (vendor 28de)"),
        "{}",
        row.detail
    );
    installed(&w, &without("static_node=uinput"));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("uinput"), "{}", row.detail);

    // Lines the version before added after its first release: outdated,
    // not broken.
    installed(&w, &without("static_node=cuse"));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("outdated"), "{}", row.detail);
    // A line no version generates is kept and counted, never a finding
    // whose fix could not remove it.
    installed(&w, &format!("{owner}KERNEL==\"extra\", OWNER=\"{USER}\"\n"));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(
        row.detail.contains("1 further line(s) kept"),
        "{}",
        row.detail
    );
}

#[test]
fn test_rule_without_streamer_lines_fails_with_a_root_fix() {
    covers!("F-DOC-03", "F-SET-12");
    let w = World::new();
    let (old, modules) = recorded();
    installed(&w, &old);
    w.system_file(MODULES, &modules);
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail, "{}", row.detail);
    for label in APPENDED {
        assert!(row.detail.contains(label), "{label}: {}", row.detail);
    }
    assert!(
        row.detail.contains("keeps every installed line"),
        "{}",
        row.detail
    );
    let found = row.fix.unwrap();
    assert_eq!(found.id, "udev.install");
    assert!(found.root && found.all);

    // One root step: the line a device copies (with sudo) and the one a
    // local caller has run through pkexec install the staged file, which
    // is the installed one with the lines appended.
    let plan = fix::plan(&w.ctx, &w.host, "udev-rules").unwrap();
    assert!(plan.root);
    let staged = w
        .ctx
        .paths
        .data_dir
        .join("setup/71-podstage-input-owner.rules");
    let install = format!("sudo install -m 644 {} {OWNER}", staged.display());
    assert!(plan.commands.contains(&install), "{:?}", plan.commands);
    let line = plan.root_shell.unwrap();
    assert!(
        line.contains(&format!("install -m 644 {} {OWNER}", staged.display())),
        "{line}"
    );
    assert!(!line.contains("sudo") && !line.contains("pkexec"), "{line}");
    let text = fs::read_to_string(&staged).unwrap();
    assert_eq!(text, current().0);
    assert_eq!(fs::read_to_string(w.host.path(OWNER)).unwrap(), old);

    // A line of them missing fails as well; all of them there passes.
    let (owner, _) = current();
    let one = owner
        .lines()
        .find(|l| l.starts_with("SUBSYSTEM==\"hidraw\""))
        .unwrap();
    installed(&w, &owner.replace(&format!("{one}\n"), ""));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail, "{}", row.detail);
    assert!(
        row.detail.contains("session DualSense hidraw"),
        "{}",
        row.detail
    );
    assert!(!row.detail.contains("streamer pads,"), "{}", row.detail);
    installed(&w, &owner);
    assert_eq!(w.row("udev-rules").status, Ok);
}

#[test]
fn test_pads_check_names_the_unhidden_kinds_while_close_desktop_steam_is_off() {
    covers!("F-DOC-14");
    assert!(Config::default().host.close_desktop_steam, "on by default");
    let w = World::new();
    let row = w.row("session-pads");
    assert_eq!(row.status, Info, "{}", row.detail);
    assert!(
        row.detail.contains("close_desktop_steam is on"),
        "{}",
        row.detail
    );
    assert!(row.fix.is_none());

    w.config(|c| c.host.close_desktop_steam = false);
    let row = w.row("session-pads");
    assert_eq!(row.status, Warn, "{}", row.detail);
    for kind in ["Xbox", "Switch", "DualSense", "app-made"] {
        assert!(row.detail.contains(kind), "{kind}: {}", row.detail);
    }
    assert!(
        row.detail.contains("close_desktop_steam is off"),
        "{}",
        row.detail
    );
    assert!(row.fix.is_none(), "a setting, no fix");
    // The rule's properties hide nothing from the desktop Steam; neither
    // row may say they do.
    for status in [true, false] {
        w.config(|c| c.host.close_desktop_steam = status);
        let detail = w.row("session-pads").detail;
        assert!(!detail.contains("hid"), "{detail}");
    }
}

#[test]
fn test_udev_modules_file_loads_cuse_at_boot() {
    covers!("F-DOC-03");
    let w = World::new();
    let (owner, modules) = current();
    installed(&w, &owner);
    let row = w.row("udev-rules");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("modules-load.d"), "{}", row.detail);
    w.system_file(MODULES, "# nothing\n");
    assert_eq!(w.row("udev-rules").status, Warn);
    w.system_file(MODULES, &modules);
    assert_eq!(w.row("udev-rules").status, Ok);
}

#[test]
fn test_udev_rules_with_a_silent_user_lookup_is_unknown() {
    covers!("F-DOC-03");
    let w = World::new();
    let (owner, modules) = recorded();
    installed(&w, &owner);
    w.system_file(MODULES, &modules);
    w.sim.on("id -un", podstage_core::run::Outcome::NoAnswer);
    let row = w.row("udev-rules");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    w.sim.on("id -un", failed(1, "x"));
    assert!(w.row("udev-rules").detail.starts_with("could not look"));
    w.sim.on("id -un", ran(0, "\n"));
    assert!(w.row("udev-rules").detail.starts_with("could not look"));
}

#[test]
fn test_uinput_must_be_writable() {
    covers!("F-DOC-03");
    let w = World::new();
    let row = w.row("uinput");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("/dev/uinput missing"), "{}", row.detail);
    w.system_file("/dev/uinput", "");
    let node = w.host.path("/dev/uinput");
    fs::set_permissions(&node, fs::Permissions::from_mode(0o666)).unwrap();
    let row = w.row("uinput");
    assert_eq!(
        (row.status, row.detail.as_str()),
        (Ok, "/dev/uinput writable")
    );
    if !rustix::process::getuid().is_root() {
        fs::set_permissions(&node, fs::Permissions::from_mode(0o400)).unwrap();
        let row = w.row("uinput");
        assert_eq!(row.status, Fail);
        assert_eq!(row.fix.unwrap().id, "udev.install");
    }
}

#[test]
fn test_cuse_node_for_the_session_uinput_proxy() {
    covers!("F-DOC-03");
    let w = World::new();
    let row = w.row("cuse");
    assert_eq!(row.status, Warn);
    assert!(row.detail.contains("/dev/cuse missing"), "{}", row.detail);
    assert_eq!(row.fix.unwrap().id, "udev.install");
    w.system_file("/dev/cuse", "");
    fs::set_permissions(w.host.path("/dev/cuse"), fs::Permissions::from_mode(0o666)).unwrap();
    assert_eq!(w.row("cuse").status, Ok);
    if !rustix::process::getuid().is_root() {
        fs::set_permissions(w.host.path("/dev/cuse"), fs::Permissions::from_mode(0o400)).unwrap();
        let row = w.row("cuse");
        assert_eq!(row.status, Warn);
        assert!(row.detail.contains("not accessible"), "{}", row.detail);
    }
}
