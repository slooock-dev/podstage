//! The input checks: `setfacl`, the installed udev rule against the one
//! setup generates, the modules file, and the group's access to
//! `/dev/uinput`, `/dev/uhid` and `/dev/cuse`.
//!
//! A session opens its input devices through one group that only its
//! container is in (`podman::group`). A device without that group's entry
//! stays root's, and the session has no gamepad, silently; only the rule of
//! podstage 0.11 gave it to this user instead. This user is
//! not in the group, so a node is judged by its access list, never by
//! opening it: who sits at the seat may open `/dev/uinput` by a rule of the
//! distribution, and loses it at the next user switch.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{Access, getxattr};

use super::{Env, Finding, may};
use crate::setup::udev::{
    MODULES_FILE, NODES, OldRule, SESSION_RULE, SETFACL, gid_of, old_rule, rule, rule_lines,
};

/// The program the rule runs for each device. Without it udev logs one
/// line per device and the session has no gamepad.
pub(super) fn setfacl(env: &Env) -> Finding {
    if may(&env.host.path(SETFACL), Access::EXEC_OK) {
        Finding::ok(format!("{SETFACL} found"))
    } else {
        Finding::fail(format!(
            "{SETFACL} not found, so a session gets no gamepads. Install the package acl (dnf, apt or zypper install acl, pacman -S acl, rpm-ostree install acl on an image-based Fedora), then install the udev rules again"
        ))
    }
}

/// The installed rule against [`rule`] for the group podman maps now, line
/// by line and in order. Another group means the range in `/etc/subgid`
/// changed or another user ran the setup last. Then the modules file, then
/// what is left of the rule of podstage 0.11 and older.
pub(super) fn udev_rules(env: &Env) -> Finding {
    let installed = match fs::read(env.host.path(SESSION_RULE)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return if old_rule_there(env) {
                Finding::warn(
                    "71-podstage-session.rules is not installed, only the rule of podstage 0.11 or older. Sessions have gamepads with it, but programs of the desktop get them too",
                )
            } else {
                Finding::fail(
                    "71-podstage-session.rules is not installed, a session gets no gamepads",
                )
            };
        }
        Err(_) => return Finding::unknown("the installed udev rule cannot be read"),
    };
    let gid = match env.device_gid() {
        Ok(Some(gid)) => *gid,
        Ok(None) => return no_range(),
        Err(e) => return super::podman_trouble(e),
    };
    if rule_lines(&installed) != rule_lines(&rule(gid)) {
        return Finding::fail(match gid_of(&installed) {
            Some(other) if other != gid => format!(
                "the installed udev rule opens session devices to group {other}, a session of this user runs with {gid}: /etc/subgid changed, or another user ran the setup. A session gets no gamepads"
            ),
            _ => "the installed udev rule is not this version's. The fix replaces the whole file"
                .to_owned(),
        });
    }
    match fs::read_to_string(env.host.path(MODULES_FILE)) {
        Ok(text) if NODES.iter().all(|m| rule_lines(&text).contains(m)) => {}
        Ok(_) => return Finding::warn(MODULES_TEXT),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Finding::warn(MODULES_TEXT),
        Err(_) => return Finding::unknown("/etc/modules-load.d/podstage.conf cannot be read"),
    }
    match old_rule(env.host) {
        Ok(OldRule::Absent) => {
            Finding::ok("installed, only a session's container opens its gamepads")
        }
        Ok(OldRule::Ours) => Finding::warn(
            "71-podstage-input-owner.rules of podstage 0.11 or older is still there. The fix removes it",
        ),
        Ok(OldRule::Kept(n)) => Finding::ok(format!(
            "installed, only a session's container opens its gamepads. 71-podstage-input-owner.rules of podstage 0.11 or older stays, {n} line(s) in it are not podstage's. Move them to a file of your own and delete it"
        )),
        Err(_) => Finding::unknown("71-podstage-input-owner.rules cannot be read"),
    }
}

/// The rule of podstage 0.11 and older gives a session's devices to this
/// user. A session runs as this user, so it opens them too.
fn old_rule_there(env: &Env) -> bool {
    matches!(old_rule(env.host), Ok(OldRule::Ours | OldRule::Kept(_)))
}

const MODULES_TEXT: &str = "/etc/modules-load.d/podstage.conf is missing or does not name uinput, uhid and cuse, so a session may get no gamepads after a restart. Install the udev rules again";

/// No rule can help: podman gives this user's containers no group.
fn no_range() -> Finding {
    Finding::fail(crate::setup::udev::NO_RANGE).without_fix()
}

/// The virtual controllers of Steam Input, through the session's proxy.
pub(super) fn uinput(env: &Env) -> Finding {
    match node(env, "/dev/uinput") {
        Node::Open => Finding::ok("/dev/uinput is open to sessions"),
        Node::Missing => Finding::fail(
            "/dev/uinput missing, Steam Input in a session cannot create virtual controllers",
        ),
        Node::Shut => Finding::fail(
            "/dev/uinput is not open to sessions, Steam Input in one cannot create virtual controllers. Install the udev rules",
        ),
        Node::Said(f) => f,
    }
}

/// Every gamepad of a session is a `uhid` device.
pub(super) fn uhid(env: &Env) -> Finding {
    match node(env, "/dev/uhid") {
        Node::Open => Finding::ok("/dev/uhid is open to sessions"),
        Node::Missing => {
            Finding::fail("/dev/uhid missing (uhid kernel module), a session gets no gamepads")
        }
        Node::Shut => Finding::fail(
            "/dev/uhid is not open to sessions, one gets no gamepads. Install the udev rules",
        ),
        Node::Said(f) => f,
    }
}

pub(super) fn cuse(env: &Env) -> Finding {
    match node(env, "/dev/cuse") {
        Node::Open => Finding::ok("/dev/cuse is open to sessions"),
        Node::Missing => Finding::warn(
            "/dev/cuse missing (cuse kernel module, on Fedora in the package kernel-modules-extra), Steam Input in a session cannot create virtual controllers",
        ),
        Node::Shut => Finding::warn(
            "/dev/cuse is not open to sessions, Steam Input in one cannot create virtual controllers. Install the udev rules",
        ),
        Node::Said(f) => f,
    }
}

/// What a session finds at a node.
enum Node {
    Open,
    Missing,
    Shut,
    /// It could not be told, or no group exists to look for.
    Said(Finding),
}

fn node(env: &Env, abs: &str) -> Node {
    let path = env.host.path(abs);
    match path.try_exists() {
        Ok(false) => return Node::Missing,
        Err(_) => return Node::Said(Finding::unknown(format!("{abs} cannot be looked at"))),
        Ok(true) => {}
    }
    let gid = match env.device_gid() {
        Ok(Some(gid)) => *gid,
        Ok(None) => return Node::Said(no_range()),
        Err(e) => return Node::Said(super::podman_trouble(e)),
    };
    match group_opens(&path, gid) {
        Ok(true) => Node::Open,
        Ok(false) if old_rule_there(env) && owned(&path) => Node::Said(Finding::warn(format!(
            "{abs} is open to this user and so to programs of the desktop too, by the rule of podstage 0.11 or older. Install the udev rules"
        ))),
        Ok(false) => Node::Shut,
        Err(_) => Node::Said(Finding::unknown(format!(
            "the access list of {abs} cannot be read"
        ))),
    }
}

/// This user owns `path` and may read and write it.
fn owned(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|m| m.uid() == rustix::process::getuid().as_raw() && m.mode() & 0o600 == 0o600)
}

/// `path`'s access list lets the group `gid` read and write. No list is no
/// entry.
fn group_opens(path: &Path, gid: u32) -> io::Result<bool> {
    let mut list = [0u8; 1024];
    match getxattr(path, "system.posix_acl_access", &mut list) {
        Ok(n) => Ok(entry_opens(&list[..n], gid)),
        Err(rustix::io::Errno::NODATA | rustix::io::Errno::OPNOTSUPP) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The kernel's form of an access list: a version word, then entries of a
/// tag, permissions and an id, little endian. The mask bounds every named
/// group.
fn entry_opens(list: &[u8], gid: u32) -> bool {
    const GROUP: u16 = 0x08;
    const MASK: u16 = 0x10;
    const RW: u16 = 0o6;
    let (mut group, mut mask) = (0, RW);
    let (entries, _) = list.get(4..).unwrap_or_default().as_chunks::<8>();
    for &[t0, t1, p0, p1, i0, i1, i2, i3] in entries {
        let tag = u16::from_le_bytes([t0, t1]);
        let perm = u16::from_le_bytes([p0, p1]);
        let id = u32::from_le_bytes([i0, i1, i2, i3]);
        match tag {
            GROUP if id == gid => group = perm,
            MASK => mask = perm,
            _ => {}
        }
    }
    group & mask & RW == RW
}
