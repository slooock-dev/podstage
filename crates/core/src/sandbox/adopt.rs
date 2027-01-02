//! Adoption: a sandbox created on an existing folder takes it over as it
//! is. Nothing here writes; the check reads what the folder holds and
//! refuses folders no sandbox may own.
//!
//! A folder offered for adoption is a former HOME, a session place: what
//! it holds is listed below it with [`fsx::beneath`], no link followed. A
//! listing through a planted link would tell a device what lies outside.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use podstage_proto::api::{AdoptCandidate, Adoptable, AdoptableList};
use podstage_proto::{Code, Sid};

use crate::config::{self, Config, field, folders};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind};
use crate::paths::{Paths, steam_home};
use crate::run::Ctx;
use crate::steam::{libraries, shared};

use super::{MOUNT_POINT, login_state};

/// What the folder `dir` holds, for the dialog that adopts it: Steam
/// login, a library folder, the number of prefixes, and the sandbox
/// names with leftover vaults or own copies (so the sandbox can take its
/// former name). Reads only: no byte in `dir` or elsewhere changes.
///
/// `Code::Invalid` with `fields.path` for a relative path, a missing
/// folder, a file, a system folder, the user's home or a folder above
/// it, podstage's config or data folder (the sandbox root aside), the
/// sandbox root or a folder above it, a folder that is, lies in or holds
/// a configured sandbox's HOME, the desktop Steam's folder, one of its
/// library folders or the host's own ([`steam_problem`]), and a mount point
/// ([`fsx::mount_point`]); a link counts as what it points to. A desktop
/// Steam whose library list cannot be read refuses with the read's code,
/// a device or mount table that cannot be read is `Code::Internal`.
pub fn check(ctx: &Ctx, dir: &Path) -> Result<Adoptable> {
    let cfg = config::load(ctx)?;
    if let Some(problem) = refusal(&ctx.paths, &cfg, dir)? {
        return Err(field("path", problem));
    }
    if let Some(problem) = steam_problem(&steam_folders(ctx, &cfg)?, dir) {
        return Err(field("path", problem));
    }
    let steam = dir.join(steam_home::ROOT);
    let prefixes = match fsx::beneath::find_dir(dir, Path::new(steam_home::COMPATDATA)) {
        Ok(Some(folder)) => folder.entries().map_or(0, |entries| {
            entries
                .filter_map(std::result::Result::ok)
                .filter(|(name, kind)| {
                    let name = name.to_string_lossy();
                    *kind == Kind::Dir
                        && !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_digit())
                })
                .count()
        }),
        Ok(None) | Err(_) => 0,
    };
    Ok(Adoptable {
        path: dir.to_string_lossy().into_owned(),
        login: login_state(dir),
        library: steam.join("steamapps").is_dir(),
        prefixes: u32::try_from(prefixes).unwrap_or(u32::MAX),
        leftover_names: leftover_names(&ctx.paths, &cfg),
    })
}

/// The folders directly below the sandbox root that a device may adopt:
/// real folders (no links) with a UTF-8 name that [`check`] does not
/// refuse, by name; a mount table that cannot be read fails the list.
/// Nothing is created: a missing root lists none. A
/// desktop library list that cannot be read is logged and leaves its rule
/// to [`check`] and the add, which refuse.
pub fn candidates(ctx: &Ctx) -> Result<AdoptableList> {
    let cfg = config::load(ctx)?;
    let root = cfg.sandbox_root(&ctx.paths)?;
    let steam = steam_folders(ctx, &cfg).unwrap_or_else(|e| {
        log::warn!("adoptable folders listed without the desktop Steam rule: {e}");
        SteamFolders::default()
    });
    let mut folders = Vec::new();
    match Folder::open_beneath(&root, &[], false).and_then(|f| {
        f.entries()
            .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
    }) {
        Ok(entries) => {
            for (name, kind) in entries {
                let real_dir = kind == Kind::Dir;
                let Ok(name) = name.into_string() else {
                    continue;
                };
                let path = root.join(&name);
                if real_dir
                    && refusal(&ctx.paths, &cfg, &path)?.is_none()
                    && steam_problem(&steam, &path).is_none()
                {
                    folders.push(AdoptCandidate {
                        path: path.to_string_lossy().into_owned(),
                        name,
                    });
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("read", &root, &e)),
    }
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(AdoptableList {
        root: root.to_string_lossy().into_owned(),
        folders,
    })
}

/// Why `dir` cannot be a new sandbox's HOME; None when it can. See
/// [`check`]. Never names `dir` itself: the message reaches devices. A
/// device or mount table that cannot be read is `Code::Internal`: whether
/// the folder is a mount point cannot be told.
pub(super) fn refusal(paths: &Paths, cfg: &Config, dir: &Path) -> Result<Option<String>> {
    if !dir.is_absolute() {
        return Ok(Some("must be an absolute path".to_owned()));
    }
    let forms = folders::spellings(dir);
    let is = |p: &Path| {
        let other = folders::spellings(p);
        forms.iter().any(|f| other.contains(f))
    };
    let holds = |p: &Path| folders::holds(&forms, p);
    let within = |p: &Path| folders::within(&forms, p);
    if folders::is_system(dir) {
        return Ok(Some("is or lies in a system folder".to_owned()));
    }
    // The host home, the config folder, the data folder and its stores.
    if let Some(problem) = folders::home_problem(paths, dir) {
        return Ok(Some(problem.to_owned()));
    }
    let Ok(root) = cfg.sandbox_root(paths) else {
        return Ok(Some("the sandbox root cannot be resolved".to_owned()));
    };
    if holds(&root) {
        return Ok(Some("is the sandbox root or a folder above it".to_owned()));
    }
    if within(&paths.data_dir) && !within(&root) {
        return Ok(Some("is or lies in podstage's data folder".to_owned()));
    }
    for s in &cfg.sandboxes {
        let Ok(home) = cfg.home_dir(paths, s) else {
            continue;
        };
        if is(&home) {
            return Ok(Some(format!("is the HOME of sandbox {}", s.name)));
        }
        if within(&home) || holds(&home) {
            return Ok(Some(format!(
                "lies in or holds the HOME of sandbox {}",
                s.name
            )));
        }
    }
    match fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(Some("is no folder".to_owned())),
        Err(_) => return Ok(Some("names no folder that can be read".to_owned())),
    }
    match fsx::mount_point(dir) {
        Ok(false) => Ok(None),
        Ok(true) => Ok(Some(MOUNT_POINT.to_owned())),
        Err(e) => Err(Error::new(
            Code::Internal,
            format!("whether the folder is a mount point cannot be told: {e}"),
        )),
    }
}

/// The names under `saves/` and `own/` that are sandbox names but no
/// configured sandbox's, sorted. `_shared` and other entries that are no
/// sandbox name are left out; a folder that cannot be read lists none.
pub(super) fn leftover_names(paths: &Paths, cfg: &Config) -> Vec<Sid> {
    let mut names = BTreeSet::new();
    for dir in [paths.saves_dir(), paths.own_dir()] {
        let Ok(entries) = Folder::open_beneath(&dir, &[], false).and_then(|f| {
            f.entries()
                .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
        }) else {
            continue;
        };
        for (entry, kind) in entries {
            if kind != Kind::Dir {
                continue;
            }
            let Some(name) = entry.to_str().and_then(|n| Sid::parse(n).ok()) else {
                continue;
            };
            if !cfg.sandboxes.iter().any(|s| s.name == name) {
                names.insert(name);
            }
        }
    }
    names.into_iter().collect()
}

/// The folders games are installed in outside the sandboxes.
#[derive(Debug, Default)]
pub(crate) struct SteamFolders {
    /// The desktop Steam's root and library folders
    /// ([`libraries::library_paths`]); empty without a known home or a
    /// desktop Steam.
    desktop: Vec<PathBuf>,
    /// This host's own Steam library.
    shared: Option<PathBuf>,
}

/// The [`SteamFolders`] of this host as `cfg` has it. A list that cannot
/// be read is an error with its code.
pub(crate) fn steam_folders(ctx: &Ctx, cfg: &Config) -> Result<SteamFolders> {
    Ok(SteamFolders {
        desktop: match ctx.paths.home.as_deref() {
            Some(home) => libraries::library_paths(home)?,
            None => Vec::new(),
        },
        shared: shared::folder(ctx, cfg),
    })
}

/// Why `home` cannot be a sandbox HOME beside `steam`: it is, lies in or
/// holds one of the folders, and the sandbox's Steam, a delete or a root
/// move would act on the games there.
pub(crate) fn steam_problem(steam: &SteamFolders, home: &Path) -> Option<&'static str> {
    let h = folders::spellings(home);
    let meets = |f: &PathBuf| folders::holds(&h, f) || folders::within(&h, f);
    if steam.desktop.iter().any(meets) {
        return Some(
            "must not be, lie in or hold the desktop Steam's folder or one of its library folders",
        );
    }
    let shared = steam.shared.as_ref().is_some_and(meets);
    shared.then_some("must not be, lie in or hold the host's own Steam library")
}
