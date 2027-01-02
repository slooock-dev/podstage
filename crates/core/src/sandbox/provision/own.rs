//! The sandbox's own installs of apps a library of the host has too: made in
//! the sandbox's Steam before the host had the app.

use std::ffi::OsStr;

use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::fsx::Kind;
use crate::steam::libraries::{InstalledApp, Libraries, Library};

use super::{Target, host_apps};

/// The apps of the host's libraries that are not shared, since
/// `common/<installdir>` of the sandbox is a folder of its own (no link).
/// The host's manifest over the sandbox's would tell Steam that the
/// sandbox's older files are the newer version, silently.
pub(super) fn installs<'a>(target: &Target, libs: &'a Libraries) -> Result<Vec<&'a InstalledApp>> {
    let common = target.dir("common", true)?;
    let mut own = Vec::new();
    for (_, app) in host_apps(libs) {
        let meta = common
            .lstat(OsStr::new(&app.installdir))
            .map_err(|e| Error::io("look at", &target.steamapps.join("common"), &e))?;
        if meta.is_some_and(|m| m.kind != Kind::Link) {
            own.push(app);
        }
    }
    Ok(own)
}

/// App `appid` with its library, for a share of it alone into `sid`; `own`
/// from [`installs`]. `Code::NotFound` when no library holds it,
/// `Code::Invalid` when the sandbox installed it itself.
pub(super) fn to_share<'a>(
    sid: &Sid,
    libs: &'a Libraries,
    own: &[&InstalledApp],
    appid: u32,
) -> Result<(&'a Library, &'a InstalledApp)> {
    let Some(found) = host_apps(libs).find(|(_, a)| a.appid == appid) else {
        let library = match libs.shared {
            Some(_) => "Steam library of this host",
            None => "library of the desktop Steam",
        };
        let detail = format!("app {appid} is not installed in a {library}");
        return Err(Error::new(Code::NotFound, detail));
    };
    if own.contains(&found.1) {
        let detail = format!("sandbox {sid} installed app {appid} itself, nothing is shared");
        return Err(Error::new(Code::Invalid, detail));
    }
    Ok(found)
}
