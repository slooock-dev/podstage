//! The desktop's custom compat tools, linked into a sandbox's HOME.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind};

use super::super::compat;
use super::Target;

/// Links each folder of the desktop's `compatibilitytools.d` into the
/// sandbox's, by the resolved Steam root: only that spelling exists in
/// the container, a link through another spelling dangles there and
/// Steam remaps the games, silently (R-PRV-06). A link of another target
/// is rewritten; a real entry of the sandbox's own stays. The names
/// linked, sorted.
pub(super) fn link_custom_tools(target: &Target, root: Option<&Path>) -> Result<Vec<String>> {
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    // The host's tools folder: its entries are listed from the folder,
    // never through a link. An entry that is a link (a tool the user keeps
    // elsewhere) is linked when it leads to a folder: the sandbox's link
    // names the entry, not its target.
    let src = root.join("compatibilitytools.d");
    let entries = match Folder::open_beneath(&src, &[], false) {
        Ok(folder) => folder
            .entries()
            .and_then(Iterator::collect::<io::Result<Vec<_>>>)
            .map_err(|e| Error::io("list", &src, &e))?,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(e) => return Err(Error::io("list", &src, &e)),
    };
    let mut tools: Vec<PathBuf> = Vec::new();
    for (name, kind) in entries {
        let path = src.join(&name);
        let tool = match kind {
            Kind::Dir => true,
            Kind::Link => fs::metadata(&path).is_ok_and(|m| m.is_dir()),
            _ => false,
        };
        if tool {
            tools.push(path);
        }
    }
    tools.sort();
    let dst_path = target.home.join(compat::TOOLS);
    let dst = fsx::beneath::open_dir(&target.home, Path::new(compat::TOOLS), true)
        .map_err(|e| Error::io("create", &dst_path, &e))?;
    let mut linked = Vec::new();
    for tool in tools {
        let Some(name) = tool.file_name() else {
            continue;
        };
        let link = dst_path.join(name);
        match dst
            .lstat(name)
            .map_err(|e| Error::io("look at", &link, &e))?
        {
            Some(meta) if meta.kind == Kind::Link => {
                if dst.read_link(name).is_ok_and(|t| Path::new(&t) == tool) {
                    linked.push(name.to_string_lossy().into_owned());
                    continue;
                }
                dst.remove(name)
                    .map_err(|e| Error::io("remove", &link, &e))?;
            }
            Some(_) => continue,
            None => {}
        }
        dst.symlink(tool.as_os_str(), name)
            .map_err(|e| Error::io("link", &link, &e))?;
        linked.push(name.to_string_lossy().into_owned());
    }
    Ok(linked)
}
