//! Mod Organizer 2 instances, read only.
//!
//! `ModOrganizer.ini` beside `ModOrganizer.exe` lists the executables MO2
//! starts (`[customExecutables]`) and the selected profile. A game's direct
//! start is `moshortcut://<instance>:<title>` in its arguments (`launch`:
//! [`start_of`], [`with_start`]); the active profile's `*prefs.ini` are
//! its own files when the profile keeps local INIs ([`own_suggestions`]).
//! A file that cannot be read or does not parse, and one past the bounds
//! of a parse (4096 sections, 16384 keys), reads as no MO2 (the start
//! file's ini) or as no local settings (a profile's), never as an error and
//! never as a part of the file.
//!
//! Every path here is a claim of a file a game can write: the start file
//! and the base and profile folders the ini names. Each is walked
//! ([`fsx::walk`]) with the caller's judge, so nothing the judge refuses is
//! opened, listed or read through for it. The ini and a profile's
//! `settings.ini` are opened from the walked folder's descriptor with
//! `O_NOFOLLOW` and read up to [`INI_BYTES_MAX`].

mod ini;
mod launch;
pub(crate) mod shlex;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use crate::config::has_category_c;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened, Place, Stop, Walked};

use ini::Ini;

pub use launch::{
    DesktopStart, Mo2Note, default_start, desktop_start, start_args, start_of, with_start,
};

/// The file beside `ModOrganizer.exe` this reads.
pub const INI: &str = "ModOrganizer.ini";

/// The most of an ini file read; a larger one reads as missing. MO2 writes
/// some kilobytes; a game can write a file of any size there.
pub const INI_BYTES_MAX: u64 = 1 << 20;

/// The entries of a profile folder looked at for [`own_suggestions`]; a
/// profile holds a dozen files, a game can fill the folder.
const PROFILE_ENTRIES_MAX: usize = 4096;

/// The judge of every walk here: true lets a path through
/// ([`crate::ops::fs::Reach::allows_at`] and the own-file fence).
pub type Allows<'a> = &'a dyn Fn(&Path, Place) -> bool;

/// What an instance's ini says, read through the judge it was read with.
#[derive(Debug)]
pub struct Mo2Info {
    /// The real path of the folder holding the start file.
    pub folder: PathBuf,
    /// `[customExecutables]` titles in their row order, each once, none
    /// blank.
    pub titles: Vec<String>,
    /// The `binary` of each title, as the ini writes it.
    pub binaries: BTreeMap<String, String>,
    pub profile: String,
    /// The real path of the profile's folder; None without a profile or
    /// when its folder cannot be reached.
    pub profile_dir: Option<PathBuf>,
    /// The profile's `settings.ini` says `LocalSettings=true`.
    pub local_settings: bool,
    /// The folder of the profiles as the ini names it, mapped to the host
    /// and not resolved: a claim, walked for each profile.
    pub profiles_root: PathBuf,
    profile_folder: Option<Folder>,
}

/// The instance whose start file is `target`: Some for a file named
/// `ModOrganizer.exe` (any case, as named and as reached) with a readable
/// ini beside it, None otherwise. `Forbidden` when `allows` refuses
/// `target` itself, on the way or at its end.
pub fn read(target: &Path, allows: Allows) -> Result<Option<Mo2Info>> {
    if !is_exe(target.file_name()) {
        return Ok(None);
    }
    let judge = |p: &Path, place: Place| (!allows(p, place)).then_some(());
    let found = match fsx::walk(target, &judge, &[]) {
        Ok(Walked::Found(found)) => found,
        Ok(Walked::Refused(Stop::Judged(()))) => {
            return Err(Error::new(
                Code::Forbidden,
                "the start file may not be read",
            ));
        }
        _ => return Ok(None),
    };
    if found.kind != Kind::Regular || !is_exe(found.name.as_deref()) {
        return Ok(None);
    }
    let (Some(folder), Ok(dir)) = (found.real.parent(), found.folder()) else {
        return Ok(None);
    };
    let Some(ini) = read_ini(&dir, INI) else {
        return Ok(None);
    };
    let (titles, binaries) = executables(&ini);
    let info = Mo2Info {
        folder: folder.to_owned(),
        titles,
        binaries,
        profile: String::new(),
        profile_dir: None,
        local_settings: false,
        profiles_root: profiles_root(&ini, folder),
        profile_folder: None,
    };
    let profile = value(&ini, "General", "selected_profile");
    Ok(Some(with_profile(info, &profile, allows)))
}

/// `info` for `profile` instead of the ini's selected one: MO2's `-p
/// <profile>` argument overrides `selected_profile`. A profile without a
/// folder the judge lets through has no profile dir (no suggestions).
pub fn for_profile(info: Mo2Info, profile: &str, allows: Allows) -> Mo2Info {
    if profile.is_empty() || profile == info.profile {
        return info;
    }
    with_profile(info, profile, allows)
}

fn with_profile(mut info: Mo2Info, profile: &str, allows: Allows) -> Mo2Info {
    info.profile = profile.to_owned();
    info.profile_dir = None;
    info.profile_folder = None;
    info.local_settings = false;
    if profile.is_empty() || profile.contains('/') || profile == "." || profile == ".." {
        return info;
    }
    let judge = |p: &Path, place: Place| (!allows(p, place)).then_some(());
    let Ok(Walked::Found(found)) = fsx::walk(&info.profiles_root.join(profile), &judge, &[]) else {
        return info;
    };
    if found.kind != Kind::Dir {
        return info;
    }
    let Ok(folder) = found.folder() else {
        return info;
    };
    info.local_settings = read_ini(&folder, "settings.ini")
        .is_some_and(|ini| value(&ini, "General", "LocalSettings").to_lowercase() == "true");
    info.profile_dir = Some(found.real);
    info.profile_folder = Some(folder);
    info
}

/// The profile INIs worth an own copy: the regular files of a profile
/// with local settings whose name ends in `prefs.ini` (any case), sorted.
/// Without local settings MO2 writes the game's global INIs. A name that is
/// no UTF-8 or holds a character the own-file rules refuse (`:`, Unicode
/// category C), a link and a folder are left out.
pub fn own_suggestions(info: &Mo2Info) -> Vec<PathBuf> {
    let (true, Some(dir), Some(folder)) =
        (info.local_settings, &info.profile_dir, &info.profile_folder)
    else {
        return Vec::new();
    };
    let Ok(entries) = folder.entries() else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .take(PROFILE_ENTRIES_MAX)
        .filter_map(|entry| {
            let (name, kind) = entry.ok()?;
            let name = name.to_str()?;
            let wanted = kind == Kind::Regular && name.to_lowercase().ends_with("prefs.ini");
            let path = dir.join(name);
            let usable = path
                .to_str()
                .is_some_and(|p| !p.contains(':') && !has_category_c(p));
            (wanted && usable).then_some(path)
        })
        .collect();
    out.sort();
    out
}

fn is_exe(name: Option<&OsStr>) -> bool {
    name.is_some_and(|n| n.to_string_lossy().to_lowercase() == "modorganizer.exe")
}

/// `name` in `dir`, a regular file of at most [`INI_BYTES_MAX`] bytes,
/// parsed ([`Ini::parse`], its bounds included); None for anything else.
fn read_ini(dir: &Folder, name: &str) -> Option<Ini> {
    let Ok(Opened::Regular(file, meta)) = dir.open_regular(OsStr::new(name)) else {
        return None;
    };
    if meta.len() > INI_BYTES_MAX {
        return None;
    }
    let mut data = Vec::new();
    file.take(INI_BYTES_MAX + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > INI_BYTES_MAX {
        return None;
    }
    Ini::parse(&String::from_utf8_lossy(&data))
}

/// The value of `key` in `section` as MO2 writes it ([`clean`]), "" for
/// none.
fn value(ini: &Ini, section: &str, key: &str) -> String {
    clean(&ini.get(section, key).unwrap_or_default())
}

/// `raw` stripped, surrounding quotes and Qt's `@ByteArray(...)` dropped,
/// doubled backslashes made single.
fn clean(raw: &str) -> String {
    let mut v = ini::py_strip(raw);
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        v = &v[1..v.len() - 1];
    }
    if let Some(inner) = v
        .strip_prefix("@ByteArray(")
        .and_then(|r| r.strip_suffix(')'))
    {
        v = inner;
    }
    v.replace("\\\\", "\\")
}

/// The titles of `[customExecutables]` (`<n>\title`, `<n>\binary`) in the
/// order of `n`, each title once. One pass over the section's keys.
fn executables(ini: &Ini) -> (Vec<String>, BTreeMap<String, String>) {
    let mut rows: BTreeMap<u64, (String, String)> = BTreeMap::new();
    for (key, raw) in ini.items("customExecutables") {
        let Some((n, field)) = key.split_once('\\') else {
            continue;
        };
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // A row number past u64 is no row MO2 writes.
        let Ok(n) = n.parse::<u64>() else {
            continue;
        };
        let row = rows.entry(n).or_default();
        match field {
            "title" => row.0 = clean(&raw),
            "binary" => row.1 = clean(&raw),
            _ => {}
        }
    }
    let mut titles = Vec::new();
    let mut binaries = BTreeMap::new();
    for (title, binary) in rows.into_values() {
        if !title.is_empty() && !binaries.contains_key(&title) {
            titles.push(title.clone());
            binaries.insert(title, binary);
        }
    }
    (titles, binaries)
}

/// The profiles' folder: `[Settings] profiles_directory`, else
/// `profiles` below `base_directory`, else below the instance folder.
fn profiles_root(ini: &Ini, folder: &Path) -> PathBuf {
    let base = value(ini, "Settings", "base_directory");
    let base_dir = if base.is_empty() {
        folder.to_owned()
    } else {
        host_path(&base, folder)
    };
    match value(ini, "Settings", "profiles_directory").as_str() {
        "" => base_dir.join("profiles"),
        raw => host_path(raw, &base_dir),
    }
}

/// A path of the ini on the host: `%BASE_DIR%` is `base`, a drive (`X:`)
/// is dropped, `\` and `/` both separate, a relative path lies below
/// `base`. Not resolved: the walk to it judges every component.
fn host_path(raw: &str, base: &Path) -> PathBuf {
    let mut bytes = Vec::new();
    let mut rest = raw;
    while let Some(i) = rest.find("%BASE_DIR%") {
        bytes.extend_from_slice(&rest.as_bytes()[..i]);
        bytes.extend_from_slice(base.as_os_str().as_bytes());
        rest = &rest[i + "%BASE_DIR%".len()..];
    }
    bytes.extend_from_slice(rest.as_bytes());
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        bytes.drain(..2);
    }
    for b in &mut bytes {
        if *b == b'\\' {
            *b = b'/';
        }
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}
