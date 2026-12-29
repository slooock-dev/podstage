//! The own-prefix stamps (F-GAM-11, F-SAV-12): per proton game whose
//! prefix lies outside the sandbox HOMEs, the state of its own
//! `compatdata` prefix at the first start with that prefix, and the check
//! whether the sandbox ran the game there since.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::session_files::limits::OWN_PREFIX_STAMPS_FILE_BYTES;
use podstage_proto::session_files::paths::OWN_PREFIX_STAMPS;
use podstage_proto::session_files::{Loose, OwnPrefixStamp, OwnPrefixStampsFile};
use serde_json::Value as Json;

use crate::error::{Error, Result};
use crate::fsx;
use crate::games::carry::{COMPATDATA, pfx_in, prefix_stamp, read_home_file, write_home_file};
use crate::games::model::{Game, Kind, Roots};
use crate::prefix::Pfx;
use crate::run::Ctx;
use crate::saves::text::json_indent1;

/// The prefix path a proton game's stamp is keyed by: its folder outside
/// every sandbox HOME (mode shared or desktop). None for a game that runs
/// in its own `compatdata` anyway, or no proton game.
fn stamped_prefix(g: &Game) -> Option<String> {
    if g.kind != Kind::Proton {
        return None;
    }
    g.prefix()
        .host_folder()
        .map(|h| h.path().to_string_lossy().into_owned())
}

/// The prefix stamp of `g`'s own `compatdata/<appid>`, None without a
/// `pfx` folder (or umu-run's own `pfx` link, [`pfx_in`]) there. Both are
/// opened below the HOME with no link followed: a session writes them.
fn own_prefix_stamp(home: &Path, g: &Game) -> Option<i64> {
    let compat = fsx::beneath::find_dir(home, Path::new(COMPATDATA)).ok()??;
    let name = g.appid().to_string();
    let top = compat.open_dir(OsStr::new(&name)).ok()?;
    match pfx_in(&top) {
        Ok(Pfx::Folder | Pfx::Home) => Some(prefix_stamp(&compat, OsStr::new(&name))),
        Ok(Pfx::Missing | Pfx::Other) | Err(_) => None,
    }
}

/// A recorded prefix, placeholders resolved and the path folded as text,
/// names `prefix`.
fn same_prefix(roots: &Roots, raw: &str, prefix: &str) -> bool {
    let fold = |p: &str| Path::new(p).components().collect::<PathBuf>();
    roots
        .expand(raw)
        .is_ok_and(|expanded| fold(&expanded) == fold(prefix))
}

/// The stamps of `home`; none when the file is missing or does not read.
fn read_stamps(home: &Path) -> OwnPrefixStampsFile {
    read_home_file(home, OWN_PREFIX_STAMPS, OWN_PREFIX_STAMPS_FILE_BYTES)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Keeps the own-prefix stamp of every proton game of `kept` on a folder
/// outside the sandbox HOMEs from the first start with that prefix (null:
/// it had no own prefix then), keyed by game id. A game that runs in its
/// own prefix loses its stamp; one left out of this start keeps it. Never
/// taken again for the same prefix: that would hide a failure.
pub(super) fn stamp_own_prefixes(ctx: &Ctx, home: &Path, kept: &[&Game]) -> Result<()> {
    let roots = Roots::resolve(&ctx.paths);
    let last = read_stamps(home);
    let mut now = last.clone();
    for g in kept {
        let id = g.id.as_str();
        let Some(prefix) = stamped_prefix(g) else {
            now.0.retain(|(k, _)| k != id);
            continue;
        };
        let at = now.0.iter().position(|(k, _)| k == id);
        if let Some(at) = at
            && let Loose::Typed(rec) = &now.0[at].1
            && same_prefix(&roots, &rec.prefix, &prefix)
        {
            continue;
        }
        let rec = Loose::Typed(OwnPrefixStamp {
            prefix,
            stamp: own_prefix_stamp(home, g),
            extra: serde_json::Map::new(),
        });
        match at {
            Some(at) => now.0[at].1 = rec,
            None => now.0.push((id.to_owned(), rec)),
        }
    }
    if now == last {
        return Ok(());
    }
    let mut bytes = json_indent1(&now)
        .map_err(|e| Error::new(Code::Internal, format!("cannot write JSON: {e}")))?;
    bytes.push(b'\n');
    if read_home_file(home, OWN_PREFIX_STAMPS, OWN_PREFIX_STAMPS_FILE_BYTES).as_deref()
        == Some(&bytes)
    {
        return Ok(());
    }
    write_home_file(home, OWN_PREFIX_STAMPS, &bytes)
}

/// Whether the sandbox at `home` ran proton game `g`, which belongs on a
/// folder outside the sandbox HOMEs, in its own `compatdata` prefix.
///
/// None: no own `pfx`, or `g` has no such folder. False: the `pfx` is left
/// from before (unchanged since the first start with this prefix, or no
/// start since). True: made or run since, so Steam ignored
/// `STEAM_COMPAT_DATA_PATH` and the game ran without its prefix. Nothing
/// else reports that failure.
pub fn own_prefix_used(ctx: &Ctx, home: &Path, g: &Game) -> Option<bool> {
    let prefix = stamped_prefix(g)?;
    let stamp = own_prefix_stamp(home, g)?;
    let roots = Roots::resolve(&ctx.paths);
    let stamps = read_stamps(home);
    let rec = stamps
        .0
        .iter()
        .rev()
        .find(|(k, _)| k == g.id.as_str())
        .map(|(_, v)| v);
    let rec: Json = match rec {
        Some(Loose::Typed(rec)) => serde_json::to_value(rec).unwrap_or(Json::Null),
        Some(Loose::Odd(value)) => value.clone(),
        None => Json::Null,
    };
    let named = rec
        .get("prefix")
        .and_then(Json::as_str)
        .is_some_and(|raw| same_prefix(&roots, raw, &prefix));
    if !named {
        return Some(false);
    }
    Some(match rec.get("stamp") {
        None | Some(Json::Null) => true,
        Some(base) => base.as_i64().is_none_or(|base| stamp > base),
    })
}
