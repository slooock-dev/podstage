//! The input checks: the installed owner rule against the one setup
//! generates, the modules file, `/dev/uinput` and `/dev/cuse`, and what a
//! desktop Steam sees of session pads.
//!
//! A rootless container opens input devices only through the owner rule
//! (group access does not map through the user namespace), so a device no
//! line covers stays `root:input` and the session has no client input,
//! silently.

use std::fs;
use std::io;

use rustix::fs::Access;

use super::{Env, Finding, may};

// The rule lines live with the generator in `setup::udev`: one table for
// the file setup writes and for what this check compares.
use crate::setup::udev::{MODULES_FILE, Need, OWNER_RULE, line_for, rule_lines, rules};

/// What the owner rule check says of every installed rule that works:
/// udev of systemd 262 and newer logs the owner key for a user that is no
/// system user as deprecated. The whole access model rests on that key;
/// the line keeps the person from reading the log line as a fault.
const OWNER_DEPRECATED: &str = "udev of systemd 262 and newer logs OWNER= of a non-system user as deprecated, the rule still applies";

/// The installed owner rule against [`rules`]: present, naming this user,
/// every line of the version before and every line this version appends.
/// A missing line of either fails, the later additions of the version
/// before (`uhid`, `cuse`) warn; the fix appends what is missing and
/// rewrites no installed line (`setup::udev::appended`), so a line the
/// generator does not know (a newer version's, a person's) is kept and
/// named, never a finding with a fix that could not remove it.
pub(super) fn udev_rules(env: &Env) -> Finding {
    let installed = match fs::read(env.host.path(OWNER_RULE)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Finding::fail(
                "71-podstage-input-owner.rules is not installed, the container cannot open /dev/uinput or the streaming devices (no client input)",
            );
        }
        Err(_) => return Finding::unknown("the installed owner rule cannot be read"),
    };
    let Some(user) = env.login().map(str::to_owned) else {
        return Finding::unknown("the name of this user cannot be told (id -un)");
    };
    let have = rule_lines(&installed);
    let owner = format!("OWNER=\"{user}\"");
    if !have.iter().any(|l| l.contains(&owner)) {
        return Finding::fail(
            "the installed owner rule names another user than the one running podstage; the fix appends this user's lines",
        );
    }
    let missing = |need: Need| -> Vec<&'static str> {
        rules()
            .filter(|r| r.need == need && !have.contains(&line_for(r, &user)))
            .map(|r| r.label)
            .collect()
    };
    let core = missing(Need::Core);
    if !core.is_empty() {
        return Finding::fail(format!(
            "installed owner rule is outdated: it does not own {}, so the container cannot open those devices (no client input)",
            core.join(", ")
        ));
    }
    let appended = missing(Need::Appended);
    if !appended.is_empty() {
        return Finding::fail(format!(
            "installed owner rule lacks {}: a session cannot open its client's pads, and libinput hands session devices to the desktop. One root step appends the lines and keeps every installed line as it is",
            appended.join(", ")
        ));
    }
    match fs::read_to_string(env.host.path(MODULES_FILE)) {
        Ok(text) if rule_lines(&text).contains("cuse") => {}
        Ok(_) => return Finding::warn(MODULES_TEXT),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Finding::warn(MODULES_TEXT),
        Err(_) => return Finding::unknown("/etc/modules-load.d/podstage.conf cannot be read"),
    }
    let later = missing(Need::Later);
    if !later.is_empty() {
        return Finding::warn(format!(
            "installed owner rule is outdated, it lacks {}: the fix appends the devices added since",
            later.join(", ")
        ));
    }
    let known: Vec<String> = rules().map(|r| line_for(r, &user)).collect();
    let others = have.iter().filter(|l| !known.contains(l)).count();
    let kept = match others {
        0 => String::new(),
        n => format!(", {n} further line(s) kept as they are"),
    };
    Finding::ok(format!(
        "owner rule installed (the container owns the input devices){kept}; {OWNER_DEPRECATED}"
    ))
}

const MODULES_TEXT: &str = "/etc/modules-load.d/podstage.conf missing or without cuse, so the cuse module is not loaded at boot. Reinstall the udev rules";

pub(super) fn uinput(env: &Env) -> Finding {
    let node = env.host.path("/dev/uinput");
    match node.try_exists() {
        Ok(false) => {
            return Finding::fail("/dev/uinput missing, client input won't work").without_fix();
        }
        Err(_) => return Finding::unknown("/dev/uinput cannot be looked at"),
        Ok(true) => {}
    }
    if may(&node, Access::WRITE_OK) {
        // Granted by the installed owner rule, or by the distribution.
        Finding::ok("/dev/uinput writable")
    } else {
        Finding::fail(
            "/dev/uinput not writable, the container cannot create input devices. Install the udev rules, then re-trigger",
        )
    }
}

pub(super) fn cuse(env: &Env) -> Finding {
    let node = env.host.path("/dev/cuse");
    match node.try_exists() {
        Ok(false) => {
            return Finding::warn(
                "/dev/cuse missing (cuse kernel module), Steam Input in a stream cannot create virtual controllers",
            );
        }
        Err(_) => return Finding::unknown("/dev/cuse cannot be looked at"),
        Ok(true) => {}
    }
    if may(&node, Access::READ_OK | Access::WRITE_OK) {
        Finding::ok("/dev/cuse accessible")
    } else {
        Finding::warn(
            "/dev/cuse not accessible, Steam Input in a stream cannot create virtual controllers. The generated owner rule grants it (reinstall the udev rules)",
        )
    }
}

/// The pad kinds a desktop Steam of the same user opens: its
/// SDL reads no udev property for a pad that appears while it runs, and a
/// DualSense's hidraw node by path, so the owner rule hides none of them
/// from it.
const UNHIDDEN_PADS: &str = "Xbox, Switch, DualSense and app-made pads";

/// Session pads belong to the desktop user, so a desktop Steam of that
/// user opens them and session input reaches it. The owner rule's
/// properties keep libinput and programs that read udev off them, not the
/// desktop Steam; `close_desktop_steam` (on by default) closes it when a
/// session starts. Off, every kind reaches it; no fix, it is a setting.
pub(super) fn session_pads(env: &Env) -> Finding {
    let cfg = match env.config() {
        Ok(cfg) => cfg,
        Err(f) => return f,
    };
    if cfg.host.close_desktop_steam {
        Finding::info(format!(
            "close_desktop_steam is on: a session start closes the desktop Steam. Started again during a session, it opens the session's {UNHIDDEN_PADS}"
        ))
    } else {
        Finding::warn(format!(
            "close_desktop_steam is off: a running desktop Steam opens the session's {UNHIDDEN_PADS} (a DualSense always, the others when they appear while it runs), and their input drives it too"
        ))
        .without_fix()
    }
}
