//! The upright picture of a Steam game, as the sandbox's own Steam keeps it
//! for its library page: `appcache/librarycache/<appid>/library_600x900.jpg`,
//! or `library_capsule.jpg` in a folder below that is named by a hash.
//! Steam loads it when it first shows the game, so most games have none;
//! nothing is fetched here. The HOME is a session place: no link is
//! followed, and the first bytes say what the file is.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::api::SteamGamesQuery;

use crate::config;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened};
use crate::games::art::{self, Served};
use crate::paths::steam_home;
use crate::run::Ctx;

use super::{seat_shown, signed_in};

const CACHE: &str = "appcache/librarycache";
const UPRIGHT: &str = "library_600x900.jpg";
const CAPSULE: &str = "library_capsule.jpg";
/// Letters of the hash that names a folder.
const HASH: usize = 40;

/// The folder of `appid` in the cache of `home` and the file in it.
fn find(home: &Path, appid: u32) -> Option<(Folder, OsString)> {
    let rel: PathBuf = [steam_home::ROOT, CACHE, &appid.to_string()]
        .iter()
        .collect();
    let dir = fsx::beneath::find_dir(home, &rel).ok()??;
    let holds = |dir: &Folder, name: &str| matches!(dir.lstat(OsStr::new(name)), Ok(Some(meta)) if meta.kind == Kind::Regular);
    if holds(&dir, UPRIGHT) {
        return Some((dir, UPRIGHT.into()));
    }
    let hashed = |n: &OsString| {
        n.to_str()
            .is_some_and(|n| n.len() == HASH && n.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let mut names: Vec<OsString> = dir.names().ok()?.into_iter().filter(hashed).collect();
    names.sort();
    names
        .iter()
        .filter_map(|name| dir.open_dir(name).ok())
        .find(|below| holds(below, CAPSULE))
        .map(|below| (below, CAPSULE.into()))
}

/// Whether [`art`] has one; the file is not read.
pub(super) fn has(home: &Path, appid: u32) -> bool {
    find(home, appid).is_some()
}

/// The picture of `appid` in the sandbox of `query`, as in
/// [`super::games`]. `Code::NotFound` without one.
pub fn art(ctx: &Ctx, query: &SteamGamesQuery, appid: u32) -> Result<Served> {
    let none = || Error::new(Code::NotFound, format!("no picture of app {appid}"));
    let cfg = config::load(ctx)?;
    let seats = signed_in(ctx, &cfg);
    let seat = seat_shown(&cfg, &seats, query.sandbox.as_ref())?.ok_or_else(none)?;
    let (dir, name) = find(&seat.home, appid).ok_or_else(none)?;
    match dir.open_regular(&name) {
        Ok(Opened::Regular(file, meta)) => art::picture(file, &meta).ok_or_else(none),
        _ => Err(none()),
    }
}
