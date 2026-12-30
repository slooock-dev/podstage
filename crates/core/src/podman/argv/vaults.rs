//! The save vault binds of a sandbox session, built from
//! [`super::Vaults`] in the session-files contract's form (Bases): the
//! sandbox's vault root `saves/<sandbox>` while one of its own vaults
//! syncs and each shared vault `saves/_shared/<game>`, writable at their
//! own path; the `lock` of each vault, read-only over itself. They are the
//! only binds in the saves ([`super::own`]) and meet every other guarded
//! folder: a vault that is, holds or lies in the config folder, in either
//! spelling and also where the config folder is the saves, refuses the
//! start, since the sandbox would see the config. The link check passes
//! them like every other bind, the saves counting as a folder sessions
//! write.

use std::fs;
use std::path::PathBuf;

use podstage_proto::Sid;
use podstage_proto::session_files::paths::SHARED_VAULT;

use crate::error::{Error, Result};
use crate::fsx::absent;
use crate::games::mounts::HomeLink;
use crate::run::Ctx;

use super::gather::{bind, check_binds, must_be_dir, not_found};
use super::{Bind, Vaults};
use crate::games::places::Own;

/// The binds of `vaults` for the sandbox `sid`, each landing at its own
/// path (`/home/<user>` unaliased, as every bind's destination). Refused
/// with `Code::NotFound` when a vault root or a lock is not on the host
/// (the service creates both before the start; podman would create a
/// folder in their place), `Code::Invalid` when one cannot be spelled,
/// meets a guarded folder of `own` other than the saves, or lands where a
/// bind of `taken` lands.
pub(super) fn binds(
    ctx: &Ctx,
    sid: &Sid,
    vaults: &Vaults,
    own: &Own,
    link: Option<&HomeLink>,
    taken: &[Bind],
) -> Result<Vec<Bind>> {
    let saves = ctx.paths.saves_dir();
    let mut roots: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    let mut games: Vec<&str> = vaults.sandbox.iter().map(|g| g.as_str()).collect();
    games.sort_unstable();
    games.dedup();
    if !games.is_empty() {
        let root = saves.join(sid.as_str());
        let locks = games.iter().map(|g| root.join(g).join("lock")).collect();
        roots.push((root, locks));
    }
    let mut shared: Vec<&str> = vaults.shared.iter().map(|g| g.as_str()).collect();
    shared.sort_unstable();
    shared.dedup();
    for game in shared {
        let root = saves.join(SHARED_VAULT).join(game);
        let lock = root.join("lock");
        roots.push((root, vec![lock]));
    }
    let mut out = Vec::new();
    for (root, locks) in roots {
        must_be_dir(&root, "save vault")?;
        out.push(bind(root, false, link));
        for lock in locks {
            match fs::metadata(&lock) {
                Ok(_) => {}
                Err(e) if absent(&e) => return Err(not_found("save vault lock", &lock)),
                Err(e) => return Err(Error::io("look at", &lock, &e)),
            }
            out.push(bind(lock, true, link));
        }
    }
    check_binds(&out, "save vault bind", |p| own.hit_vault(p), taken)?;
    Ok(out)
}
