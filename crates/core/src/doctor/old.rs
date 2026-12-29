//! What an older version left behind: its web unit and its images. Each
//! check reports and names a fix of its own that is never part of fix all.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde::Deserialize;

use super::image::size_text;
use super::{CALL_TIMEOUT, Env, Finding, Lan};
use crate::podman::image::{RECIPE_LABEL, SRC_HASH_LABEL};
use crate::run::{Cmd, Ctx, Outcome};

/// The user unit of the older version. It listens on the web port of the
/// older version's config, which may be this version's.
pub(crate) const OLD_UNIT: &str = "podstage-web.service";

/// One `Key=value` property of `systemctl show` output.
pub(super) fn property<'a>(out: &'a str, key: &str) -> Option<&'a str> {
    out.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .map(str::trim)
}

/// What `systemctl [--user] show <unit>` tells of a unit.
pub(super) struct UnitState {
    pub(super) loaded: bool,
    pub(super) active: bool,
    pub(super) enabled: bool,
}

/// `systemctl show` of `unit`; the finding of a check that cannot tell
/// when systemctl is missing, silent or fails.
pub(super) fn unit_state(env: &Env, unit: &str, user: bool) -> Result<UnitState, Finding> {
    let mut args = Vec::new();
    if user {
        args.push("--user");
    }
    let property_list = "--property=LoadState,ActiveState,UnitFileState";
    args.extend(["show", unit, property_list]);
    match env.ask("systemctl", &args) {
        Outcome::Ran { status: 0, out, .. } => Ok(UnitState {
            loaded: property(&out, "LoadState") == Some("loaded"),
            active: property(&out, "ActiveState") == Some("active"),
            enabled: property(&out, "UnitFileState").is_some_and(|s| s.starts_with("enabled")),
        }),
        Outcome::NoAnswer => Err(Finding::unknown("systemctl gave no answer")),
        Outcome::NotFound => Err(Finding::unknown("systemctl is not installed")),
        Outcome::Ran { status, .. } => Err(Finding::unknown(format!(
            "systemctl failed (exit {status})"
        ))),
    }
}

/// The older version's unit, when it is enabled or running. Running, it
/// conflicts only when one of its processes holds this version's web
/// port; on another port it runs beside this version. Which port it takes
/// is read from the listeners, never from the older version's config.
/// Enabled and stopped, it starts at login on a port this check cannot
/// know. Disabling it is a single fix of its own and never part of fix
/// all.
pub(super) fn old_unit(env: &Env) -> Finding {
    let state = match unit_state(env, OLD_UNIT, true) {
        Ok(state) => state,
        Err(f) => return f,
    };
    if !state.loaded {
        return Finding::ok(format!("no {OLD_UNIT}"));
    }
    let how = match (state.enabled, state.active) {
        (true, true) => "enabled and running",
        (true, false) => {
            return Finding::warn(format!(
                "{OLD_UNIT} of an older version is enabled: it starts at login on the web port of the older version's config and, if that is this version's port, keeps the web service of this version from listening"
            ));
        }
        (false, true) => "running",
        (false, false) => {
            return Finding::ok(format!(
                "{OLD_UNIT} is installed, not enabled and not running"
            ));
        }
    };
    let port = match env.lan() {
        Ok(Lan::On(port)) => port,
        Ok(Lan::Off(why)) => {
            return Finding::info(format!(
                "{OLD_UNIT} of an older version is {how}, beside this version, which listens on no TCP port ({why})"
            ))
            .with_fix();
        }
        Err(f) => return f,
    };
    match holds(env, port) {
        Ok(true) => Finding::warn(format!(
            "{OLD_UNIT} of an older version is {how} and holds port {port}: the web service of this version cannot listen there"
        )),
        Ok(false) => Finding::info(format!(
            "{OLD_UNIT} of an older version is {how} beside the web service of this version, which listens on port {port}"
        ))
        .with_fix(),
        Err(why) => Finding::warn(format!(
            "{OLD_UNIT} of an older version is {how}; whether it holds port {port} of this version could not be read: {why}"
        )),
    }
}

/// Whether a process of [`OLD_UNIT`] listens on TCP `port`: the pids of
/// its cgroup against the pids `ss` names for the port. `ss` names the
/// processes of the caller's own user only, which the user unit's are.
/// `Err` with the reason when either is not readable.
fn holds(env: &Env, port: u16) -> Result<bool, String> {
    let show = ["--user", "show", OLD_UNIT, "--property=ControlGroup"];
    let cgroup = match env.ask("systemctl", &show) {
        Outcome::Ran { status: 0, out, .. } => property(&out, "ControlGroup")
            .filter(|c| c.starts_with('/') && !c.split('/').any(|part| part == ".."))
            .map(str::to_owned)
            .ok_or_else(|| "systemctl names no control group of it".to_owned())?,
        Outcome::NoAnswer => return Err("systemctl gave no answer".to_owned()),
        Outcome::NotFound => return Err("systemctl is not installed".to_owned()),
        Outcome::Ran { status, .. } => return Err(format!("systemctl failed (exit {status})")),
    };
    let procs = env
        .host
        .path(&format!("/sys/fs/cgroup{cgroup}/cgroup.procs"));
    let unit: BTreeSet<u32> = match fs::read_to_string(&procs) {
        Ok(text) => text.lines().filter_map(|l| l.trim().parse().ok()).collect(),
        Err(e) => return Err(format!("{}: {e}", procs.display())),
    };
    let filter = format!(":{port}");
    match env.ask("ss", &["-Hltnp", "sport", "=", &filter]) {
        Outcome::Ran { status: 0, out, .. } => Ok(pids(&out).any(|pid| unit.contains(&pid))),
        Outcome::NoAnswer => Err("ss gave no answer".to_owned()),
        Outcome::NotFound => Err("ss is not installed".to_owned()),
        Outcome::Ran { status, .. } => Err(format!("ss failed (exit {status})")),
    }
}

/// Every `pid=N` of `ss -p` output.
fn pids(out: &str) -> impl Iterator<Item = u32> + '_ {
    out.split("pid=").skip(1).filter_map(|rest| {
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse().ok()
    })
}

#[derive(Deserialize)]
struct ImageRow {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Names")]
    names: Option<Vec<String>>,
    #[serde(rename = "Labels")]
    labels: Option<BTreeMap<String, String>>,
    #[serde(rename = "Size")]
    size: Option<i64>,
    #[serde(rename = "VirtualSize")]
    virtual_size: Option<i64>,
}

/// One image of an older version: podman's id, its names as podman prints
/// them, its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OldImage {
    pub(crate) id: String,
    pub(crate) names: Vec<String>,
    pub(crate) bytes: u64,
}

/// The images an older version built: they carry the source-hash label and
/// not [`RECIPE_LABEL`], which the recipe of this and later versions sets
/// itself, so a hand build or a development base of this version is never
/// one of them. An untagged row has no name to show and is not listed
/// (`stale-images` lists this version's own superseded builds). `Err` with
/// the finding's text when podman cannot list them.
///
/// The check and its fix `old-images.remove` both read this list: the fix
/// removes exactly what the check showed, by id.
pub(crate) fn older_images(ctx: &Ctx) -> Result<Vec<OldImage>, String> {
    let filter = format!("label={SRC_HASH_LABEL}");
    let cmd = Cmd::new("podman")
        .args(["images", "--filter", &filter, "--format", "json"])
        .timeout(CALL_TIMEOUT);
    let out = match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => out,
        Outcome::NoAnswer => return Err("podman gave no answer".to_owned()),
        Outcome::NotFound => return Err("podman is not installed".to_owned()),
        Outcome::Ran { .. } => return Err("podman did not answer as expected".to_owned()),
    };
    let rows: Option<Vec<ImageRow>> = serde_json::from_str(&out)
        .map_err(|_| "podman's image listing cannot be read".to_owned())?;
    let mut found = Vec::new();
    for row in rows.into_iter().flatten() {
        let labels = row.labels.unwrap_or_default();
        if !labels.contains_key(SRC_HASH_LABEL) || labels.contains_key(RECIPE_LABEL) {
            continue;
        }
        let bytes = u64::try_from(row.virtual_size.or(row.size).unwrap_or(0)).unwrap_or(0);
        let names: Vec<String> = row.names.into_iter().flatten().collect();
        if !names.is_empty() {
            found.push(OldImage {
                id: row.id,
                names,
                bytes,
            });
        }
    }
    Ok(found)
}

/// The images of an older version ([`older_images`]). The fix removes each
/// without `--force`; podman's refusal for an image a container still uses
/// is reported and never overridden.
pub(super) fn old_images(env: &Env) -> Finding {
    let found = match older_images(env.ctx) {
        Ok(found) => found,
        Err(why) => return Finding::unknown(why),
    };
    if found.is_empty() {
        return Finding::ok("none");
    }
    let list = found
        .iter()
        .map(|old| format!("{} {}", old.names.join(", "), size_text(old.bytes)))
        .collect::<Vec<_>>()
        .join(", ");
    let total: u64 = found.iter().map(|old| old.bytes).sum();
    let all = if found.len() > 1 {
        format!(" ({} in all)", size_text(total))
    } else {
        String::new()
    };
    Finding::warn(format!(
        "images of an older version: {list}{all}. Remove them once nothing uses them"
    ))
}
