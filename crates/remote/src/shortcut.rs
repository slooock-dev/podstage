//! The client's entry in Steam's library (F-CLT-10): a `shortcuts.vdf`
//! entry named `podstage`, tagged `podstage-client`, plus its grid art, per
//! Steam account.
//!
//! Steam keeps the shortcut list in memory and rewrites `shortcuts.vdf` on
//! exit: a file written while Steam runs is overwritten silently, so
//! [`write`] refuses then (R-CLT-07). The file goes through
//! `podstage-core`'s `steam::binvdf`, which keeps every field's wire type,
//! key spelling and order: only the client's own entry changes, every other
//! entry stays byte-identical. A file that does not come back from the codec
//! byte for byte, or whose read-back differs from what was written, is left
//! as it was (the original bytes are put back).

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_core::games::model::shortcut_appid;
use podstage_core::run::Runner;
use podstage_core::steam::binvdf::{self, BinDoc, Field, Value};

use crate::setup::{install_bytes, steam_running};

pub const NAME: &str = "podstage";
pub const TAG: &str = "podstage-client";
/// The first write of a Steam file keeps the original beside it under this
/// suffix, once.
pub const BACKUP_SUFFIX: &str = ".podstage-backup";

/// The grid art, by the grid file name's pattern; `{id}` is the shortcut's
/// app id.
pub const ART: [(&str, &[u8]); 5] = [
    ("{id}p.png", include_bytes!("../assets/capsule.png")),
    ("{id}.png", include_bytes!("../assets/wide.png")),
    ("{id}_hero.png", include_bytes!("../assets/hero.png")),
    ("{id}_logo.png", include_bytes!("../assets/logo.png")),
    ("{id}_icon.png", include_bytes!("../assets/icon.png")),
];
/// The menu entry's icon.
pub const ICON: &[u8] = include_bytes!("../assets/icon.png");

/// Steam installs below a HOME, native first.
const ROOTS: [&str; 2] = [".local/share/Steam", ".steam/steam"];
/// Trees of the Steam flatpak. Its sandbox cannot run `launch.sh`.
const FLATPAK_ROOTS: [&str; 2] = [
    ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ".var/app/com.valvesoftware.Steam/data/Steam",
];
/// Largest `shortcuts.vdf` read.
const MAX_BYTES: u64 = 64 << 20;

/// Fields Steam writes into every shortcut, set where the entry lacks them.
fn defaults() -> [(&'static str, Value); 11] {
    let s = |v: &str| Value::Str(v.as_bytes().to_vec());
    [
        ("ShortcutPath", s("")),
        ("IsHidden", Value::Int32(0)),
        ("AllowDesktopConfig", Value::Int32(1)),
        ("AllowOverlay", Value::Int32(1)),
        ("openvr", Value::Int32(0)),
        ("Devkit", Value::Int32(0)),
        ("DevkitGameID", s("")),
        ("DevkitOverrideAppID", Value::Int32(0)),
        ("LastPlayTime", Value::Int32(0)),
        ("FlatpakAppID", s("")),
        ("sortas", s("")),
    ]
}

/// What [`write`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Added,
    Updated,
    Unchanged,
}

/// The native Steam installs below `home`, resolved, without duplicates
/// (`~/.steam/steam` is usually a link to `~/.local/share/Steam`).
pub fn steam_roots(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for root in ROOTS {
        let path = home.join(root);
        if path.is_dir()
            && let Ok(real) = path.canonicalize()
            && !out.contains(&real)
        {
            out.push(real);
        }
    }
    out
}

/// Whether the Steam flatpak has a tree below `home`.
pub fn flatpak_steam(home: &Path) -> bool {
    FLATPAK_ROOTS.iter().any(|r| home.join(r).is_dir())
}

/// `userdata/<account id>` folders of `root` that hold a `config/`; `0` is
/// no account.
pub fn account_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root.join("userdata")) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| !n.is_empty() && n != "0" && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path())
        .filter(|p| p.join("config").is_dir())
        .collect();
    out.sort();
    out
}

/// The `Exe` field of the shortcut that starts `launch_sh`, quoted as Steam
/// stores it.
pub fn exe(launch_sh: &Path) -> String {
    format!("\"{}\"", launch_sh.display())
}

/// Steam's app id of the client's shortcut; its art and layout hang off it.
pub fn appid(launch_sh: &Path) -> u32 {
    shortcut_appid(&exe(launch_sh), NAME)
}

fn last<'a>(fields: &'a [Field], key: &str) -> Option<&'a Value> {
    fields
        .iter()
        .rev()
        .find(|f| f.key == key.as_bytes())
        .map(|f| &f.value)
}

fn set(entry: &mut Vec<Field>, key: &str, value: Value) {
    match entry.iter_mut().find(|f| f.key == key.as_bytes()) {
        Some(f) => f.value = value,
        None => entry.push(Field {
            key: key.as_bytes().to_vec(),
            value,
        }),
    }
}

/// The record that starts `launch_sh`; Steam's own fields of `old` (play
/// time and the like) stay.
fn entry(launch_sh: &Path, icon: &Path, old: Option<&Vec<Field>>) -> Vec<Field> {
    let s = |v: &str| Value::Str(v.as_bytes().to_vec());
    let dir = launch_sh.parent().unwrap_or(Path::new("/"));
    let mut out = old.cloned().unwrap_or_default();
    set(&mut out, "appid", Value::Int32(appid(launch_sh)));
    set(&mut out, "appname", s(NAME));
    set(&mut out, "Exe", s(&exe(launch_sh)));
    set(&mut out, "StartDir", s(&format!("\"{}\"", dir.display())));
    set(&mut out, "icon", s(&icon.display().to_string()));
    set(&mut out, "LaunchOptions", s(""));
    for (key, value) in defaults() {
        if last(&out, key).is_none() {
            out.push(Field {
                key: key.as_bytes().to_vec(),
                value,
            });
        }
    }
    let tags = vec![Field {
        key: b"0".to_vec(),
        value: s(TAG),
    }];
    set(&mut out, "tags", Value::Map(tags));
    out
}

/// Adds or updates the client's shortcut in `account`'s `shortcuts.vdf` and
/// copies the art into its grid.
///
/// Ours is the entry whose `Exe` is `launch_sh`: after the client moved, a
/// second entry is added and the old one stays. Refuses, the file as it
/// was, while Steam runs (or cannot be told closed), when the file is a
/// link, does not parse, has no `shortcuts` map or does not come back from
/// the codec byte-identically, and when the read-back differs from what was
/// written (the original bytes are put back). The art is copied first: a
/// failed copy leaves the file as it was.
pub fn write(runner: &dyn Runner, account: &Path, launch_sh: &Path) -> Result<Written, String> {
    if steam_running(runner) {
        return Err("Steam is running; it would overwrite shortcuts.vdf on exit".to_owned());
    }
    let config = account.join("config");
    let vdf = config.join("shortcuts.vdf");
    let shown = vdf.display();
    if fs::symlink_metadata(&vdf).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{shown}: is a link, left untouched"));
    }
    let original = match fs::metadata(&vdf) {
        Ok(m) if m.len() > MAX_BYTES => return Err(format!("{shown}: too large, left untouched")),
        Ok(_) => Some(fs::read(&vdf).map_err(|e| format!("{shown}: {e}"))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let mut doc = match original.as_deref() {
        Some(bytes) if !bytes.is_empty() => {
            let doc = binvdf::parse(bytes).map_err(|e| {
                format!(
                    "{shown}: not a shortcuts file ({}), left untouched",
                    e.detail
                )
            })?;
            if doc.to_bytes().ok().as_deref() != Some(bytes) {
                return Err(format!(
                    "{shown}: does not round-trip byte-identically, left untouched"
                ));
            }
            doc
        }
        _ => BinDoc {
            root: vec![Field {
                key: b"shortcuts".to_vec(),
                value: Value::Map(Vec::new()),
            }],
        },
    };
    let Some(Value::Map(shortcuts)) = doc
        .root
        .iter_mut()
        .rev()
        .find(|f| f.key == b"shortcuts")
        .map(|f| &mut f.value)
    else {
        return Err(format!("{shown}: no shortcuts map, left untouched"));
    };
    let wanted = Value::Str(exe(launch_sh).into_bytes());
    let at = shortcuts.iter().position(|f| match &f.value {
        Value::Map(fields) => last(fields, "Exe") == Some(&wanted),
        _ => false,
    });
    let old = at.and_then(|i| match &shortcuts.get(i)?.value {
        Value::Map(fields) => Some(fields.clone()),
        _ => None,
    });
    let grid = config.join("grid");
    let id = appid(launch_sh);
    copy_art(&grid, id).map_err(|e| format!("{}: {e}", grid.display()))?;
    let icon = grid.join(format!("{id}_icon.png"));
    let built = entry(launch_sh, &icon, old.as_ref());
    if old.as_ref() == Some(&built) {
        return Ok(Written::Unchanged);
    }
    let result = match at.and_then(|i| shortcuts.get_mut(i)) {
        Some(slot) => {
            slot.value = Value::Map(built);
            Written::Updated
        }
        None => {
            let next = shortcuts
                .iter()
                .filter_map(|f| std::str::from_utf8(&f.key).ok()?.parse::<u64>().ok())
                .max()
                .map_or(0, |n| n + 1);
            shortcuts.push(Field {
                key: next.to_string().into_bytes(),
                value: Value::Map(built),
            });
            Written::Added
        }
    };
    commit(&vdf, original.as_deref(), &doc)?;
    Ok(result)
}

/// Backs the file up once, replaces it, reads it back. On a difference the
/// original goes back (the bytes read, not an older backup: it would drop
/// changes made since).
fn commit(vdf: &Path, original: Option<&[u8]>, doc: &BinDoc) -> Result<(), String> {
    let shown = vdf.display();
    let bytes = doc
        .to_bytes()
        .map_err(|e| format!("{shown}: {}", e.detail))?;
    let mode = match original {
        Some(_) => fs::metadata(vdf)
            .map(|m| m.permissions().mode() & 0o7777)
            .unwrap_or(0o644),
        None => 0o644,
    };
    let backup = vdf.with_file_name(format!("shortcuts.vdf{BACKUP_SUFFIX}"));
    if let Some(original) = original
        && !backup.exists()
    {
        install_bytes(&backup, original, mode).map_err(|e| format!("{}: {e}", backup.display()))?;
    }
    install_bytes(vdf, &bytes, mode).map_err(|e| format!("{shown}: {e}"))?;
    let back = fs::read(vdf).ok().and_then(|b| binvdf::parse(&b).ok());
    if back.as_ref() == Some(doc) {
        return Ok(());
    }
    let restored = match original {
        Some(original) => install_bytes(vdf, original, mode).map(drop),
        None => fs::remove_file(vdf),
    };
    if let Err(e) = restored {
        log::error!("{shown}: the original could not be put back: {e}");
    }
    Err(format!(
        "{shown}: the read-back differs from what was written, original restored"
    ))
}

fn copy_art(grid: &Path, id: u32) -> io::Result<()> {
    fs::create_dir_all(grid)?;
    for (pattern, bytes) in ART {
        let name = pattern.replace("{id}", &id.to_string());
        install_bytes(&grid.join(name), bytes, 0o644)?;
    }
    Ok(())
}
