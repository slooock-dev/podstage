//! The folder scan: game folders walked for a start file, one row per
//! folder with its best start file.
//!
//! Every folder directly below a scanned folder is one suggestion (a
//! scanned folder with startable files of its own is one itself). The scan
//! keeps no records: a row's reference is the folder and the start file
//! (home-relative paths). A folder a desktop Steam shortcut starts from
//! lists that shortcut's row instead (`desktop-steam`), unless it cannot be
//! taken over; [`one`] reads only the scan's own row.
//!
//! The walk lists folders only (it opens no file but the first four bytes
//! of an executable candidate and a `.desktop` file of at most 64 KiB,
//! both under a byte budget of [`MAX_SCAN_READ_BYTES`] for the call). It
//! follows no link: a symbolic link is neither entered nor read as
//! a file, so no link leads out of the folders named. It does not stop at a
//! file system boundary: a mount inside a game folder is walked, as a
//! folder is. Nothing inside a sandbox HOME or the sandbox root is listed
//! or walked: a HOME holds Steam's credentials and its own executables.
//! Depth is [`SCAN_DEPTH`]. The entries listed and the bytes read are
//! bounded per call, the game folders per named folder; a scan past a
//! bound is `SourceUnreadable`. A folder inside a game folder that cannot
//! be listed, and a file that cannot be read or probed, leave their part
//! out and say so in the row's note; a game folder that cannot be listed is
//! left out and logged (a `lost+found` at the root of a games drive must
//! not end the scan); a scanned folder that cannot be listed makes the
//! source unreadable. A name that is not UTF-8 (file, folder, game folder)
//! is left out and logged: no row carries a replacement character.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::desktop_steam::{self, Listed};
use super::probe::{Budget, Patterns, Start, start_of};
use super::{
    Cand, LINUX, MAX_SCAN_FOLDERS, SCAN_DEPTH, home_relative, note, plain, unreadable, within,
};
use podstage_proto::api::{GameSource, SourceRef};

use crate::config::{self, GameKind};
use crate::error::{Error, Result};
use crate::fsx;
use crate::games::art::ART_EXTS;
use crate::games::model::Roots;
use crate::run::Ctx;
use podstage_proto::Code;

const NAME: &str = GameSource::Scan.as_str();
/// Art is taken from this depth and above.
const ART_DEPTH: usize = 2;
const SKIP_DIRS: [&str; 12] = [
    "drive_c",
    "dosdevices",
    "pfx",
    "compatdata",
    "shadercache",
    "_commonredist",
    "redist",
    "directx",
    "vcredist",
    ".git",
    "__pycache__",
    "node_modules",
];
const ART_WORDS: [(&str, &[&str]); 5] = [
    ("logo", &["logo"]),
    ("hero", &["hero", "background"]),
    ("icon", &["icon"]),
    ("wide", &["banner", "header", "wide", "capsule"]),
    ("grid", &["cover", "poster", "grid", "box", "folder"]),
];
const HINT_INSTALLER: &str = crate::tr_key!("looks like an installer");
const HINT_LINUX: &str = crate::tr_key!("also a Linux build here");
const MORE_EXE: &str = crate::tr_key!("{n} more exe");
const HINT_PARTIAL: &str = crate::tr_key!("a folder inside could not be read");
const DESKTOP_UNUSED: &str = crate::tr_key!("desktop shortcut not used: {reason}");

struct Suggestion {
    folder: PathBuf,
    name: String,
    starts: Vec<Start>,
    art: BTreeMap<String, PathBuf>,
    /// A folder below this one could not be listed.
    partial: bool,
    /// The folder itself could not be listed.
    unlisted: bool,
}

/// The folders no scan lists or walks, resolved: the sandbox root and
/// every sandbox HOME.
fn fence_of(ctx: &Ctx, cfg: &config::Config) -> Result<Vec<PathBuf>> {
    let mut fence = Vec::new();
    let mut homes = vec![cfg.sandbox_root(&ctx.paths)?];
    for s in &cfg.sandboxes {
        homes.push(cfg.home_dir(&ctx.paths, s)?);
    }
    for path in homes {
        let real = fs::canonicalize(&path).unwrap_or(path);
        if !fence.contains(&real) {
            fence.push(real);
        }
    }
    Ok(fence)
}

/// The pin for the rows' `runs_with`. An unreadable or oversized Steam
/// config of the desktop gives the default pin (the row text only), and is
/// logged: it never fails the scan.
fn pin_of(ctx: &Ctx) -> String {
    super::default_pin(ctx).unwrap_or_else(|e| {
        log::warn!("scan: the default Proton pin is unknown, using the default: {e}");
        crate::sandbox::compat::DEFAULT_TOOL.to_owned()
    })
}

/// The rows of every game folder below `dirs` (None: `app.game_dirs`),
/// by folder name.
pub(super) fn candidates(ctx: &Ctx, dirs: Option<&[PathBuf]>) -> Result<Vec<Cand>> {
    let cfg = config::load(ctx)?;
    let dirs = match dirs {
        Some(dirs) => dirs.to_vec(),
        None => cfg.game_dirs(&ctx.paths)?,
    };
    let fence = fence_of(ctx, &cfg)?;
    let pats = Patterns::new()?;
    let roots = Roots::resolve(&ctx.paths);
    let pin = pin_of(ctx);
    let mut budget = Budget::new();
    let mut found = scan(&pats, &dirs, &fence, &mut budget)?;
    found.retain(|s| !s.starts.is_empty());
    let mut out: Vec<Cand> = found.iter().map(|s| cand(s, &pin, &roots)).collect();
    if !out.is_empty() {
        swap_desktop(ctx, &found, &mut out);
    }
    Ok(out)
}

/// A folder a desktop shortcut starts from lists that shortcut's row
/// (source `desktop-steam`): added from the scan, the game would start on
/// an empty prefix, the desktop's prefix and its saves left behind, and a
/// later take-over of the shortcut would not read as a duplicate, all
/// silently. A shortcut that cannot be taken over leaves the scan row with
/// why in its note. A desktop source that cannot be read leaves every
/// scan row (the desktop source names why).
fn swap_desktop(ctx: &Ctx, found: &[Suggestion], out: &mut [Cand]) {
    let desk = match desktop_steam::listed(ctx) {
        Ok(desk) => desk,
        Err(e) => {
            log::info!("scan: the desktop shortcuts are not read: {}", e.detail);
            return;
        }
    };
    let pairs = matched(found, &desk);
    let mut desk: Vec<Option<Listed>> = desk.into_iter().map(Some).collect();
    for (i, j) in pairs {
        let (Some(row), Some(l)) = (out.get_mut(i), desk.get_mut(j).and_then(Option::take)) else {
            continue;
        };
        match &l.cand.blocked {
            None => {
                *row = Cand {
                    source: Some(GameSource::DesktopSteam),
                    ..l.cand
                };
            }
            Some(why) => row
                .notes
                .push(within(plain(DESKTOP_UNUSED), "reason", why.clone())),
        }
    }
}

/// `(folder, shortcut)` index pairs, each side at most once (two rows
/// taking over one shortcut would both be added): a start file inside the
/// folder beats a start folder inside it, then the deeper folder wins.
/// Both sides are compared resolved: the scan may name the `/home`
/// spelling of a folder the shortcut names resolved.
fn matched(found: &[Suggestion], desk: &[Listed]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for (i, s) in found.iter().enumerate() {
        let real = fsx::canonicalize_lax(&s.folder);
        let depth = real.components().count();
        for (j, l) in desk.iter().enumerate() {
            let rank = if fsx::canonicalize_lax(&l.exe).starts_with(&real) {
                2
            } else if l
                .start
                .as_deref()
                .is_some_and(|d| fsx::canonicalize_lax(d).starts_with(&real))
            {
                1
            } else {
                continue;
            };
            pairs.push((Reverse(rank), Reverse(depth), i, j));
        }
    }
    pairs.sort();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (_, _, i, j) in pairs {
        if out.iter().all(|(a, b)| *a != i && *b != j) {
            out.push((i, j));
        }
    }
    out
}

/// The row `r#ref` (folder and start file) names, read again from its own
/// folder as `candidates` reads it. `None` when the folder is gone or
/// fenced, or a complete walk finds no such start file. `SourceUnreadable`
/// when the start file is not found and something was left out (a folder
/// that cannot be listed, a file that cannot be read): it may be there.
/// `Invalid` for a folder or target that is not absolute after expansion.
/// The reference is not checked against the configured folders: a caller
/// that passes a client's reference checks it as it checks the folders of
/// `rows_in`.
pub(super) fn one(ctx: &Ctx, r: &SourceRef) -> Result<Option<Cand>> {
    let (Some(folder), Some(target)) = (r.folder.as_deref(), r.target.as_deref()) else {
        return Err(Error::new(
            Code::Invalid,
            "a scan row is named by folder and target",
        ));
    };
    let roots = Roots::resolve(&ctx.paths);
    let folder_path = PathBuf::from(super::expand(&roots, folder));
    let wanted = PathBuf::from(super::expand(&roots, target));
    if !folder_path.is_absolute() || !wanted.is_absolute() {
        return Err(Error::new(
            Code::Invalid,
            "a scan row names an absolute folder and target",
        ));
    }
    // The fence before any look: inside a sandbox HOME no answer tells
    // missing from unreadable.
    let cfg = config::load(ctx)?;
    let fence = fence_of(ctx, &cfg)?;
    if fenced(&folder_path, &fence) {
        return Ok(None);
    }
    match fs::metadata(&folder_path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(NAME, "folders", e)),
    }
    let wanted = fs::canonicalize(&wanted).unwrap_or(wanted);
    let pats = Patterns::new()?;
    let mut budget = Budget::new();
    let mut sug = walk_folder(&pats, &folder_path, SCAN_DEPTH, &fence, &mut budget, true)?;
    let at = sug
        .starts
        .iter()
        .position(|s| fs::canonicalize(&s.path).is_ok_and(|p| p == wanted));
    let Some(at) = at else {
        if sug.partial || sug.unlisted || budget.left_out > 0 {
            return Err(unreadable(
                NAME,
                "folders",
                "the start file was not found and a part of its folder could not be read",
            ));
        }
        return Ok(None);
    };
    // The reference's start file leads, as it did when the row was listed.
    sug.starts.swap(0, at);
    let mut c = cand(&sug, &pin_of(ctx), &roots);
    c.place = Some((folder.to_owned(), target.to_owned()));
    Ok(Some(c))
}

fn cand(s: &Suggestion, pin: &str, roots: &Roots) -> Cand {
    let best = &s.starts[0];
    let mut c = Cand::new("", &s.name, best.kind);
    c.target = home_relative(roots, &best.path);
    if best.path.parent() != Some(s.folder.as_path()) {
        // The exe sits in a subfolder; the game needs all of its folder.
        c.mounts = vec![home_relative(roots, &s.folder)];
    }
    c.art = s
        .art
        .iter()
        .map(|(slot, p)| (slot.clone(), home_relative(roots, p)))
        .collect();
    c.place = Some((
        home_relative(roots, &s.folder),
        home_relative(roots, &best.path),
    ));
    c.runs_with = if best.kind == GameKind::Proton {
        pin.to_owned()
    } else {
        LINUX.to_owned()
    };
    let more_exe = s.starts[1..]
        .iter()
        .filter(|x| x.kind == GameKind::Proton)
        .count();
    let linux_build =
        best.kind == GameKind::Proton && s.starts.iter().any(|x| x.kind == GameKind::Native);
    let mut hints = Vec::new();
    if more_exe > 0 {
        hints.push(note(MORE_EXE, &[("n", &more_exe.to_string())]));
    }
    if linux_build {
        hints.push(plain(HINT_LINUX));
    }
    if best.installer {
        hints.push(plain(HINT_INSTALLER));
    }
    if s.partial {
        hints.push(plain(HINT_PARTIAL));
    }
    c.notes = hints;
    c.pick = !best.installer;
    c
}

/// Whether resolved `path` is or lies in one of the resolved `fence`
/// folders.
fn fenced(path: &Path, fence: &[PathBuf]) -> bool {
    if fence.is_empty() {
        return false;
    }
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    fence.iter().any(|f| real.starts_with(f))
}

/// Suggestions for every game folder in `dirs`, by name.
fn scan(
    pats: &Patterns,
    dirs: &[PathBuf],
    fence: &[PathBuf],
    budget: &mut Budget,
) -> Result<Vec<Suggestion>> {
    let mut out = Vec::new();
    for dir in dirs {
        match fs::metadata(dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(NAME, "folders", e)),
        }
        if fenced(dir, fence) {
            continue;
        }
        let own = walk_folder(pats, dir, 0, fence, budget, false)?;
        let folders = if own.starts.is_empty() {
            let mut subs = Vec::new();
            let entries = fs::read_dir(dir).map_err(|e| unreadable(NAME, "folders", e))?;
            for entry in entries {
                budget.entry()?;
                let entry = entry.map_err(|e| unreadable(NAME, "folders", e))?;
                if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Ok(name) = entry.file_name().into_string() else {
                    log::warn!("scan: a game folder with a name that is not UTF-8 is left out");
                    continue;
                };
                if !name.starts_with('.') && !fenced(&entry.path(), fence) {
                    subs.push(entry.path());
                }
            }
            subs.sort();
            if subs.len() > MAX_SCAN_FOLDERS {
                return Err(unreadable(
                    NAME,
                    "folders",
                    format!("more than {MAX_SCAN_FOLDERS} game folders"),
                ));
            }
            subs
        } else {
            vec![dir.clone()]
        };
        for folder in folders {
            let sug = walk_folder(pats, &folder, SCAN_DEPTH, fence, budget, true)?;
            if sug.unlisted {
                log::warn!("scan: a game folder cannot be listed and is left out");
                continue;
            }
            out.push(sug);
        }
    }
    out.sort_by_cached_key(|s| s.name.to_lowercase());
    Ok(out)
}

/// The suggestion for one game folder. A folder inside it that is a link,
/// is in `SKIP_DIRS`, lies in the fence, or is deeper than `max_depth` is
/// not entered. `lenient`: a folder that cannot be listed marks the
/// suggestion (`partial` below the game folder, `unlisted` the game folder
/// itself) instead of failing.
fn walk_folder(
    pats: &Patterns,
    folder: &Path,
    max_depth: usize,
    fence: &[PathBuf],
    budget: &mut Budget,
    lenient: bool,
) -> Result<Suggestion> {
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().replace('_', " ").trim().to_owned())
        .unwrap_or_default();
    let mut sug = Suggestion {
        folder: folder.to_path_buf(),
        name,
        starts: Vec::new(),
        art: BTreeMap::new(),
        partial: false,
        unlisted: false,
    };
    let mut art_depth: BTreeMap<String, usize> = BTreeMap::new();
    let mut walk = Walk {
        pats,
        top: folder,
        max_depth,
        fence,
        lenient,
    };
    walk.descend(folder, 0, budget, &mut sug, &mut art_depth)?;
    sug.starts.sort_by_key(|s| rank(pats, s));
    Ok(sug)
}

struct Walk<'a> {
    pats: &'a Patterns,
    top: &'a Path,
    max_depth: usize,
    fence: &'a [PathBuf],
    lenient: bool,
}

impl Walk<'_> {
    fn descend(
        &mut self,
        dir: &Path,
        depth: usize,
        budget: &mut Budget,
        sug: &mut Suggestion,
        art_depth: &mut BTreeMap<String, usize>,
    ) -> Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) if self.lenient => {
                if dir == self.top {
                    sug.unlisted = true;
                } else {
                    sug.partial = true;
                }
                return Ok(());
            }
            Err(e) => return Err(unreadable(NAME, "folders", e)),
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries {
            budget.entry()?;
            let entry = entry.map_err(|e| unreadable(NAME, "folders", e))?;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            // Links, fifos, sockets and devices are neither entered nor read.
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            let Ok(name) = entry.file_name().into_string() else {
                log::warn!("scan: an entry with a name that is not UTF-8 is left out");
                continue;
            };
            if kind.is_dir() {
                dirs.push(name);
            } else {
                files.push(name);
            }
        }
        files.sort();
        for f in &files {
            let path = dir.join(f);
            let low = f.to_lowercase();
            if ART_EXTS.iter().any(|e| low.ends_with(e)) && depth <= ART_DEPTH {
                let stem = low.rsplit_once('.').map_or(low.as_str(), |(s, _)| s);
                for (slot, words) in ART_WORDS {
                    if words.iter().any(|w| stem.contains(w))
                        && art_depth.get(slot).is_none_or(|d| depth < *d)
                    {
                        sug.art.insert(slot.to_owned(), path.clone());
                        art_depth.insert(slot.to_owned(), depth);
                        break;
                    }
                }
                continue;
            }
            let before = budget.left_out;
            let start = start_of(self.pats, &path, f, self.top, depth, budget)?;
            if budget.left_out > before {
                sug.partial = true;
            }
            if let Some(start) = start
                && !sug.starts.iter().any(|s| s.path == start.path)
            {
                sug.starts.push(start);
            }
        }
        if depth >= self.max_depth {
            return Ok(());
        }
        dirs.sort();
        for d in dirs {
            if SKIP_DIRS.contains(&d.to_lowercase().as_str()) || fenced(&dir.join(&d), self.fence) {
                continue;
            }
            self.descend(&dir.join(&d), depth + 1, budget, sug, art_depth)?;
        }
        Ok(())
    }
}

/// Installers last; Mod Organizer 2 first (a modlist starts through it, its
/// folder also holds the game and the modding tools); then nearest the root
/// (a start script beside the game folder is the intended entry); a Windows
/// exe before a Linux file at the same depth; start scripts before other
/// Linux files; big first.
fn rank(pats: &Patterns, s: &Start) -> (bool, bool, usize, bool, bool, Reverse<u64>) {
    let file = s.path.file_name().map(|n| n.to_string_lossy().into_owned());
    let file = file.unwrap_or_default();
    let script = s.path.extension().is_some_and(|e| e == "sh") && pats.start.is_match(&file);
    let mo2 = file.to_lowercase() == "modorganizer.exe";
    (
        s.installer,
        !mo2,
        s.depth,
        s.kind != GameKind::Proton,
        !script,
        Reverse(s.size),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::{Listed, Suggestion, matched};
    use crate::config::GameKind;
    use crate::sources::Cand;

    fn folder(path: &str) -> Suggestion {
        Suggestion {
            folder: PathBuf::from(path),
            name: path.to_owned(),
            starts: Vec::new(),
            art: BTreeMap::new(),
            partial: false,
            unlisted: false,
        }
    }

    fn shortcut(exe: &str, start: Option<&str>) -> Listed {
        Listed {
            exe: PathBuf::from(exe),
            start: start.map(PathBuf::from),
            cand: Cand::new("1", "Example Game", GameKind::Proton),
        }
    }

    /// The folder holding the start file wins over one holding only the
    /// start folder, of two nested folders the deeper one, and two
    /// shortcuts of one folder swap one row.
    #[test]
    fn test_a_shortcut_goes_to_one_folder_exe_before_start_dir_then_the_deeper() {
        podstage_testkit::covers!("F-SRC-05", "F-GAC-15");
        // The pairs name the folder by its place in the slice.
        let by_exe = matched(
            &[folder("/g/start"), folder("/g/exe")],
            &[shortcut("/g/exe/a.exe", Some("/g/start"))],
        );
        assert_eq!(by_exe, [(1, 0)]);
        let deeper = matched(
            &[folder("/g/outer"), folder("/g/outer/inner")],
            &[shortcut("/g/outer/inner/a.exe", None)],
        );
        assert_eq!(deeper, [(1, 0)]);
        let one_row = matched(
            &[folder("/g/one")],
            &[
                shortcut("/g/one/a.exe", None),
                shortcut("/g/one/b.exe", None),
            ],
        );
        assert_eq!(one_row, [(0, 0)]);
    }
}
