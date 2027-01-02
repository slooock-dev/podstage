//! What a Steam account owns, from the files its Steam leaves in the HOME:
//! the licences (`appcache/packageinfo.vdf`) and what Steam knows of each
//! app (`appcache/appinfo/appinfo_<2 hex>.vdf`). Read only, bounded, a
//! regular file through [`fsx::beneath`], no link followed: a sandbox HOME
//! is a session place.
//!
//! Both files are Steam's own and have no documentation. Their layout, all
//! numbers little endian:
//!
//! - `packageinfo.vdf`: magic `0x06565528`, universe; then per package its
//!   id, 20 bytes of digest, a change number, a token of 8 bytes and a map
//!   of binary KeyValues; the id `0xFFFFFFFF` ends the list.
//! - `appinfo_<n>.vdf`: a head of 44 bytes (magic `0x0756442A`, universe,
//!   the file's number, how many files there are, then the count of apps,
//!   the bytes of the index, the count and the bytes of the strings, the
//!   bytes of the data, two digests); the index with 80 bytes per app (id,
//!   offset and size in the data first); the strings, NUL after each; the
//!   data. An app's data is 20 bytes of digest and a map of binary
//!   KeyValues whose keys are numbers into the strings.
//!
//! A file with another magic or sizes that do not add up is not read by
//! guessing: the licences are an error then, an app info file is left out
//! and the apps it would name count as unnamed. A game in the container can
//! write both, so the work and the memory for them are bounded: by the size
//! of each file, of all app info files together, and the fields of one map.
//!
//! The package tokens and the apps' access tokens in both files belong to
//! the account: they are skipped, never kept, returned or logged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::fsx;
use crate::paths::steam_home;
use crate::steam::acf::PUBLIC_BRANCH;
use crate::steam::binvdf;

/// A field of these files: it points into the bytes that were read.
type Field<'a> = binvdf::Field<&'a [u8]>;
type Value<'a> = binvdf::Value<&'a [u8]>;

pub mod tools;

/// The licences, below the Steam root.
const PACKAGES: &str = "appcache/packageinfo.vdf";
/// The app info files' folder, below the Steam root.
const APPS: &str = "appcache/appinfo";
const PACKAGES_MAGIC: u32 = 0x0656_5528;
const APPS_MAGIC: u32 = 0x0756_442A;
/// The most each of the files is read to, and all app info files together.
/// An app takes about 1.3 KB and a package of one game some hundred bytes, so
/// this is room for an account with some 50,000 of either.
const PACKAGES_BYTES_MAX: u64 = 16 << 20;
const APPS_BYTES_MAX: u64 = 16 << 20;
const ALL_APPS_BYTES_MAX: usize = 64 << 20;
/// The most key names of an app info file, and the longest: one may be the
/// key of every field. The longest text, a name or a folder.
const NAMES_MAX: usize = 1 << 18;
const KEY_BYTES_MAX: usize = 1 << 10;
const TEXT_BYTES_MAX: usize = 4 << 10;
/// The app info files are numbered with two hex digits.
const APP_FILES: u32 = 256;
const LAST_PACKAGE: u32 = u32::MAX;
const HEAD_BYTES: usize = 44;
const INDEX_BYTES: usize = 80;
const DIGEST_BYTES: usize = 20;
/// The digest, change number and token before a package's map.
const PACKAGE_HEAD_BYTES: usize = DIGEST_BYTES + 4 + 8;
/// `licensetype`: no licence. `status`: an invalid package.
const NO_LICENCE: u64 = 0;
const INVALID: u64 = 3;

/// The games of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owned {
    /// By app id.
    pub games: BTreeMap<u32, OwnedGame>,
    /// Every app with a licence, DLCs and tools too.
    pub licensed: BTreeSet<u32>,
    /// Licensed apps without app info, or without the parts an install
    /// needs: what they are is not known until Steam's next start.
    pub unnamed: u32,
}

/// A game the account has a licence of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedGame {
    pub name: String,
    /// A single folder name below `steamapps/common`.
    pub installdir: String,
    /// Steam names a build for Linux.
    pub linux: bool,
    /// The sum of the depots an install of the public branch in English
    /// takes; an estimate. None when Steam names no size.
    pub bytes: Option<u64>,
}

/// The games the account of `home` owns. Empty without a list of licences
/// (Steam was never signed in there). `Code::Invalid` for a list in a
/// layout that is not known, `Code::Internal` for one that cannot be read.
pub fn read(home: &Path) -> Result<Owned> {
    let root = Path::new(steam_home::ROOT);
    let path = root.join(PACKAGES);
    let bytes = fsx::beneath::read(home, &path, PACKAGES_BYTES_MAX)
        .map_err(|e| Error::io("read", &home.join(&path), &e))?;
    let Some(bytes) = bytes else {
        return Ok(Owned::default());
    };
    let licensed = licensed(&bytes).map_err(|e| {
        Error::new(
            Code::Invalid,
            format!("Steam's list of licences: {}", e.detail),
        )
    })?;
    let mut out = Owned::default();
    let mut left = licensed.clone();
    each_app(
        home,
        &|id| licensed.contains(&id),
        &mut |appid, map| match described(map, &licensed) {
            Described::Game(game) => {
                out.games.insert(appid, game);
                left.remove(&appid);
            }
            Described::Other => {
                left.remove(&appid);
            }
            Described::Unknown => {}
        },
    );
    out.unnamed = u32::try_from(left.len()).unwrap_or(u32::MAX);
    out.licensed = licensed;
    Ok(out)
}

/// The build the public branch of each of `apps` has, as far as the Steam
/// of `home` knew at its last start: no licence is looked at, and an app
/// without the number is left out.
pub fn builds(home: &Path, apps: &BTreeSet<u32>) -> BTreeMap<u32, u64> {
    let mut out = BTreeMap::new();
    each_app(home, &|id| apps.contains(&id), &mut |appid, map| {
        let info = section(map, "appinfo").unwrap_or(map);
        let build = section(info, "depots")
            .and_then(|d| section(d, "branches"))
            .and_then(|b| section(b, PUBLIC_BRANCH))
            .and_then(|b| binvdf::last(b, "buildid"))
            .and_then(whole);
        if let Some(build) = build {
            out.insert(appid, build);
        }
    });
    out
}

/// Hands the info of every app of `home` that `wants` to `take`. A file
/// that does not read is left out with a log line, and so are those beyond
/// [`ALL_APPS_BYTES_MAX`].
fn each_app(home: &Path, wants: &dyn Fn(u32) -> bool, take: &mut dyn FnMut(u32, &[Field<'_>])) {
    let root = Path::new(steam_home::ROOT);
    let mut left = ALL_APPS_BYTES_MAX;
    for number in 0..APP_FILES {
        let name = format!("appinfo_{number:02x}.vdf");
        let path = root.join(APPS).join(&name);
        let bytes = match fsx::beneath::read(home, &path, APPS_BYTES_MAX) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(e) => {
                log::warn!("Steam's app info {name} cannot be read: {e}");
                // It was read up to the limit.
                left = left.saturating_sub(APPS_BYTES_MAX as usize);
                continue;
            }
        };
        let Some(rest) = left.checked_sub(bytes.len()) else {
            log::warn!("Steam's app info is too large: it is read up to {name}");
            return;
        };
        left = rest;
        if let Err(e) = apps(&bytes, wants, take) {
            log::warn!("Steam's app info {name} is not read whole: {}", e.detail);
        }
    }
}

/// The apps of every package with a licence.
fn licensed(bytes: &[u8]) -> Result<BTreeSet<u32>> {
    let mut at = 0;
    if number(bytes, &mut at)? != PACKAGES_MAGIC {
        return Err(unknown("magic"));
    }
    number(bytes, &mut at)?;
    let mut out = BTreeSet::new();
    loop {
        if number(bytes, &mut at)? == LAST_PACKAGE {
            return Ok(out);
        }
        let (map, end) = binvdf::map_at(bytes, at + PACKAGE_HEAD_BYTES, None)?;
        at = end;
        for package in &map {
            let Value::Map(package) = &package.value else {
                continue;
            };
            let is = |key: &str| binvdf::last(package, key).and_then(whole);
            if is("licensetype") == Some(NO_LICENCE) || is("status") == Some(INVALID) {
                continue;
            }
            let Some(Value::Map(ids)) = binvdf::last(package, "appids") else {
                continue;
            };
            out.extend(
                ids.iter()
                    .filter_map(|f| whole(&f.value))
                    .filter_map(|id| u32::try_from(id).ok()),
            );
        }
    }
}

/// [`each_app`] for one file.
fn apps(
    bytes: &[u8],
    wants: &dyn Fn(u32) -> bool,
    take: &mut dyn FnMut(u32, &[Field<'_>]),
) -> Result<()> {
    let mut at = 0;
    if number(bytes, &mut at)? != APPS_MAGIC {
        return Err(unknown("magic"));
    }
    at += 12;
    let mut size = || number(bytes, &mut at).map(|n| n as usize);
    let (count, index, names, strings, data) = (size()?, size()?, size()?, size()?, size()?);
    let sum = [index, strings, data]
        .iter()
        .try_fold(HEAD_BYTES, |sum, n| sum.checked_add(*n));
    if count.checked_mul(INDEX_BYTES) != Some(index) || sum != Some(bytes.len()) {
        return Err(unknown("sizes"));
    }
    let (index, rest) = bytes[HEAD_BYTES..].split_at(index);
    let (strings, data) = rest.split_at(strings);
    let index: Vec<Entry> = index
        .as_chunks::<INDEX_BYTES>()
        .0
        .iter()
        .map(Entry::of)
        .collect::<Result<_>>()?;
    // Each app has data of its own: what is read stays within the file's
    // size, whatever the index says.
    let sizes = index.iter().map(|entry| entry.size as u64).sum::<u64>();
    if sizes > data.len() as u64 {
        return Err(unknown("sizes of the apps"));
    }
    if names > NAMES_MAX {
        return Err(unknown("number of strings"));
    }
    let keys: Vec<&[u8]> = strings
        .split_inclusive(|&b| b == 0)
        .take(names + 1)
        .map(|s| s.strip_suffix(&[0]).unwrap_or(s))
        .collect();
    if keys.len() != names || keys.iter().any(|key| key.len() > KEY_BYTES_MAX) {
        return Err(unknown("strings"));
    }
    let mut broken = 0;
    for entry in index.iter().filter(|entry| wants(entry.appid)) {
        let own = data
            .get(entry.offset..)
            .and_then(|rest| rest.get(DIGEST_BYTES..entry.size));
        match own.map(|own| binvdf::map_at(own, 0, Some(&keys))) {
            Some(Ok((map, _))) => take(entry.appid, &map),
            _ => broken += 1,
        }
    }
    if broken > 0 {
        return Err(unknown(&format!("{broken} of its apps")));
    }
    Ok(())
}

/// Where the index says an app's data is.
struct Entry {
    appid: u32,
    offset: usize,
    size: usize,
}

impl Entry {
    fn of(bytes: &[u8; INDEX_BYTES]) -> Result<Entry> {
        let mut at = 0;
        Ok(Entry {
            appid: number(bytes, &mut at)?,
            offset: number(bytes, &mut at)? as usize,
            size: number(bytes, &mut at)? as usize,
        })
    }
}

/// What an app is. A game only with a name and a folder.
enum Described {
    Game(OwnedGame),
    Other,
    /// Steam has only a part of the info.
    Unknown,
}

fn described(map: &[Field<'_>], licensed: &BTreeSet<u32>) -> Described {
    let info = section(map, "appinfo").unwrap_or(map);
    let Some(common) = section(info, "common") else {
        return Described::Unknown;
    };
    let Some(kind) = text(common, "type") else {
        return Described::Unknown;
    };
    if !kind.eq_ignore_ascii_case("game") {
        return Described::Other;
    }
    let installdir = section(info, "config")
        .and_then(|c| text(c, "installdir"))
        .filter(|dir| is_folder_name(dir));
    let (Some(name), Some(installdir)) = (text(common, "name"), installdir) else {
        return Described::Unknown;
    };
    let linux = names_os(text(common, "oslist").as_deref(), "linux");
    Described::Game(OwnedGame {
        name,
        installdir,
        linux,
        bytes: section(info, "depots").and_then(|d| bytes_of(d, linux, licensed)),
    })
}

/// What the depots of an install weigh: those of the public branch for
/// this system in 64 bit and English, of the game or a DLC that is owned.
/// What another app brings (Proton, redistributables) is not counted.
fn bytes_of(depots: &[Field<'_>], linux: bool, licensed: &BTreeSet<u32>) -> Option<u64> {
    let os = if linux { "linux" } else { "windows" };
    let mut sum: Option<u64> = None;
    for depot in depots {
        let Value::Map(depot) = &depot.value else {
            continue;
        };
        if binvdf::last(depot, "depotfromapp").is_some() {
            continue;
        }
        let dlc = binvdf::last(depot, "dlcappid").and_then(whole);
        if dlc.is_some_and(|id| !u32::try_from(id).is_ok_and(|id| licensed.contains(&id))) {
            continue;
        }
        if let Some(config) = section(depot, "config") {
            let only = |key: &str| text(config, key).filter(|v| !v.is_empty());
            if only("oslist").is_some_and(|list| !names_os(Some(&list), os))
                || only("osarch").is_some_and(|arch| arch != "64")
                || only("language").is_some_and(|lang| lang != "english")
            {
                continue;
            }
        }
        let size = section(depot, "manifests")
            .and_then(|m| section(m, "public"))
            .and_then(|m| binvdf::last(m, "size"))
            .and_then(whole);
        if let Some(size) = size {
            sum = Some(sum.unwrap_or(0).saturating_add(size));
        }
    }
    sum
}

fn section<'a, 'b>(fields: &'a [Field<'b>], key: &str) -> Option<&'a [Field<'b>]> {
    match binvdf::last(fields, key)? {
        Value::Map(inner) => Some(inner),
        _ => None,
    }
}

fn text(fields: &[Field<'_>], key: &str) -> Option<String> {
    match binvdf::last(fields, key)? {
        Value::Str(s) if !s.is_empty() && s.len() <= TEXT_BYTES_MAX => {
            Some(String::from_utf8_lossy(s).into_owned())
        }
        Value::Int32(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A number, also one Steam wrote as text.
fn whole(value: &Value<'_>) -> Option<u64> {
    match value {
        Value::Int32(n) => Some(u64::from(*n)),
        Value::UInt64(n) => Some(*n),
        Value::Int64(n) => u64::try_from(*n).ok(),
        Value::Str(s) => std::str::from_utf8(s).ok()?.trim().parse().ok(),
        Value::Map(_) | Value::Float32(_) => None,
    }
}

fn names_os(list: Option<&str>, os: &str) -> bool {
    list.is_some_and(|l| l.split(',').any(|one| one.trim() == os))
}

/// A name that is one folder below another: no path, no `..`.
pub(crate) fn is_folder_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    !name.contains('\0')
        && matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        )
}

fn number(bytes: &[u8], at: &mut usize) -> Result<u32> {
    let four = bytes
        .get(*at..)
        .and_then(|rest| rest.first_chunk::<4>())
        .ok_or_else(|| unknown("end"))?;
    *at += 4;
    Ok(u32::from_le_bytes(*four))
}

fn unknown(what: &str) -> Error {
    Error::new(Code::Invalid, format!("unknown format ({what})"))
}
