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

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{Error, Result};
use crate::fsx;
use crate::run::{Cmd, Ctx, Outcome};

/// The hook left out of the generated spec.
const DROPPED_HOOK: &str = "disable-device-node-modification";

const SPEC: &str = "nvidia.yaml";

const GENERATE_TIMEOUT: Duration = Duration::from_secs(60);

/// Generates the spec into `data_dir/setup/cdi/nvidia.yaml` and returns
/// that folder, for `--cdi-spec-dir`. `Ok(None)` when no spec could be
/// generated (no `nvidia-ctk`, no answer, a failure, no file written, or
/// the new spec could not be put in place); the old spec is removed then.
/// An error only when the old spec cannot be removed: it would stay in use,
/// silently.
pub fn spec(ctx: &Ctx) -> Result<Option<PathBuf>> {
    let setup = ctx.paths.data_dir.join("setup");
    let dir = setup.join("cdi");
    let target = dir.join(SPEC);
    if let Some(bytes) = generate(ctx, &setup) {
        match fsx::write_if_changed(&target, &bytes) {
            Ok(_) => return Ok(Some(dir)),
            Err(e) => log::warn!("the generated CDI spec is not in place: {e}"),
        }
    }
    match fs::remove_file(&target) {
        Ok(()) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io("remove the old CDI spec", &target, &e)),
    }
}

/// The spec nvidia-ctk generates in a scratch folder under `setup`; None
/// with a log line when there is none. The scratch folder is removed.
fn generate(ctx: &Ctx, setup: &Path) -> Option<Vec<u8>> {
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
    let out = scratch.join(SPEC);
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
