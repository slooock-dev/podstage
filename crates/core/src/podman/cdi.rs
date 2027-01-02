//! The NVIDIA CDI spec without the `disable-device-node-modification` hook
//! (R-RUN-16).
//!
//! NVIDIA's spec carries a hook that mounts a file over
//! `/proc/driver/nvidia/params`. Nested sandboxes inherit it as a locked
//! mount, and the kernel refuses a fresh procfs while a locked mount
//! covers part of `/proc`, so a nested sandbox inside the session fails
//! to start. The hook only stops the driver from creating `/dev/nvidia*`
//! nodes, which a rootless container cannot do anyway.
//!
//! The spec names driver-versioned library paths, so it is generated at
//! every start. A failed generation removes the old spec: the container
//! then gets the system spec and fails loudly instead of running against
//! a stale driver. The spec folder is handed to podman whole
//! (`--cdi-spec-dir`), so it holds the spec alone: nvidia-ctk writes into
//! a scratch folder beside it, and the spec is renamed into place only when
//! its content changes.
//!
//! On a host without NVIDIA's graphics libraries the spec has none either:
//! nvidia-ctk names what the host has. The part podstage fetched
//! ([`Part`]) is then added to the generated spec's mounts. nvidia-ctk's
//! own ways do not do it: `--library-search-path` works in its CSV mode
//! only, and with `--driver-root` it looks for every library there, the
//! host's compute ones too. A host with its own libraries gets nvidia-ctk's
//! spec byte for byte.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podstage_proto::Code;
use serde_json::{Value, json};

use super::nvidia::Part;
use crate::error::{Error, Result};
use crate::fsx;
use crate::run::{Cmd, Ctx, Outcome};

/// The hook left out of the generated spec.
const DROPPED_HOOK: &str = "disable-device-node-modification";

const SPEC: &str = "nvidia.yaml";
/// The output name that makes nvidia-ctk write JSON, which every YAML
/// reader takes. Its name decides, `--format` does not.
const JSON: &str = "nvidia.json";

/// How the spec mounts a library, as nvidia-ctk writes it.
const MOUNT_OPTIONS: [&str; 5] = ["ro", "nosuid", "nodev", "rbind", "rprivate"];

const GENERATE_TIMEOUT: Duration = Duration::from_secs(60);

/// Generates the spec into `data_dir/setup/cdi/nvidia.yaml` and returns
/// that folder, for `--cdi-spec-dir`. `Ok(None)` when no spec could be
/// generated (no `nvidia-ctk`, no answer, a failure, no file written, or
/// the new spec could not be put in place); the old spec is removed then.
/// An error when the old spec cannot be removed: it would stay in use,
/// silently.
///
/// `part`: the fetched graphics part this host needs. Its 64-bit side is
/// added to the spec, and no spec is then an error: the system's own would
/// start a container without a picture, silently.
pub fn spec(ctx: &Ctx, part: Option<&Part>) -> Result<Option<PathBuf>> {
    let setup = ctx.paths.data_dir.join("setup");
    let dir = setup.join("cdi");
    let target = dir.join(SPEC);
    let part = part.filter(|p| p.gives64());
    let generated = match part {
        None => generate(ctx, &setup, SPEC),
        Some(part) => match generate(ctx, &setup, JSON) {
            Some(bytes) => Some(with_part(&bytes, part)?),
            None => None,
        },
    };
    if let Some(bytes) = generated {
        match fsx::write_if_changed(&target, &bytes) {
            Ok(_) => return Ok(Some(dir)),
            Err(e) => log::warn!("the generated CDI spec is not in place: {e}"),
        }
    }
    if part.is_some() {
        return Err(no_spec("nvidia-ctk wrote none, the log names the reason"));
    }
    match fs::remove_file(&target) {
        Ok(()) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io("remove the old CDI spec", &target, &e)),
    }
}

/// The JSON spec `bytes` with the mounts of `part`, but for a library it
/// mounts already: the host has that one.
fn with_part(bytes: &[u8], part: &Part) -> Result<Vec<u8>> {
    let mut spec: Value =
        serde_json::from_slice(bytes).map_err(|e| no_spec(&format!("no JSON: {e}")))?;
    let edits = spec
        .as_object_mut()
        .map(|s| s.entry("containerEdits").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut);
    let mounts = edits
        .map(|e| e.entry("mounts").or_insert_with(|| json!([])))
        .and_then(Value::as_array_mut)
        .ok_or_else(|| no_spec("its containerEdits hold no list of mounts"))?;
    let name = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
    let there: Vec<String> = mounts
        .iter()
        .filter_map(|m| m.get("containerPath")?.as_str().map(name))
        .collect();
    for (host, target) in part.mounts() {
        if there.contains(&name(&target)) {
            continue;
        }
        let host = host
            .to_str()
            .ok_or_else(|| no_spec("the data folder is not UTF-8"))?;
        mounts.push(json!({
            "hostPath": host,
            "containerPath": target,
            "options": MOUNT_OPTIONS,
        }));
    }
    serde_json::to_vec_pretty(&spec).map_err(|e| no_spec(&e.to_string()))
}

fn no_spec(why: &str) -> Error {
    Error::new(
        Code::Internal,
        format!("no CDI spec with NVIDIA's fetched graphics part: {why}"),
    )
}

/// The spec nvidia-ctk generates as `name` in a scratch folder under
/// `setup`; None with a log line when there is none. The scratch folder is
/// removed.
fn generate(ctx: &Ctx, setup: &Path, name: &str) -> Option<Vec<u8>> {
    let scratch = match scratch_dir(setup) {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!(
                "no scratch folder for the CDI spec under {}: {e}",
                setup.display()
            );
            return None;
        }
    };
    let out = scratch.join(name);
    let cmd = Cmd::new("nvidia-ctk")
        .args([
            "cdi",
            "generate",
            "--disable-hook",
            DROPPED_HOOK,
            "--output",
        ])
        .arg(&out)
        .timeout(GENERATE_TIMEOUT);
    let spec = match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => match fs::read(&out) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                log::warn!("{} wrote no spec: {e}", cmd.display());
                None
            }
        },
        Outcome::Ran {
            status, out, err, ..
        } => {
            log::warn!("{} failed (exit {status}): {out}{err}", cmd.display());
            None
        }
        Outcome::NoAnswer => {
            log::warn!("{} gave no answer within {:?}", cmd.display(), cmd.timeout);
            None
        }
        Outcome::NotFound => {
            log::info!("nvidia-ctk is not installed, no CDI spec of podstage's own");
            None
        }
    };
    if let Err(e) = fs::remove_dir_all(&scratch) {
        log::warn!("cannot remove {}: {e}", scratch.display());
    }
    spec
}

/// A new empty folder `.cdi-<random>.tmp` in `setup`, beside the spec
/// folder and on its file system. Each generation has its own: instances
/// share the data folder.
fn scratch_dir(setup: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(setup)?;
    let keys = RandomState::new();
    let mut attempt = 0u32;
    loop {
        let random = keys.hash_one((std::process::id(), attempt, SystemTime::now()));
        let dir = setup.join(format!(".cdi-{random:016x}.tmp"));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => attempt += 1,
            Err(e) => return Err(e),
        }
    }
}
