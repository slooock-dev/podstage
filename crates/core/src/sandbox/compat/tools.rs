//! The compat tools a sandbox can run: Steam's own and the ones of its
//! `compatibilitytools.d`, by the names Steam maps a game to.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
use std::path::Path;

use super::TOOLS;
use crate::error::{Error, Result};
use crate::fsx::{self, Kind};
use crate::steam::vdf::Doc;

/// One of Steam's own tools: `proton_<a-z0-9_>`, `steamlinuxruntime` or
/// `steamlinuxruntime_<a-z0-9>`. An overlay sandbox's Steam installs them
/// itself.
pub fn official(tool: &str) -> bool {
    let lower = |s: &str, underscore: bool| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || (underscore && b == b'_'))
    };
    if let Some(rest) = tool.strip_prefix("proton_") {
        return lower(rest, true);
    }
    match tool.strip_prefix("steamlinuxruntime") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('_').is_some_and(|r| lower(r, false)),
        None => false,
    }
}

/// Whether the sandbox can run `tool`: Steam's own, or one of `usable`
/// ([`usable_tools`]).
pub fn tool_usable(tool: &str, usable: &BTreeSet<String>) -> bool {
    usable.contains(tool) || official(tool)
}

/// The tools of the sandbox's `compatibilitytools.d` (the shared links
/// and the sandbox's own folders), by the names their
/// `compatibilitytool.vdf` declares: Steam maps a game by that name, never
/// by the folder's or the shown one, and a tool counted by its folder name
/// drops a mapping Steam runs, silently. An entry whose vdf is missing or
/// does not read counts by its folder name ([`declared`]). Empty without
/// the folder. A folder that cannot be listed is an error, not "no
/// tools": read as empty, it would drop every custom mapping.
pub fn usable_tools(home: &Path) -> Result<BTreeSet<String>> {
    listed(home, true)
}

/// [`usable_tools`] without the entries nothing is known of: a link to a
/// tool the desktop no longer has leads nowhere, and Steam runs nothing by
/// its name.
pub(super) fn present_tools(home: &Path) -> Result<BTreeSet<String>> {
    listed(home, false)
}

fn listed(home: &Path, by_folder: bool) -> Result<BTreeSet<String>> {
    let dir = home.join(TOOLS);
    let folder = match fsx::beneath::find_dir(home, Path::new(TOOLS)) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Ok(BTreeSet::new()),
        Err(e) => return Err(Error::io("list", &dir, &e)),
    };
    let entries = folder
        .entries()
        .and_then(Iterator::collect::<io::Result<Vec<_>>>)
        .map_err(|e| Error::io("list", &dir, &e))?;
    let mut tools = BTreeSet::new();
    for (name, kind) in entries {
        match declared(&folder, &dir, &name, kind) {
            Some(names) if !names.is_empty() => tools.extend(names),
            _ if by_folder => {
                tools.insert(name.to_string_lossy().into_owned());
            }
            _ => {}
        }
    }
    Ok(tools)
}

/// Where a tool folder declares its tools, and the keys of that block.
const TOOL_VDF: &str = "compatibilitytool.vdf";
const TOOL_BLOCK: [&str; 2] = ["compatibilitytools", "compat_tools"];
/// The most a `compatibilitytool.vdf` is read to.
const TOOL_VDF_BYTES_MAX: u64 = 1 << 20;

/// The tools the `compatibilitytool.vdf` of entry `name` (of `kind`) of
/// the tools folder `folder` (at `dir`) declares. None when it is
/// missing, does not read or does not parse (logged, a missing one not):
/// the entry then counts by its folder name, as 0.10 counted every entry,
/// so a mapping to it is kept rather than dropped on a guess. A link (a
/// desktop tool the provisioner linked in, or one a session planted) is
/// followed only to read that one bounded regular file, never a fifo;
/// what it yields is whether a mapping stays, nothing is written through
/// it.
fn declared(folder: &fsx::Folder, dir: &Path, name: &OsStr, kind: Kind) -> Option<Vec<String>> {
    let tool = match kind {
        Kind::Dir => folder.open_dir(name),
        Kind::Link => folder.read_link(name).and_then(|target| {
            let base = folder.real_path()?;
            fsx::Folder::open_beneath(&base.join(target), &[], false)
        }),
        _ => return None,
    };
    let file = dir.join(name).join(TOOL_VDF);
    let read = tool.and_then(|t| t.read_regular(OsStr::new(TOOL_VDF), TOOL_VDF_BYTES_MAX));
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return None,
        Err(e) if crate::fsx::absent(&e) => {
            return None;
        }
        Err(e) => {
            log::warn!(
                "{}: {e}; the tool counts by its folder name",
                file.display()
            );
            return None;
        }
    };
    match Doc::parse(&bytes) {
        Ok(doc) => Some(
            doc.keys(&TOOL_BLOCK)?
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ),
        Err(e) => {
            log::warn!(
                "{}: {}; the tool counts by its folder name",
                file.display(),
                e.detail
            );
            None
        }
    }
}
