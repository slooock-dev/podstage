//! The device rules of an add or save: which host paths a device may name
//! in a game entry, and that it switches no sandbox to `library_rw`.

use std::path::Path;

use podstage_proto::{Code, Sid};
use serde_json::Value;

use crate::config::{Config, Problems, RawGame};
use crate::error::{Error, Result};
use crate::games::art;
use crate::games::model::PathUse;
use crate::ops::fs as host_fs;
use crate::run::{Caller, Ctx};

use super::{Origin, Plan};

/// The refusal of a folder a session mounts that a device named outside
/// the game folders.
const LOCAL_ONLY: &str = crate::tr_key!(
    "a device names folders a session mounts only inside the game folders; set this one at the host"
);

/// A device names host paths only inside its browse roots, the game
/// folders (`app.game_dirs`, set by a local caller only): each path of
/// [`RawGame::host_paths`] that is new (no path of the stored entry has
/// its field, text and use) and that the device named is walked with its
/// reach as the judge. A refused path the session binds (the target's
/// folder, the working folder, a tool folder, the prefix, a mount, a save
/// folder) refuses the write with `LocalOnly` (a device never widens
/// what a session mounts from the host); a refused own file or picture is
/// a field problem in `bad`. One left out would mount a folder the game
/// folders do not hold (`~/.ssh` as a writable prefix), silently. A target
/// is checked with its folder: a target that names a game folder itself
/// would bind the folder above it.
///
/// Not walked: a path the host built from its own source
/// (`origin.host_made`: a desktop shortcut, a scanned folder's
/// files), a target that is no host file
/// ([`crate::games::model::Game::host_target`]), a picture already in the
/// artwork folder. The local caller is not bounded. The start's link check
/// walks every bound path whatever its origin.
pub(super) fn bound(
    ctx: &Ctx,
    caller: &Caller,
    cfg: &Config,
    p: &Plan,
    origin: Origin,
    bad: &mut Problems,
) -> Result<()> {
    let (before, raw, game) = (p.before.as_ref(), &p.raw, &p.game);
    let reach = host_fs::reach_with(ctx, cfg, caller);
    let stored = before.map(RawGame::host_paths).unwrap_or_default();
    let mut mounted_outside = false;
    for path in raw.host_paths_of(origin.host_made) {
        let kept = stored
            .iter()
            .any(|s| s.field == path.field && s.text == path.text && s.uses == path.uses);
        let skip = kept
            || path.host_made
            || (path.field == "target" && game.host_target().is_none())
            || (path.uses == PathUse::Read && art::in_artwork(ctx, path.text));
        if skip {
            continue;
        }
        let folder = match path.field {
            "target" => Path::new(path.text).parent().and_then(Path::to_str),
            _ => None,
        };
        let bound = matches!(path.uses, PathUse::BoundRo | PathUse::BoundRw);
        for text in std::iter::once(path.text).chain(folder) {
            match reach.check(ctx, text, &path.key) {
                Ok(_) => continue,
                Err(e) if e.code == Code::Forbidden && bound => mounted_outside = true,
                Err(e) if e.code == Code::Forbidden => bad.add(&path.key, e.detail),
                Err(_) => bad.add(&path.key, "must be a path"),
            }
            break;
        }
    }
    if mounted_outside {
        return Err(Error::new(Code::LocalOnly, LOCAL_ONLY));
    }
    Ok(())
}

/// `LocalOnly` for a device whose write would switch sandboxes to
/// `library_rw` (`p.library_rw`: the overlay sandboxes that show the game
/// on Steam's own Proton in the desktop's prefix), asked or confirmed,
/// before the question: the host libraries would mount plain rw in place
/// of overlay lowerdirs, and its sessions write into the game files of the
/// host's Steam libraries. A batch's copy asks no switch and stays open.
pub(super) fn library_rw(caller: &Caller, p: &Plan) -> Result<()> {
    switch_refused(caller, &p.library_rw)
}

/// `LocalOnly` for a device when `sandboxes` would switch to `library_rw`,
/// with the extra `sandboxes` naming them: the page words the refusal from
/// them, without it a refused rename reads as if the name were host-only.
pub(in crate::ops::games) fn switch_refused(caller: &Caller, sandboxes: &[Sid]) -> Result<()> {
    if sandboxes.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = sandboxes.iter().map(Sid::as_str).collect();
    crate::ops::local_only(caller, "a switch of sandboxes to library_rw")
        .map_err(|e| e.with("sandboxes", Value::from(names)))
}
