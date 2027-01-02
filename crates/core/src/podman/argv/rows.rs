//! The folder rows and binds of a session: the host libraries, the game
//! folders and extra mounts, the binds. Each row is mounted or left out
//! with its [`Cause`]; a bind that cannot be right refuses the start.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_proto::Code;

use crate::config::folders::spellings;
use crate::config::{SANDBOX_HOME, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx::absent;
use crate::games::mounts::{self, Cause, HomeLink, MountRow, Origin};
use crate::paths;
use crate::run::Ctx;
use crate::sandbox::overlay;

use super::gather::{must_be_dir, not_found, spellable};
use super::{Bind, Folder, LeftOut, SHARE_TARGET, Storage};
use crate::games::places::{self, HostFolders, Own, other_home, plain_cause};
pub(super) use crate::games::places::{extra_entry, unaliased};

#[cfg(test)]
mod tests;

/// What decides a row besides its own path: the HOME its overlays belong
/// to, the `/home` link, the folders no session may see.
pub(super) struct Judge<'a> {
    pub ctx: &'a Ctx,
    pub home: &'a Path,
    pub link: Option<&'a HomeLink>,
    pub own: &'a Own<'a>,
}

impl Judge<'_> {
    /// The libraries of `found` (from [`library_paths`]): overlays, plain
    /// binds with `library_rw` but for this host's own library, which only
    /// the run that installs writes.
    pub fn libraries(
        &self,
        found: &HostFolders,
        library_rw: bool,
        left_out: &mut Vec<LeftOut>,
    ) -> Vec<Folder> {
        found
            .paths
            .iter()
            .filter_map(|path| {
                let spelled = unaliased(paths::normalize(path), self.link);
                let writable = library_rw && found.shared.as_ref() != Some(path);
                self.folder(&spelled, path, writable, left_out)
            })
            .collect()
    }

    /// `libs` for a session that writes of them the folders `games` alone
    /// ([`Parts::updating`](super::Parts::updating)): each one it would
    /// write is read-only, with those below it mounted over it.
    pub fn updating(
        &self,
        mut libs: Vec<Folder>,
        games: &[PathBuf],
        left_out: &mut Vec<LeftOut>,
    ) -> Vec<Folder> {
        for lib in &mut libs {
            if lib.storage == Storage::Plain {
                lib.storage = Storage::ReadOnly;
            }
        }
        for game in games {
            let path = unaliased(paths::normalize(game), self.link);
            let held =
                |lib: &Folder| lib.storage == Storage::ReadOnly && path.starts_with(&lib.path);
            if libs.iter().any(held) {
                libs.extend(self.folder(&path, game, true, left_out));
            }
        }
        libs
    }

    /// Game folders and extra mounts: folded, merged, checked. The overlay
    /// slot keeps the first spelling as written (0.10's formula: another
    /// spelling orphans the folder's overlay data, silently).
    pub fn folders(
        &self,
        wanted: Vec<MountRow>,
        left_out: &mut Vec<LeftOut>,
    ) -> Result<Vec<Folder>> {
        let mut written: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
        let folded: Vec<MountRow> = wanted
            .into_iter()
            .map(|r| {
                let path = unaliased(paths::normalize(&r.path), self.link);
                written.entry(path.clone()).or_insert(r.path);
                MountRow { path, ..r }
            })
            .collect();
        let mut out = Vec::new();
        for r in mounts::merge(folded) {
            let spelled = written.get(&r.path).unwrap_or(&r.path);
            if let Some(f) = self.folder(&r.path, spelled, r.writable, left_out) {
                must_be_dir(&f.path, "mount source")?;
                out.push(f);
            }
        }
        Ok(out)
    }

    /// One folder at `path` (folded); its overlay slot from `written`.
    /// None when it is left out.
    pub fn folder(
        &self,
        path: &Path,
        written: &Path,
        writable: bool,
        left_out: &mut Vec<LeftOut>,
    ) -> Option<Folder> {
        let path = path.to_path_buf();
        let storage = if writable {
            Storage::Plain
        } else {
            Storage::Overlay(overlay::dirs(self.ctx, self.home, written))
        };
        // A `,` splits the overlay options, which name the folder itself
        // (lowerdir), its upper and its work: podman 6.2.1 fails the start
        // on one. A plain bind has no options.
        let unspellable = match &storage {
            Storage::Overlay(d) => [path.as_path(), &d.upper, &d.work]
                .iter()
                .any(|p| !spellable(p, true)),
            Storage::Plain | Storage::ReadOnly => false,
        };
        let cause = if unspellable {
            Some(Cause::Unspellable)
        } else {
            plain_cause(&path, &spellings(&path), self.own, self.link)
        };
        match cause {
            Some(cause) => {
                left_out.push(LeftOut { path, cause });
                None
            }
            None => Some(Folder { path, storage }),
        }
    }

    /// The binds, folded; refused when one cannot be spelled, covers what
    /// the session owns, takes its source from a guarded folder ([`Own`]),
    /// lands in another user's folder below the read-only `/home`, or has
    /// no source.
    pub fn binds(&self, given: &[Bind]) -> Result<Vec<Bind>> {
        let cache = Path::new(SANDBOX_HOME).join(".cache/podstage");
        let mut out: Vec<Bind> = Vec::new();
        for b in given {
            let host = paths::normalize(&b.host);
            let dest = unaliased(paths::normalize(&b.dest), self.link);
            let refuse = |why: &str| {
                Err(Error::new(
                    Code::Invalid,
                    format!("bind {} -> {}: {why}", host.display(), dest.display()),
                ))
            };
            if !host.is_absolute() || !dest.is_absolute() {
                return refuse("both paths must be absolute");
            }
            if !spellable(&host, false) || !spellable(&dest, false) {
                return refuse("a path holds ':' or is not UTF-8");
            }
            let owned = [Path::new("/"), Path::new("/home"), Path::new(SANDBOX_HOME)];
            if owned.contains(&dest.as_path())
                || dest.starts_with(&cache)
                || dest.starts_with(SHARE_TARGET)
            {
                // The HOME's .cache/podstage holds files that must survive a
                // reboot (the compat baseline); bound over, they go silently.
                return refuse("it would cover a folder the session owns");
            }
            if let Some(folder) = self.own.hit(&host) {
                return refuse(&Cause::OwnFolder(folder).detail());
            }
            if other_home(&dest, self.link) {
                return refuse(&Cause::OtherHome.detail());
            }
            if out.iter().any(|o| o.dest == dest) {
                return refuse("a second bind of one destination");
            }
            match fs::metadata(&host) {
                Ok(_) => {}
                Err(e) if absent(&e) => return Err(not_found("bind source", &host)),
                Err(e) => return Err(Error::io("look at", &host, &e)),
            }
            out.push(Bind {
                host,
                dest,
                read_only: b.read_only,
            });
        }
        Ok(out)
    }
}

/// The host libraries of the scan `libs` holds ([`places::KeptLibraries`]);
/// each one that cannot be read is left out with [`Cause::Unreadable`].
pub(super) fn library_paths(
    ctx: &Ctx,
    libs: &places::KeptLibraries,
    left_out: &mut Vec<LeftOut>,
) -> Result<Arc<HostFolders>> {
    let found = libs.get(ctx)?;
    left_out.extend(found.unreadable.iter().map(|u| LeftOut {
        path: u.path.clone(),
        cause: Cause::Unreadable(u.why.clone()),
    }));
    Ok(found)
}

/// The sandbox's `extra_mounts`, `~` expanded. A path with `:` is left
/// out, whatever it starts with (podman's `-v` splits there); a `,` counts
/// only where it reaches an overlay option ([`Judge::folder`]). An entry
/// of another form the config refuses (neither absolute nor a `~` form, a
/// control character, `..` after `~/`) refuses the start.
pub(super) fn extra_mounts(
    ctx: &Ctx,
    sandbox: &SandboxConfig,
    left_out: &mut Vec<LeftOut>,
) -> Result<Vec<MountRow>> {
    let mut out = Vec::new();
    for entry in &sandbox.extra_mounts {
        let Some((path, writable)) = extra_entry(&ctx.paths, entry)? else {
            return Err(Error::new(
                Code::Invalid,
                format!(
                    "extra mount {entry:?} of sandbox {} is neither /path nor /path:rw",
                    sandbox.name
                ),
            ));
        };
        if !spellable(&path, false) {
            left_out.push(LeftOut {
                path,
                cause: Cause::Unspellable,
            });
            continue;
        }
        out.push(row(path, writable));
    }
    Ok(out)
}

pub(super) fn row(path: PathBuf, writable: bool) -> MountRow {
    MountRow {
        path,
        writable,
        origin: Origin::Added,
    }
}
