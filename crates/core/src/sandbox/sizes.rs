//! Disk use of a sandbox: its HOME and its overlay storage, in allocated
//! bytes as `du -sB1` counts them.

use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use podstage_proto::Sid;
use podstage_proto::api::Sizes;

use crate::config;
use crate::error::Result;
use crate::fsx;
use crate::run::{Cmd, Ctx, Outcome, Progress};

use super::{find, overlay};

/// What one `du` may take. A HOME of many files takes seconds; past this
/// its size reads as not measurable.
const DU_TIMEOUT: Duration = Duration::from_secs(120);

/// The bytes of sandbox `sid`'s HOME and of its overlay storage. `home`
/// and `overlay` are None when the HOME is no folder (nothing is
/// created) or `du` gives no total; `overlay` is 0 while no storage
/// exists. Reads only; runs `du` up to twice, each within
/// [`DU_TIMEOUT`]. `Code::NotFound` for an unknown sandbox.
pub fn measure(ctx: &Ctx, sid: &Sid, progress: &dyn Progress) -> Result<Sizes> {
    let cfg = config::load(ctx)?;
    // Resolved: `du` on a link counts the link, not the folder.
    let home = fsx::canonicalize_lax(&cfg.home_dir(&ctx.paths, find(&cfg, sid)?)?);
    let measured = ctx
        .clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if !home.is_dir() {
        return Ok(Sizes {
            sandbox: sid.clone(),
            home: None,
            overlay: None,
            measured,
        });
    }
    progress.step(&format!("measuring {}", home.display()));
    let home_bytes = du_bytes(ctx, &home);
    let storage = overlay::root(ctx, &home);
    let overlay_bytes = if storage.exists() {
        progress.step(&format!("measuring {}", storage.display()));
        du_bytes(ctx, &storage)
    } else {
        Some(0)
    };
    Ok(Sizes {
        sandbox: sid.clone(),
        home: home_bytes,
        overlay: overlay_bytes,
        measured,
    })
}

/// Allocated bytes below `path` (`-B1`, not apparent size: Steam
/// preallocates downloads as sparse files, whose apparent size about
/// doubles the real use). `du` exits non-zero when parts are unreadable
/// (overlay work folders belong to the container root's sub-uid) and
/// still prints the total, which counts. None without a number.
fn du_bytes(ctx: &Ctx, path: &Path) -> Option<u64> {
    let cmd = Cmd::new("du")
        .arg("-sB1")
        .arg("--")
        .arg(path)
        .timeout(DU_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { out, .. } => out.split_whitespace().next()?.parse().ok(),
        Outcome::NoAnswer | Outcome::NotFound => None,
    }
}
