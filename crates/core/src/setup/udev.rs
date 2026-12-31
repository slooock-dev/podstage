//! The generated udev rule for session devices and the modules file, their
//! staging under `data_dir/setup`, and the root steps that install and
//! remove them.
//!
//! The rule gives a session's gamepads to root and opens them to one group
//! that only the session's container is in (`podman::group`), so no program
//! of the desktop's user opens one, the desktop Steam included. The access
//! entry is set by `setfacl` in a `RUN`: udev itself takes no owner or
//! group that is no system account (systemd 258 ignores it, later ones log
//! it as deprecated). A `RUN` needs an event, so the modules file loads the
//! modules behind the three static nodes at boot.
//!
//! The file is generated as a whole and replaced as a whole. The rule of
//! podstage 0.11 and older ([`OLD_RULE`]) gave the devices to the user;
//! the root step removes it when podstage wrote every rule line in it. One
//! with a line of a person stays, and the new rule wins over it by its
//! place in the order. The seat rule of 0.9
//! (`99-podstage-virtual-inputs.rules`) is not written, not required and
//! not removed here.
//!
//! The text names the stream implementation in its device-name and `phys`
//! matches. This module is the one place it occurs, and no sentence a
//! person sees is built from it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use super::words;
use crate::doctor::Host;
use crate::error::{Error, Result};
use crate::fsx;
use crate::podman::group;
use crate::run::Ctx;

/// Where the rule is installed. The name sorts behind [`OLD_RULE`] and the
/// distributions' grants (`60-`, `70-`), before `73-seat-late.rules`, which
/// hands out the access of whoever sits at the seat.
pub const SESSION_RULE: &str = "/etc/udev/rules.d/71-podstage-session.rules";
/// The rule of podstage 0.11 and older: it gave the devices to the user.
pub const OLD_RULE: &str = "/etc/udev/rules.d/71-podstage-input-owner.rules";
/// Where the modules file is installed.
pub const MODULES_FILE: &str = "/etc/modules-load.d/podstage.conf";
/// The program the rule runs. udev takes no search path.
pub const SETFACL: &str = "/usr/bin/setfacl";

/// The modules behind the static nodes, and the nodes' names in `/dev`.
pub const NODES: [&str; 3] = ["uinput", "uhid", "cuse"];

const RULE_NAME: &str = "71-podstage-session.rules";
const MODULES_NAME: &str = "podstage.conf";

/// A trigger applies the rules to the static nodes; it waits for them, so
/// a check right after the root step reads the new access.
const TRIGGER: [&str; 6] = [
    "udevadm",
    "trigger",
    "--settle",
    "--sysname-match=uinput",
    "--sysname-match=uhid",
    "--sysname-match=cuse",
];

/// The rule file, `{gid}` standing for the group. `:=` keeps a later file's
/// `MODE="0666"` off a session's pads. The group is not final: a stream
/// server of the same family that is installed on the host by itself gives
/// its own in a later file. `TAG=` drops every tag an earlier file set;
/// `TAG-="uaccess"` does not do: up to systemd 260 a removed tag still
/// matches in the first event of a udev worker, and `73-seat-late.rules`
/// opens the pad to the seat, silently. The seat of its own, where nobody
/// sits, holds that off as well when a later file sets the tag again.
/// The mode stays 0660 because its group bits are the access list's mask.
const RULE: &str = r#"# podstage: a streaming session's gamepads belong to its container.
# Written and replaced as a whole by podstage's setup. Put rules of your own
# into another file.
#
# Group {gid} is one of this user's range in /etc/subgid. Only the session's
# container is in it, so no program of the desktop opens these devices. The
# entry is set by setfacl, since udev takes no group that is no system group.
ACTION=="remove", GOTO="podstage_session_end"

# What a session makes its devices with. Other grants on them stay.
SUBSYSTEM=="misc", KERNEL=="uinput|uhid|cuse", OWNER="root", RUN+="/usr/bin/setfacl -m g:{gid}:rw $devnode"

# The session's pads, the devices an app in it makes, and its uinput proxy.
SUBSYSTEM=="cuse", KERNEL=="moonshine-uinput-*", ENV{PODSTAGE_SESSION}="1"
SUBSYSTEM=="hidraw", ATTRS{uevent}=="*HID_PHYS=moonshine/*", ENV{PODSTAGE_SESSION}="1"
SUBSYSTEM=="input", ATTRS{uevent}=="*HID_PHYS=moonshine/*", ENV{PODSTAGE_SESSION}="1"
SUBSYSTEM=="input", ATTRS{name}=="Moonshine * (sandbox)*", ENV{PODSTAGE_SESSION}="1"
SUBSYSTEM=="input", ATTRS{phys}=="moonshine/*", ENV{PODSTAGE_SESSION}="1"
ENV{PODSTAGE_SESSION}!="1", GOTO="podstage_session_end"

# Nothing on the desktop reads them: no access by seat, no libinput, no joystick.
ENV{ID_SEAT}="seat-podstage", TAG="podstage-session"
SUBSYSTEM=="input", ENV{LIBINPUT_IGNORE_DEVICE}="1", ENV{ID_INPUT_JOYSTICK}="", ENV{ID_INPUT_ACCELEROMETER}="", ENV{ID_CLASS}="podstage-session"
ENV{MAJOR}=="?*", OWNER:="root", GROUP="root", MODE:="0660", RUN+="/usr/bin/setfacl -m g:{gid}:rw $devnode"

LABEL="podstage_session_end"
"#;

const MODULES: &str = "\
# podstage: what a session makes its gamepads with. Loaded at boot, because
# the udev rule opens the devices only when they appear.
uinput
uhid
cuse
";

/// Every rule line podstage 0.1 to 0.11 wrote into [`OLD_RULE`], the user
/// left out: `{user}` stands for any login.
const OLD_LINES: [&str; 13] = [
    r#"SUBSYSTEMS=="input", ATTRS{name}=="Sunshine*", OWNER="{user}""#,
    r#"SUBSYSTEMS=="input", ATTRS{name}=="Wolf*", OWNER="{user}""#,
    r#"SUBSYSTEMS=="input", ATTRS{name}=="libvirtualhid*", OWNER="{user}""#,
    r#"SUBSYSTEMS=="input", ATTRS{name}=="*passthrough*", OWNER="{user}""#,
    r#"SUBSYSTEMS=="input", ATTRS{id/vendor}=="28de", OWNER="{user}""#,
    r#"KERNEL=="uinput", SUBSYSTEM=="misc", OPTIONS+="static_node=uinput", OWNER="{user}""#,
    r#"KERNEL=="uhid", SUBSYSTEM=="misc", OPTIONS+="static_node=uhid", OWNER="{user}""#,
    r#"KERNEL=="cuse", SUBSYSTEM=="misc", OPTIONS+="static_node=cuse", OWNER="{user}""#,
    r#"SUBSYSTEM=="cuse", KERNEL=="moonshine-uinput-*", OWNER="{user}""#,
    r#"SUBSYSTEMS=="input", ATTRS{name}=="Moonshine * (sandbox)*", OWNER="{user}""#,
    r#"SUBSYSTEM=="hidraw", ATTRS{uevent}=="*HID_PHYS=moonshine/*", OWNER="{user}""#,
    r#"SUBSYSTEM=="input", ATTRS{name}=="Moonshine * (sandbox)*", ENV{ID_INPUT_JOYSTICK}="", ENV{ID_INPUT_ACCELEROMETER}="", ENV{ID_CLASS}="podstage-session", ENV{LIBINPUT_IGNORE_DEVICE}="1""#,
    r#"SUBSYSTEM=="input", ATTRS{phys}=="moonshine/*", ENV{ID_INPUT_JOYSTICK}="", ENV{ID_INPUT_ACCELEROMETER}="", ENV{ID_CLASS}="podstage-session", ENV{LIBINPUT_IGNORE_DEVICE}="1""#,
];

/// The rule file that opens session devices to the group `gid`.
pub fn rule(gid: u32) -> String {
    RULE.replace("{gid}", &gid.to_string())
}

/// The modules file.
pub fn modules() -> &'static str {
    MODULES
}

/// The lines of `text` that are rules, in their order: not blank, not a
/// comment, trimmed. The order counts, a rule jumps over others.
pub fn rule_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// The group the installed rule `text` opens session devices to.
pub fn gid_of(text: &str) -> Option<u32> {
    let line = rule_lines(text)
        .into_iter()
        .find(|l| l.contains("setfacl -m g:"))?;
    let (_, rest) = line.split_once("setfacl -m g:")?;
    rest.split_once(':')?.0.parse().ok()
}

/// What is installed at [`OLD_RULE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OldRule {
    Absent,
    /// Every rule line is one podstage wrote, for any user.
    Ours,
    /// So many rule lines are not podstage's: the file stays.
    Kept(usize),
}

/// Looks at [`OLD_RULE`] below `host`. A byte that is no UTF-8 stands in a
/// line podstage did not write or in a comment, which is no rule.
pub fn old_rule(host: &Host) -> io::Result<OldRule> {
    let text = match fs::read(host.path(OLD_RULE)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(OldRule::Absent),
        Err(e) => return Err(e),
    };
    let foreign = rule_lines(&text).iter().filter(|l| !old_line(l)).count();
    Ok(match foreign {
        0 => OldRule::Ours,
        n => OldRule::Kept(n),
    })
}

/// `line` is one of [`OLD_LINES`] with some login in it.
fn old_line(line: &str) -> bool {
    OLD_LINES.iter().any(|old| match old.split_once("{user}") {
        None => line == *old,
        Some((head, tail)) => line
            .strip_prefix(head)
            .and_then(|l| l.strip_suffix(tail))
            .is_some_and(|user| !user.is_empty() && !user.contains(['"', ','])),
    })
}

/// The staged files: what root copies, never anything of the program's
/// own files (root cannot read an AppImage mount).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub rule: PathBuf,
    pub modules: PathBuf,
    /// The root step removes [`OLD_RULE`]: podstage wrote all of it.
    pub drop_old: bool,
}

/// Writes both files to `data_dir/setup` when they differ, the rule with
/// the group podman maps now. `Code::Invalid` when it maps none, podman's
/// own error when it does not answer: a rule without the container's group
/// would open nothing, silently. An old rule that cannot be read is an
/// error, never one to remove.
pub fn stage(ctx: &Ctx, host: &Host) -> Result<Staged> {
    let gid = group::asked(ctx)?.ok_or_else(|| Error::new(Code::Invalid, NO_RANGE))?;
    let old = old_rule(host).map_err(|e| Error::io("read", &host.path(OLD_RULE), &e))?;
    let dir = ctx.paths.data_dir.join("setup");
    let staged = Staged {
        rule: dir.join(RULE_NAME),
        modules: dir.join(MODULES_NAME),
        drop_old: old == OldRule::Ours,
    };
    fsx::write_if_changed(&staged.rule, rule(gid).as_bytes())?;
    fsx::write_if_changed(&staged.modules, MODULES.as_bytes())?;
    Ok(staged)
}

/// What a check and a refused root step say of a user podman has no group
/// range for.
pub const NO_RANGE: &str = "podman maps no group range for this user, so a session cannot be given its gamepads. Add one (usermod --add-subgids 100000-165535 <user>, a range no other user has in /etc/subgid), then run podman system migrate";

impl Staged {
    /// The root steps, in order: both files installed with mode 644, the
    /// old rule removed when podstage wrote all of it, the rules reloaded,
    /// the modules loaded (a kernel without one is no failure), the static
    /// nodes triggered.
    pub fn install_steps(&self) -> Vec<Vec<String>> {
        let install = |from: &Path, to: &str| {
            words(&["install", "-m", "644"])
                .into_iter()
                .chain([from.to_string_lossy().into_owned(), to.to_owned()])
                .collect()
        };
        let mut steps = vec![
            install(&self.rule, SESSION_RULE),
            install(&self.modules, MODULES_FILE),
        ];
        if self.drop_old {
            steps.push(words(&["rm", "-f", "--", OLD_RULE]));
        }
        steps.extend([
            words(&["udevadm", "control", "--reload"]),
            words(&["sh", "-c", "modprobe -a uinput uhid cuse || true"]),
            words(&TRIGGER),
        ]);
        steps
    }
}

/// The files the removal takes: the rule and the modules file, and
/// [`OLD_RULE`] when podstage wrote all of it. One that cannot be read
/// stays.
pub fn removed_files(host: &Host) -> Vec<&'static str> {
    let old = matches!(old_rule(host), Ok(OldRule::Ours)).then_some(OLD_RULE);
    [SESSION_RULE, MODULES_FILE]
        .into_iter()
        .chain(old)
        .collect()
}

/// The root steps that take podstage's files away and give the static
/// nodes back: the group's entry leaves them (udev never removes one), a
/// trigger applies the distribution's rules.
pub fn removal_steps(host: &Host) -> Vec<Vec<String>> {
    let files = removed_files(host);
    let rm = ["rm", "-f", "--"].into_iter().chain(files);
    let mut steps = vec![rm.map(str::to_owned).collect()];
    let gid = fs::read_to_string(host.path(SESSION_RULE))
        .ok()
        .and_then(|text| gid_of(&text));
    if let Some(gid) = gid {
        let nodes = NODES.map(|n| format!("/dev/{n}")).join(" ");
        steps.push(words(&[
            "sh",
            "-c",
            &format!("{SETFACL} -x g:{gid} {nodes} || true"),
        ]));
    }
    steps.extend([words(&["udevadm", "control", "--reload"]), words(&TRIGGER)]);
    steps
}
