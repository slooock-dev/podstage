//! The link check: no row, bind or HOME of a session is mounted through a
//! symbolic link inside another mount of the session, or inside a folder
//! a session container of this instance can write (`games::places`, the
//! one list host writes use too).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::config::SANDBOX_HOME;
use crate::error::{Error, Result};
use crate::games::mounts::{Cause, HomeLink};
use crate::paths;

use super::gather::absent;
use super::rows::unaliased;
use super::{Bind, Folder, LeftOut, SHARE_TARGET, Storage};

#[cfg(test)]
mod tests;

/// A mount as the destination side of the link check sees it: where it
/// lands, and where on the host a path below that comes from.
pub(super) struct Outer {
    dest: PathBuf,
    sources: Vec<PathBuf>,
}

/// The session's own mounts at their destinations.
pub(super) struct Session<'a> {
    pub libs: &'a [Folder],
    pub folders: &'a [Folder],
    pub binds: &'a [Bind],
    pub home: &'a Path,
    pub share: &'a Path,
}

impl Session<'_> {
    /// The `/home` link folder is none: `prepare` puts it right before
    /// every start, and no session writes it (each mounts it read-only,
    /// and `data/setup` is no row of any). Counted, a link left there
    /// would refuse every start before `prepare` could remove it.
    fn outers(&self) -> Vec<Outer> {
        let mut out: Vec<Outer> = self
            .libs
            .iter()
            .chain(self.folders)
            .map(|f| {
                let mut sources = vec![f.path.clone()];
                if let Storage::Overlay(d) = &f.storage {
                    sources.push(d.upper.clone());
                }
                Outer {
                    dest: f.path.clone(),
                    sources,
                }
            })
            .collect();
        out.extend(self.binds.iter().map(|b| Outer {
            dest: b.dest.clone(),
            sources: vec![b.host.clone()],
        }));
        out.push(Outer {
            dest: SANDBOX_HOME.into(),
            sources: vec![self.home.to_path_buf()],
        });
        out.push(Outer {
            dest: SHARE_TARGET.into(),
            sources: vec![self.share.to_path_buf()],
        });
        out
    }
}

/// What stops a path from being mounted where it is written.
#[derive(Debug)]
pub(super) enum Hazard {
    /// The link (first) lies in the folder (second): an outer row of the
    /// session or a folder a session can write.
    Link(PathBuf, PathBuf),
    /// The part (first) could not be resolved, for the reason (second).
    Unresolved(PathBuf, String),
}

impl Hazard {
    fn cause(self) -> Cause {
        match self {
            Hazard::Link(_, outer) => Cause::LinkInside(outer),
            Hazard::Unresolved(part, why) => Cause::Unresolved(part, why),
        }
    }
}

/// Leaves out every library and folder with a link inside an outer row of
/// the session or inside a folder of `writable` (`Cause::LinkInside`), or
/// with a part on its way that could not be resolved
/// (`Cause::Unresolved`); refuses a bind or the HOME with either, on the
/// destination side or the source side.
pub(super) fn check(
    s: &Session,
    writable: &[PathBuf],
    link: Option<&HomeLink>,
    left_out: &mut Vec<LeftOut>,
) -> Result<(Vec<Folder>, Vec<Folder>)> {
    let session = s.outers();
    let mut kept = |list: &[Folder]| -> Vec<Folder> {
        let mut good = Vec::new();
        for f in list {
            match link_below(&f.path, &session).or_else(|| planted(&f.path, writable)) {
                Some(hazard) => left_out.push(LeftOut {
                    path: f.path.clone(),
                    cause: hazard.cause(),
                }),
                None => good.push(f.clone()),
            }
        }
        good
    };
    let libs = kept(s.libs);
    let folders = kept(s.folders);
    let refuse = |path: &Path, hazard: Hazard| {
        let detail = match hazard {
            Hazard::Link(through, outer) => format!(
                "{} would be mounted through the link {} inside {}, which may point anywhere",
                path.display(),
                through.display(),
                outer.display()
            ),
            unresolved => format!("{}: {}", path.display(), unresolved.cause().detail()),
        };
        Err(Error::new(Code::Invalid, detail))
    };
    let home_dest = Path::new(SANDBOX_HOME);
    for dest in std::iter::once(home_dest).chain(s.binds.iter().map(|b| b.dest.as_path())) {
        if let Some(found) = link_below(dest, &session) {
            return refuse(dest, found);
        }
    }
    let sources = std::iter::once(s.home).chain(s.binds.iter().map(|b| b.host.as_path()));
    for source in sources {
        let source = unaliased(source.to_path_buf(), link);
        if let Some(found) = planted(&source, writable) {
            return refuse(&source, found);
        }
    }
    Ok((libs, folders))
}

/// The first link met resolving the host path `path` whose parent, as it
/// resolves, lies in a folder of `writable`, with that folder
/// ([`Hazard::Link`]). podman follows a source's links on the host, and a
/// container that writes the folder may have planted it: the mount would
/// land where it points. A link whose parent lies in no such folder is
/// the user's own (`/home` to `var/home`) and is followed, its target's
/// links checked in turn: the walk resolves as `paths::resolve` does, each
/// parent resolved when its link is met, without a call of its own. A
/// part that is gone, cannot be looked at or read, and a chain past
/// `crate::fsx::LINKS_MAX`, end the walk as not proven safe
/// ([`Hazard::Unresolved`]): where they lead is not known.
///
/// What holds: a link is seen when it lies in a folder `writable` names
/// (the current config's and the running sessions',
/// [`crate::games::places::writable`]), as the
/// folders resolve at this check. Not seen: a link planted in a folder no
/// config entry and no running session names any more (a removed
/// sandbox's kept HOME, a past runtime HOME, an entry since removed or set
/// read-only); the walk follows it like the user's own, silently. Below a
/// game folder, where a device may mount writable, a game whose folder is
/// reached through such a link leading out of every game folder is left
/// out before this check (`games::outward`). Between
/// this check and podman's own resolve the folders can change: the user's
/// processes write them, and so does every running session container of
/// this instance. A link planted in that window redirects that one mount
/// to its target, silently.
fn planted(path: &Path, writable: &[PathBuf]) -> Option<Hazard> {
    let mut out = PathBuf::from("/");
    let mut todo: Vec<OsString> = Vec::new();
    paths::push_parts(&mut todo, path);
    let mut links = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&part);
        match fs::symlink_metadata(&next) {
            Ok(m) if m.file_type().is_symlink() => {}
            Ok(_) => {
                out = next;
                continue;
            }
            Err(e) => return Some(Hazard::Unresolved(next, e.to_string())),
        }
        if let Some(outer) = writable.iter().find(|w| out.starts_with(w)) {
            return Some(Hazard::Link(next, outer.clone()));
        }
        links += 1;
        if links > crate::fsx::LINKS_MAX {
            let why = format!("a chain of more than {} links", crate::fsx::LINKS_MAX);
            return Some(Hazard::Unresolved(next, why));
        }
        let target = match fs::read_link(&next) {
            Ok(target) => target,
            Err(e) => return Some(Hazard::Unresolved(next, e.to_string())),
        };
        if target.is_absolute() {
            out = PathBuf::from("/");
        }
        paths::push_parts(&mut todo, &target);
    }
    None
}

/// The first link met resolving the host path `path` whose parent lies
/// in a folder of `game_folders` and whose target, resolved
/// ([`paths::resolve`]), lies in none of them, None without one: the
/// rule of `games::outward`, walked as [`planted`] walks. A device
/// may mount writable below a game folder, so a session can plant a link
/// there that no folder of `writable` names any more once its writer is
/// gone; followed, podman binds wherever it points, silently. A part that
/// cannot be looked at or read, and a chain past `crate::fsx::LINKS_MAX`, end
/// the walk with None: [`planted`] leaves that folder out as unresolved.
pub(crate) fn outward_link(path: &Path, game_folders: &[PathBuf]) -> Option<PathBuf> {
    let inside = |p: &Path| game_folders.iter().any(|f| p.starts_with(f));
    let mut out = PathBuf::from("/");
    let mut todo: Vec<OsString> = Vec::new();
    paths::push_parts(&mut todo, path);
    let mut links = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&part);
        match fs::symlink_metadata(&next) {
            Ok(m) if m.file_type().is_symlink() => {}
            Ok(_) => {
                out = next;
                continue;
            }
            Err(_) => return None,
        }
        if inside(&out) && !inside(&paths::resolve(&next)) {
            return Some(next);
        }
        links += 1;
        if links > crate::fsx::LINKS_MAX {
            return None;
        }
        let target = fs::read_link(&next).ok()?;
        if target.is_absolute() {
            out = PathBuf::from("/");
        }
        paths::push_parts(&mut todo, &target);
    }
    None
}

/// The first host path below an outer row of `dest` that is a link, with
/// the outer's host folder it lies in ([`Hazard::Link`]), or that cannot
/// be looked at ([`Hazard::Unresolved`]). The container resolves a mount's
/// destination inside its own tree: through a link the mount lands where
/// the link points there.
///
/// What holds: every link below one of this session's own mounts, as it
/// stands at this check, is seen, whoever planted it; no list of writable
/// folders is read. Not seen: a link planted between this check and the
/// start. It still cannot reach the host: the runtime resolves a
/// destination inside the container's root (crun as `openat2` with
/// `RESOLVE_IN_ROOT`), so an absolute link or `..` lands in the
/// container's own tree, at worst over the session's own system or HOME.
fn link_below(dest: &Path, outers: &[Outer]) -> Option<Hazard> {
    for outer in outers {
        let Ok(rel) = dest.strip_prefix(&outer.dest) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        for source in &outer.sources {
            let mut at = source.clone();
            for part in rel.components() {
                at.push(part);
                match fs::symlink_metadata(&at) {
                    Ok(m) if m.file_type().is_symlink() => {
                        return Some(Hazard::Link(at, source.clone()));
                    }
                    Ok(_) => {}
                    Err(e) if absent(&e) => break,
                    Err(e) => return Some(Hazard::Unresolved(at, e.to_string())),
                }
            }
        }
    }
    None
}
