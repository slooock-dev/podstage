//! The share of a game of the desktop's Steam that the Steam of a
//! `library_rw` sandbox is to update.

use std::ffi::OsStr;

use podstage_proto::Sid;

use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::run::Ctx;
use crate::steam::installed::Steamapps;
use crate::steam::libraries;
use crate::steam::shared::Place;

use super::super::upper::{self, Purge};
use super::{Target, app, guarded, own};

/// Shares `appid` with sandbox `sid` as [`app`] does and asks its Steam for
/// the update, from the build the desktop's manifest names. The sandbox's
/// manifest is set to the desktop's: one that is ahead may be one of an
/// update in the overlay, which `library_rw` does not mount, and with it
/// Steam takes the desktop's old files for the new ones, silently. The upper
/// goes, which would hide the new files from a later overlay. `base`: the
/// build of the desktop's this order did that for. While it names that one
/// still, what the sandbox has is of this order: a half download, or a
/// manifest ahead since the desktop's folder itself is.
pub(crate) fn for_update(ctx: &Ctx, sid: &Sid, appid: u32, base: Option<u64>) -> Result<()> {
    app(ctx, sid, appid)?;
    let (_lock, home, _) = guarded(ctx, sid, None)?;
    let target = Target::new(&home)?;
    let libs = libraries::host(ctx)?;
    let own = own::installs(&target, &libs)?;
    let (lib, app) = own::to_share(sid, &libs, &own, appid)?;
    let at = Steamapps::of(&Place::Home, &home);
    if base == Some(app.buildid) && !upper::has(ctx, &home, &lib.path, &app.installdir) {
        return at.ask_update(appid);
    }
    if upper::purge(ctx, &home, &lib.path, &app.installdir)? == Purge::ThroughLink {
        return Err(upper::refusal(&lib.path));
    }
    let host_dir = Folder::open_beneath(&lib.steamapps(), &[], false)
        .map_err(|e| Error::io("open", &lib.steamapps(), &e))?;
    target
        .dir("", false)?
        .copy_in(
            OsStr::new(&target.manifest(appid)),
            &host_dir,
            app.manifest.file_name().unwrap_or_default(),
        )
        .map_err(|e| Error::io("copy", &app.manifest, &e))?;
    at.ask_afresh(appid)
}
