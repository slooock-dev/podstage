//! Setup: doctor, setup plan, fixes, image, update check, uninstall.

use std::collections::BTreeMap;

use super::is_false;
use crate::ids::Sid;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Every check of one doctor run; `finished` is when it ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
    pub finished: u64,
}

/// One check. fix is its fix id (checks may share one), none without a fix; fix_root: the fix
/// runs as root, through a root shell line; fix_all: fix all runs it. fix_by_hand: setup.applied
/// takes this check id, since the doctor cannot read the fix's effect back; a property of the
/// check, also while it offers no fix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub id: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub group: CheckGroup,
    pub name: String,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub status: CheckStatus,
    pub detail: String,
    pub fix: Option<String>,
    pub fix_root: bool,
    pub fix_all: bool,
    pub fix_by_hand: bool,
}

/// What podstage setup does: the checks, the staged files, the commands, the root part as one
/// shell line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupPlan {
    pub checks: Vec<DoctorCheck>,
    pub staged: BTreeMap<String, String>,
    pub commands: Vec<String>,
    pub root_shell: Option<String>,
    pub finished: u64,
}

/// check: a DoctorCheck.id, not its fix id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixQuery {
    pub check: String,
}

/// The commands of one fix; nothing runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixPlan {
    pub check: String,
    pub commands: Vec<String>,
    pub root: bool,
    pub root_shell: Option<String>,
}

/// check: a DoctorCheck.id, not its fix id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixRequest {
    pub check: String,
}

/// The user part ran; a root part comes back as `root_shell`: a device copies it and reports its
/// output to `setup.applied`, a local caller has `setup.fix_run` run it through pkexec.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixResult {
    pub check: String,
    pub done: bool,
    pub output: String,
    pub root_shell: Option<String>,
}

/// Fixes of every WARN and FAIL check by DoctorCheck.id: done, failed with output, skipped with
/// reason, and the root items as one root_shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixAll {
    pub done: Vec<String>,
    pub failed: BTreeMap<String, String>,
    pub skipped: BTreeMap<String, String>,
    pub root: Vec<RootItem>,
    pub root_shell: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootItem {
    pub checks: Vec<String>,
    pub commands: Vec<String>,
}

/// check: a DoctorCheck.id whose fix runs as root; absent: the root items of fix all. The line
/// is the one the core stages from a doctor run of its own; no request names it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

/// What a root line run through pkexec did. ok: every item of it went through. output: what it
/// printed, at most its first 64 KiB. done and failed: the checks a fix line's markers mark, as
/// setup.applied answers its output; both empty for the root part of the uninstall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootRun {
    pub ok: bool,
    pub output: String,
    pub done: Vec<String>,
    pub failed: Vec<String>,
}

/// Exactly one of them: output of a root shell line (its markers), or check, a DoctorCheck.id
/// whose commands ran by hand.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// The checks marked done and failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub done: Vec<String>,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageBuilt {
    pub image: String,
    pub message: String,
}

/// Removed images and the bytes they freed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pruned {
    pub count: u32,
    pub freed: u64,
}

/// The latest release against this version. `install`: `setup.update_install` can put it in place
/// of this one; `why`, a catalog sentence, says what is in the way where it cannot. Neither is set
/// for a release that is not newer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub newer: bool,
    pub url: String,
    pub image_rebuild: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub install: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// The release to install, as [`UpdateInfo::latest`] named it: any other one is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateInstall {
    pub version: String,
}

/// The service restarts as `version`. Whether that one stayed is in `hello` and in
/// `ServiceStatus.update` after it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateHandoff {
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UninstallInventory {
    pub items: Vec<UninstallItem>,
}

/// One part of the install, or a piece of it, and what the uninstall of
/// the request it was asked with does with it. `why` is None exactly for
/// [`UninstallState::Removed`]; `detail` holds data only (paths, ports,
/// image names, sandbox ids). `sandboxes`: the ids a sandboxes row names,
/// those its detail shows; empty in every other row. A key occurs more
/// than once when a part's pieces fare differently.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UninstallItem {
    #[serde(deserialize_with = "crate::unknown::read")]
    pub key: UninstallKey,
    pub label: String,
    pub present: bool,
    #[serde(deserialize_with = "crate::unknown::read")]
    pub state: UninstallState,
    #[serde(default, deserialize_with = "crate::unknown::read")]
    pub why: Option<UninstallWhy>,
    pub detail: String,
    pub sandboxes: Vec<String>,
    pub root: bool,
}

str_enum! {
    /// The parts the uninstall answers.
    UninstallKey {
        Udev = "udev",
        Ports = "ports",
        Mdns = "mdns",
        Images = "images",
        Unit = "unit",
        Head = "head",
        Host = "host",
        Desktop = "desktop",
        Sandboxes = "sandboxes",
        Data = "data",
        Config = "config",
    }
}

str_enum! {
    /// What the uninstall of a request does with a part: removes it, keeps
    /// it (a part whose option the request leaves off too), or did not
    /// look at it (it may be there; nothing of it is removed).
    UninstallState {
        Removed = "removed",
        Kept = "kept",
        Unread = "unread",
    }
}

str_enum! {
    /// Why a part stays or was not looked at. Its sentence is a catalog
    /// key (`podstage_core::setup::uninstall::why_text`).
    UninstallWhy {
        SharedFolder = "shared_folder",
        OtherInstall = "other_install",
        Unjudged = "unjudged",
        ShowsKeptEntry = "shows_kept_entry",
        FirewallSilent = "firewall_silent",
        FileUnreadable = "file_unreadable",
        NoAnswer = "no_answer",
        DefaultInstance = "default_instance",
        Failed = "failed",
        OptionOff = "option_off",
        NotConfirmed = "not_confirmed",
    }
}

/// Sandbox ids as one string, `a,b` (an id holds no comma), so a query and
/// a body spell the list alike. The empty string is the empty list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SidList(pub Vec<Sid>);

impl std::fmt::Display for SidList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ids: Vec<&str> = self.0.iter().map(Sid::as_str).collect();
        f.write_str(&ids.join(","))
    }
}

impl Serialize for SidList {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SidList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        if text.is_empty() {
            return Ok(SidList::default());
        }
        let ids: Result<Vec<Sid>, _> = text.split(',').map(Sid::parse).collect();
        ids.map(SidList).map_err(serde::de::Error::custom)
    }
}

/// The options of an uninstall; the inventory takes them as query
/// parameters and answers for exactly them. sandbox_ids: the sandboxes the
/// person confirmed, the only ones removed with sandboxes; required there
/// by the uninstall itself, optional for the inventory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallRequest {
    #[serde(default, skip_serializing_if = "is_false")]
    pub sandboxes: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_ids: Option<SidList>,
}

/// The root part and the transient unit that runs the uninstall after `delay_s`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UninstallHandoff {
    pub commands: Vec<String>,
    pub root_shell: Option<String>,
    pub unit: String,
    pub delay_s: u32,
}

str_enum! {
    CheckGroup {
        Host = "host",
        Streaming = "streaming",
        Web = "web",
    }
}

str_enum! {
    CheckStatus {
        Ok = "ok",
        Warn = "warn",
        Fail = "fail",
        Info = "info",
    }
}
