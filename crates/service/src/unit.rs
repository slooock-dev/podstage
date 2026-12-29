//! The record of the build the service serves (F-SVC-03). The core owns
//! it (`served`): what is written, by which process, and how a missing or
//! stale record reads to whoever decides about a restart. The service
//! only writes it at its start and never restarts itself.

use std::path::Path;

use podstage_core::run::Ctx;
use podstage_core::served;

/// Records the build `launcher` holds for this process, when it runs in
/// the unit's cgroup under `proc_root`; see `served::record`.
pub fn record_served(ctx: &Ctx, launcher: &Path, proc_root: &Path) -> bool {
    served::record(ctx, launcher, std::process::id(), proc_root)
}
