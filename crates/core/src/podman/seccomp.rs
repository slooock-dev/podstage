//! The seccomp profile of a session container (R-RUN-17): podman's
//! default with `kcmp(2)` allowed and nothing else changed.
//!
//! The stream server inside needs `kcmp`; podman's default allows it only
//! with CAP_SYS_PTRACE, and that capability cannot be granted: bubblewrap,
//! which every Steam and Proton start goes through, refuses to run with a
//! capability it did not expect. The profile is derived anew at each
//! start, so a podman update of its default carries over, and written
//! only when its content changes, through a temp sibling and a rename: a
//! `podman run` reading it at that moment sees the old or the new file.
//!
//! The text is the one 0.10 wrote: JSON with sorted keys, `", "` and
//! `": "` as separators and every character outside printable ASCII
//! escaped (Python's `json.dumps(sort_keys=True)`), written by
//! [`json_compact`] from a `serde_json::Value`, whose map sorts its keys.
//! The recordings under `tests/golden/seccomp` pin it byte for byte.
//!
//! Without podman's default no profile can be derived, and the start is
//! refused: podman's default as it is would gate `kcmp`, and the stream
//! server's frame import cache would fall back to comparing inodes,
//! silently. podman reads the default where podman runs. A local podman
//! shares this file system, so a named file that is not here refuses. A
//! remote service (podman-remote, as in the control container) reads the
//! host's file, which this file system need not hold: its path is taken
//! as named and the bytes come through the service, from a throwaway
//! container of the session image that binds the file read-only. The
//! derived file's path holds on either side: the control container mounts
//! the data folder at its host path.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::calls::{answer, decode};
use super::group;
use crate::error::{Error, Result};
use crate::fsx;
use crate::pyjson::json_compact;
use crate::run::{Cmd, Ctx};

/// podman's built-in location, used when `podman info` names none.
const FALLBACK: &str = "/usr/share/containers/seccomp.json";

const INFO_TIMEOUT: Duration = Duration::from_secs(15);

/// Where the throwaway container of a remote read sees podman's default.
const REMOTE_TARGET: &str = "/run/podstage-seccomp-default.json";

/// What the remote read waits: a container start and one `cat`.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// What a session start asks of podman at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The derived profile's path.
    pub profile: PathBuf,
    /// podman's cgroup manager.
    pub manager: Option<String>,
    /// The host's number of the session's device group; None when podman's
    /// map does not hold it ([`group::host_gid`]).
    pub gid: Option<u32>,
}

/// Writes the derived profile to `data_dir/setup/seccomp-kcmp.json` and
/// returns that path, for `--security-opt seccomp=<path>`. podman's
/// default is the file `podman info` names (containers.conf can point
/// elsewhere), else `/usr/share/containers/seccomp.json`, below `root`
/// (the folder the host's `/usr` lies below) for a local podman; a remote
/// service's is read through it (module doc). Errors: `Code::NoAnswer`
/// when podman is silent; no default profile, one that is no JSON or not
/// shaped as a profile, and a failed write. A refusal leaves the derived
/// file as it was.
///
/// With the path comes what the same `podman info` says beside it: a
/// session start asks podman once for all of it.
pub fn asked(ctx: &Ctx, root: &Path) -> Result<Asked> {
    let (source, bytes, (manager, gid)) = default_profile(ctx, root)?;
    let invalid = |why: String| {
        Error::new(
            Code::Internal,
            format!("podman's seccomp profile {} {why}", source.display()),
        )
        .with("path", source.to_string_lossy().into_owned())
    };
    let parsed: Value =
        serde_json::from_slice(&bytes).map_err(|e| invalid(format!("is no JSON: {e}")))?;
    let derived = allow_kcmp(parsed).map_err(|why| invalid(why.to_owned()))?;
    let text = json_compact(&derived).map_err(|e| {
        Error::new(
            Code::Internal,
            format!("cannot write a seccomp profile: {e}"),
        )
    })?;
    let path = ctx.paths.data_dir.join("setup").join("seccomp-kcmp.json");
    fsx::write_if_changed(&path, &text)?;
    Ok(Asked {
        profile: path,
        manager,
        gid,
    })
}

/// [`Asked::manager`] and [`Asked::gid`].
type Facts = (Option<String>, Option<u32>);

/// The default profile podman applies, asked for rather than assumed:
/// its path and its bytes, with podman's cgroup manager and the device
/// group. A local podman's is read here, a remote service's through the
/// service ([`read_remote`]).
fn default_profile(ctx: &Ctx, root: &Path) -> Result<(PathBuf, Vec<u8>, Facts)> {
    let cmd = Cmd::new("podman")
        .args(group::INFO_ARGS)
        .timeout(INFO_TIMEOUT);
    let info: Info = decode(&cmd, &answer(ctx, &cmd)?)?;
    let host = info.host.unwrap_or_default();
    let facts = (
        host.cgroup_manager,
        host.id_mappings.and_then(|m| m.host_gid()),
    );
    let named = host
        .security
        .and_then(|s| s.seccomp_profile_path)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    if host.service_is_remote {
        let source = named.unwrap_or_else(|| PathBuf::from(FALLBACK));
        let bytes = read_remote(ctx, &source)?;
        return Ok((source, bytes, facts));
    }
    let fallback = root.join(FALLBACK.trim_start_matches('/'));
    let source = named
        .into_iter()
        .chain([fallback.clone()])
        .find(|p| p.is_file())
        .ok_or_else(|| {
            Error::new(
                Code::Internal,
                format!(
                    "podman names no seccomp profile that exists, and {} does not exist",
                    fallback.display()
                ),
            )
        })?;
    let bytes = fs::read(&source).map_err(|e| Error::io("read", &source, &e))?;
    Ok((source, bytes, facts))
}

/// The bytes of `source` on the remote service's side: `podman run` of the
/// session image (which a start has checked to exist; never pulled), no
/// network, `source` bound read-only and printed by `cat`. A file the
/// service cannot bind or read refuses with podman's words; a path a bind
/// cannot spell (relative, not UTF-8, holding `:`) refuses before any
/// container runs.
fn read_remote(ctx: &Ctx, source: &Path) -> Result<Vec<u8>> {
    let spelled = source
        .to_str()
        .filter(|s| s.starts_with('/') && !s.contains(':'))
        .ok_or_else(|| {
            Error::new(
                Code::Invalid,
                format!(
                    "podman's service names the seccomp profile {}, which a bind cannot carry",
                    source.display()
                ),
            )
        })?;
    let cmd = Cmd::new("podman")
        .args([
            "run",
            "--rm",
            "--pull=never",
            "--network=none",
            "--security-opt",
            "label=disable",
            "--volume",
        ])
        .arg(format!("{spelled}:{REMOTE_TARGET}:ro"))
        .args(["--entrypoint", "cat"])
        .arg(ctx.paths.session_image())
        .arg(REMOTE_TARGET)
        .timeout(READ_TIMEOUT);
    match answer(ctx, &cmd) {
        Ok(out) => Ok(out.into_bytes()),
        Err(mut e) => {
            e.detail = format!(
                "podman's service names the seccomp profile {spelled} and does not read it: {}",
                e.detail
            );
            Err(e.with("path", spelled.to_owned()))
        }
    }
}

/// `profile` with `kcmp` removed from every rule, a rule left without
/// names dropped (an empty `names` list is invalid), and one rule allowing
/// `kcmp` appended. A rule with the legacy single `name` and no `names`
/// stays as it is (dropped only when it names `kcmp`): dropped, the calls
/// it allows would be denied in the container. Everything else stays as
/// it is.
fn allow_kcmp(mut profile: Value) -> std::result::Result<Value, &'static str> {
    let Value::Object(map) = &mut profile else {
        return Err("is no JSON object");
    };
    let rules = match map.remove("syscalls") {
        None => Vec::new(),
        Some(Value::Array(rules)) => rules,
        Some(_) => return Err("has a \"syscalls\" that is no list"),
    };
    let mut kept = Vec::with_capacity(rules.len() + 1);
    for rule in rules {
        let Value::Object(mut rule) = rule else {
            return Err("has a syscall rule that is no object");
        };
        if !rule.contains_key("names")
            && let Some(name) = rule.get("name")
        {
            if name.as_str() != Some("kcmp") {
                kept.push(Value::Object(rule));
            }
            continue;
        }
        let names = match rule.remove("names") {
            None => Vec::new(),
            Some(Value::Array(names)) => names,
            Some(_) => return Err("has a syscall rule whose \"names\" is no list"),
        };
        let names: Vec<Value> = names
            .into_iter()
            .filter(|n| n.as_str() != Some("kcmp"))
            .collect();
        if !names.is_empty() {
            rule.insert("names".into(), Value::Array(names));
            kept.push(Value::Object(rule));
        }
    }
    let mut allow = Map::new();
    allow.insert("names".into(), Value::Array(vec![Value::from("kcmp")]));
    allow.insert("action".into(), Value::from("SCMP_ACT_ALLOW"));
    kept.push(Value::Object(allow));
    map.insert("syscalls".into(), Value::Array(kept));
    Ok(profile)
}

/// The part of `podman info --format json` read here.
#[derive(Deserialize)]
struct Info {
    host: Option<Host>,
}

#[derive(Deserialize, Default)]
struct Host {
    /// podman-remote: files the service reads lie on its side.
    #[serde(rename = "serviceIsRemote", default)]
    service_is_remote: bool,
    security: Option<Security>,
    #[serde(rename = "cgroupManager")]
    cgroup_manager: Option<String>,
    #[serde(rename = "idMappings")]
    id_mappings: Option<group::Mapping>,
}

#[derive(Deserialize)]
struct Security {
    #[serde(rename = "seccompProfilePath")]
    seccomp_profile_path: Option<String>,
}
