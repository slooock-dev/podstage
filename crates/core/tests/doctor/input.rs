//! The input checks: setfacl, the installed udev rule against the
//! generated one, the modules file, and the session group's entry on
//! /dev/uinput, /dev/uhid and /dev/cuse.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use podstage_core::run::Outcome;
use podstage_core::setup::{fix, udev};
use podstage_proto::api::CheckStatus::{Fail, Ok, Warn};
use podstage_testkit::fake_podman::{self, DEVICE_GID};
use podstage_testkit::{covers, golden};
use rustix::fs::{XattrFlags, setxattr};

use super::world::{USER, World, ran};

const INFO: &str = "podman info --format json";

/// A machine whose podman maps the group range.
fn world() -> World {
    let w = World::new();
    w.sim.on(INFO, ran(0, &fake_podman::info().to_string()));
    w
}

fn installed(w: &World) {
    w.system_file(udev::SESSION_RULE, &udev::rule(DEVICE_GID));
    w.system_file(udev::MODULES_FILE, udev::modules());
}

/// The owner rule 0.10 installed, as recorded for the user `player1`.
fn old_rule() -> String {
    let path = golden::path("udev/player1/expected/tree/data/setup/71-podstage-input-owner.rules");
    fs::read_to_string(path)
        .unwrap()
        .replace("Impl-A", "Sunshine")
        .replace("impl-a", "sunshine")
        .replace("impl-b", "moonshine")
}

/// Gives the node `abs` the access list `entries` of tag, permissions and
/// id, in the kernel's form.
fn list(w: &World, abs: &str, entries: &[(u16, u16, u32)]) {
    let mut bytes = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(perm.to_le_bytes());
        bytes.extend(id.to_le_bytes());
    }
    let node = w.host.path(abs);
    setxattr(
        &node,
        "system.posix_acl_access",
        &bytes,
        XattrFlags::empty(),
    )
    .unwrap();
}

const NOBODY: u32 = u32::MAX;

/// The list udev's rule leaves on a node for the group `gid`.
fn opened(gid: u32, perm: u16, mask: u16) -> [(u16, u16, u32); 5] {
    [
        (0x01, 6, NOBODY),
        (0x04, 0, NOBODY),
        (0x08, perm, gid),
        (0x10, mask, NOBODY),
        (0x20, 0, NOBODY),
    ]
}

#[test]
fn test_udev_rules_accept_what_setup_installs() {
    covers!("F-DOC-03", "F-SET-12");
    let w = world();
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("not installed"), "{}", row.detail);
    let fix = row.fix.unwrap();
    assert_eq!(fix.id, "udev.install");
    assert!(fix.root && fix.all);

    installed(&w);
    let row = w.row("udev-rules");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(row.fix.is_none());

    // Comments and blank lines are no rules.
    let bare: String = udev::rule_lines(&udev::rule(DEVICE_GID))
        .iter()
        .map(|l| format!("# changed\n  {l}\n\n"))
        .collect();
    w.system_file(udev::SESSION_RULE, &bare);
    assert_eq!(w.row("udev-rules").status, Ok);
    // The order counts: a rule jumps over others.
    let mut lines = udev::rule(DEVICE_GID);
    let last = lines.trim_end().rfind('\n').unwrap();
    let label = lines.split_off(last);
    w.system_file(udev::SESSION_RULE, &format!("{label}\n{lines}\n"));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("not this version's"), "{}", row.detail);
    assert_eq!(row.fix.unwrap().id, "udev.install");
}

#[test]
fn test_a_host_of_0_11_is_told_to_install_the_rule() {
    covers!("F-DOC-03", "F-SET-12");
    let w = world();
    w.system_file(udev::OLD_RULE, &old_rule());
    w.system_file(udev::MODULES_FILE, "cuse\n");
    // It gives the devices to this user, as whom a session runs: pads work,
    // in the desktop's programs too.
    let nodes = ["uinput", "uhid", "cuse"];
    for id in nodes {
        w.system_file(&format!("/dev/{id}"), "");
    }
    for id in ["udev-rules"].iter().chain(&nodes) {
        let row = w.row(id);
        assert_eq!(row.status, Warn, "{id}: {}", row.detail);
        assert!(row.detail.contains("0.11 or older"), "{}", row.detail);
        assert_eq!(row.fix.unwrap().id, "udev.install", "{id}");
    }
    // A node the old rule did not reach is shut.
    let shut = fs::Permissions::from_mode(0o000);
    fs::set_permissions(w.host.path("/dev/uhid"), shut).unwrap();
    assert_eq!(w.row("uhid").status, Fail);
    let plan = fix::plan(&w.ctx, &w.host, "udev-rules").unwrap();
    assert!(plan.root);
    let rm = format!("sudo rm -f -- {}", udev::OLD_RULE);
    assert!(plan.commands.contains(&rm), "{:?}", plan.commands);

    // Both there: the devices are the session's, the old file is a rest.
    installed(&w);
    let row = w.row("udev-rules");
    assert_eq!(row.status, Warn, "{}", row.detail);
    assert_eq!(row.fix.unwrap().id, "udev.install");

    // With a line of a person it stays, is named, and no fix is offered
    // that would not remove it.
    let mine = "KERNEL==\"hidraw9\", MODE=\"0660\"\n";
    w.system_file(udev::OLD_RULE, &format!("{}{mine}", old_rule()));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Ok, "{}", row.detail);
    for part in ["71-podstage-input-owner.rules", "1 line(s)"] {
        assert!(row.detail.contains(part), "{}", row.detail);
    }
    assert!(!row.detail.contains(USER) && !row.detail.contains("hidraw9"));
}

#[test]
fn test_a_changed_group_range_fails_with_the_fix() {
    covers!("F-DOC-03", "F-SET-12");
    let w = world();
    installed(&w);
    w.system_file(udev::SESSION_RULE, &udev::rule(527_187));
    let row = w.row("udev-rules");
    assert_eq!(row.status, Fail);
    for part in ["527187", "12899", "/etc/subgid"] {
        assert!(row.detail.contains(part), "{part}: {}", row.detail);
    }
    assert_eq!(row.fix.unwrap().id, "udev.install");
}

#[test]
fn test_without_a_group_range_no_fix_is_offered() {
    covers!("F-DOC-03", "F-SET-12");
    let w = world();
    installed(&w);
    w.system_file("/dev/uhid", "");
    let none = r#"{"host":{"idMappings":{"gidmap":[{"container_id":0,"host_id":1000,"size":1}]}}}"#;
    w.sim.on(INFO, ran(0, none));
    for id in ["udev-rules", "uhid"] {
        let row = w.row(id);
        assert_eq!(row.status, Fail, "{id}");
        assert!(row.detail.contains("--add-subgids"), "{}", row.detail);
        assert!(row.fix.is_none(), "{id}: no rule helps");
    }
}

#[test]
fn test_a_silent_podman_is_no_verdict_on_the_rule() {
    covers!("F-DOC-03");
    let w = world();
    installed(&w);
    w.system_file("/dev/uhid", "");
    w.sim.on(INFO, Outcome::NoAnswer);
    for id in ["udev-rules", "uhid"] {
        let row = w.row(id);
        assert_eq!(row.status, Warn);
        assert!(row.detail.starts_with("could not look"), "{}", row.detail);
    }
    // A missing rule is missing whatever podman says.
    fs::remove_file(w.host.path(udev::SESSION_RULE)).unwrap();
    assert_eq!(w.row("udev-rules").status, Fail);
    // One run asks podman once for all its input rows.
    w.sim.on(INFO, ran(0, &fake_podman::info().to_string()));
    w.sim.clear();
    w.run_all();
    let asked = w.sim.calls().iter().filter(|c| c.display() == INFO).count();
    assert_eq!(asked, 1);
}

#[test]
fn test_udev_modules_file_loads_all_three_at_boot() {
    covers!("F-DOC-03");
    let w = world();
    installed(&w);
    for text in ["# nothing\n", "cuse\n", "uinput\nuhid\n"] {
        w.system_file(udev::MODULES_FILE, text);
        let row = w.row("udev-rules");
        assert_eq!(row.status, Warn, "{text}");
        assert!(row.detail.contains("modules-load.d"), "{}", row.detail);
    }
    fs::remove_file(w.host.path(udev::MODULES_FILE)).unwrap();
    assert_eq!(w.row("udev-rules").status, Warn);
    w.system_file(udev::MODULES_FILE, udev::modules());
    assert_eq!(w.row("udev-rules").status, Ok);
}

#[test]
fn test_setfacl_missing_names_the_package() {
    covers!("F-DOC-14");
    let w = world();
    let row = w.row("setfacl");
    assert_eq!(row.status, Fail);
    for part in [
        "package acl",
        "dnf",
        "apt",
        "pacman",
        "zypper",
        "rpm-ostree",
    ] {
        assert!(row.detail.contains(part), "{part}: {}", row.detail);
    }
    assert!(row.fix.is_none());
    w.system_file(udev::SETFACL, "");
    let tool = w.host.path(udev::SETFACL);
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(w.row("setfacl").status, Ok);
}

#[test]
fn test_a_node_is_judged_by_the_session_groups_entry() {
    covers!("F-DOC-03", "F-SET-12");
    let w = world();
    for (id, shut) in [("uinput", Fail), ("uhid", Fail), ("cuse", Warn)] {
        let abs = format!("/dev/{id}");
        let row = w.row(id);
        assert_eq!(row.status, shut);
        assert!(row.detail.contains("missing"), "{}", row.detail);
        assert_eq!(row.fix.unwrap().id, "udev.install");

        // Open to this user or to all is not open to a session: the seat's
        // access goes at the next user switch.
        w.system_file(&abs, "");
        let node = w.host.path(&abs);
        fs::set_permissions(&node, fs::Permissions::from_mode(0o666)).unwrap();
        let row = w.row(id);
        assert_eq!(row.status, shut, "{}", row.detail);
        assert!(row.detail.contains("not open to sessions"));
        assert_eq!(row.fix.unwrap().id, "udev.install");

        // Another group, too few rights, a mask that takes them.
        for wrong in [
            opened(DEVICE_GID + 1, 6, 6),
            opened(DEVICE_GID, 4, 6),
            opened(DEVICE_GID, 6, 4),
        ] {
            list(&w, &abs, &wrong);
            assert_eq!(w.row(id).status, shut, "{wrong:?}");
        }
        list(&w, &abs, &opened(DEVICE_GID, 6, 6));
        let row = w.row(id);
        assert_eq!(row.status, Ok, "{}", row.detail);
        assert!(row.fix.is_none());
    }
}
