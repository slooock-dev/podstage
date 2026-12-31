//! Which of the two manifests of a shared app is ahead, the desktop's or
//! the sandbox's, or whether both name one version.

use crate::steam::acf::Manifest;
use crate::steam::libraries::InstalledApp;
use crate::steam::vdf::Doc;

use super::{FULLY_INSTALLED, UPDATE_PENDING};

/// The desktop's manifest of `app` (`host`) is ahead of the sandbox's
/// (`own`): a higher buildid, or the same buildid with other depot
/// manifests while the desktop is fully installed and the sandbox has an
/// update pending (a depot of another app updates without the buildid
/// moving; depot ids carry no order, the pending flag is the verdict). A
/// sandbox manifest that does not parse counts as buildid 0.
pub(super) fn host_ahead(app: &InstalledApp, host: &[u8], own: &[u8]) -> bool {
    let mine = Manifest::parse(own).ok();
    let (buildid, flags) = mine.as_ref().map_or((0, 0), |m| (m.buildid, m.state_flags));
    if app.buildid != buildid {
        return app.buildid > buildid;
    }
    app.state_flags == FULLY_INSTALLED && flags & UPDATE_PENDING != 0 && depots(host) != depots(own)
}

/// The desktop's manifest (`host`) and the sandbox's (`own`) name one
/// installed version: the same buildid and `InstalledDepots`, the desktop
/// fully installed and nothing else, the sandbox fully installed with no
/// update pending. A manifest that does not parse, or names no buildid or
/// no depot, proves nothing: false.
pub(super) fn same_version(host: &[u8], own: &[u8]) -> bool {
    let (Ok(theirs), Ok(mine)) = (Manifest::parse(host), Manifest::parse(own)) else {
        return false;
    };
    let installed = depots(host);
    theirs.buildid != 0
        && theirs.buildid == mine.buildid
        && theirs.state_flags == FULLY_INSTALLED
        && mine.state_flags & FULLY_INSTALLED != 0
        && mine.state_flags & UPDATE_PENDING == 0
        && !installed.is_empty()
        && installed == depots(own)
}

/// `InstalledDepots` as (depot, manifest gid), in file order.
fn depots(bytes: &[u8]) -> Vec<(String, String)> {
    let Ok(doc) = Doc::parse(bytes) else {
        return Vec::new();
    };
    let block = ["AppState", "InstalledDepots"];
    doc.keys(&block)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|depot| {
            let gid = doc.get(&["AppState", "InstalledDepots", depot, "manifest"])?;
            Some((depot.to_owned(), gid.to_owned()))
        })
        .collect()
}
