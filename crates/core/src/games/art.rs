//! Artwork of the global list: one picture per slot, the game's in every
//! sandbox.
//!
//! An upload is staged as `art/_shared/staged/<id>-<slot>.<ext>` until the
//! entry is saved; cancelling ([`discard`]) leaves the stored picture as it
//! was. The save ([`store`], run before the config write) copies the staged
//! file to `art/_shared/<id>-<slot>-<sha256[:12]>.<ext>`: the name carries
//! the content, so another entry naming the old picture keeps it, and a
//! refused config write leaves an unreferenced file, never an entry naming
//! a missing one. [`sweep`] deletes the stored pictures no entry names any
//! more. A staged file nobody saved is deleted after [`STAGED_TTL`], at
//! each upload and by [`prune_staged`].
//!
//! The type of an upload is its magic bytes: never a file name or a content
//! type a caller sent. Every file below `art/` is reached through a
//! [`Folder`] (`openat` with `O_NOFOLLOW` per component, temp file with
//! `O_EXCL|O_NOFOLLOW`, `renameat`): a link in the artwork folder is never
//! written through, read, or deleted through. A path an `art` value names
//! is walked one judged component at a time ([`fsx::walk`]): nothing in the
//! sandbox HOMEs or this program's other folders is looked at for it.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::limits::{ART_BYTES_MAX, BODY_IMAGE_BYTES};
use podstage_proto::{Code, GameId};
use sha2::{Digest, Sha256};

use crate::config::{self, Art, RawGame, trim_space};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened, Place, Walked, canonicalize_lax};
use crate::run::Ctx;

use super::model::Roots;
use super::own::Fence;

pub(crate) mod copy;
mod unnamed;

pub(crate) use unnamed::starts_as_picture;
pub use unnamed::take_unnamed;

/// The slots of a game's [`Art`], in the order the editors show them.
pub const SLOTS: [&str; 5] = ["grid", "wide", "hero", "logo", "icon"];

/// The file endings of an art picture: the types Steam reads from its
/// `grid` folder.
pub const ART_EXTS: [&str; 3] = [".png", ".jpg", ".jpeg"];

/// A staged upload nobody saved is deleted after this.
pub const STAGED_TTL: Duration = Duration::from_secs(24 * 60 * 60);

const SHARED: &str = "_shared";
const STAGED: &str = "staged";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xff\xd8\xff";

/// The slots a picture can be uploaded for.
pub fn slots() -> &'static [&'static str] {
    &SLOTS
}

/// `png` or `jpg` by the magic bytes of `data`; None for anything else.
fn image_ext(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(PNG) {
        Some("png")
    } else if data.starts_with(JPEG) {
        Some("jpg")
    } else {
        None
    }
}

/// The value of `slot` in `art`; empty for an unknown slot.
pub fn slot_value<'a>(art: &'a Art, slot: &str) -> &'a str {
    match slot {
        "grid" => &art.grid,
        "wide" => &art.wide,
        "hero" => &art.hero,
        "logo" => &art.logo,
        "icon" => &art.icon,
        _ => "",
    }
}

fn set_slot(art: &mut Art, slot: &str, value: String) {
    match slot {
        "grid" => art.grid = value,
        "wide" => art.wide = value,
        "hero" => art.hero = value,
        "logo" => art.logo = value,
        "icon" => art.icon = value,
        _ => {}
    }
}

fn staged_dir(ctx: &Ctx) -> PathBuf {
    ctx.paths.art_dir().join(SHARED).join(STAGED)
}

/// The staged upload of `game` for `slot`, as the editor passes it back.
fn staged_path(ctx: &Ctx, game: &GameId, slot: &str, ext: &str) -> PathBuf {
    staged_dir(ctx).join(format!("{game}-{slot}.{ext}"))
}

/// Stages `data` as the picture of `game` for `slot` and returns the path
/// the editor puts in `art[slot]`. The entry and its stored picture stay as
/// they are: [`store`] of that path keeps it. An upload of the other type
/// replaces the first. `Invalid` for an unknown slot or no data, `TooLarge`
/// above [`ART_BYTES_MAX`] bytes, `UnsupportedType` for anything but a PNG
/// or JPEG picture, `Forbidden` when a link takes the artwork folder
/// elsewhere. The file's time is the clock's: the expiry reads it.
pub fn stage(ctx: &Ctx, game: &GameId, slot: &str, data: &[u8]) -> Result<PathBuf> {
    if !SLOTS.contains(&slot) {
        return Err(field("slot", &format!("one of {}", SLOTS.join(", "))));
    }
    if data.is_empty() {
        return Err(field("data", "empty"));
    }
    if data.len() as u64 > ART_BYTES_MAX {
        return Err(Error::new(
            Code::TooLarge,
            format!("a picture is at most {ART_BYTES_MAX} bytes"),
        ));
    }
    let Some(ext) = image_ext(data) else {
        return Err(Error::new(
            Code::UnsupportedType,
            "not a PNG or JPEG picture",
        ));
    };
    prune_staged(ctx)?;
    let folder = folder(ctx, &[SHARED, STAGED], true)?.ok_or_else(missing_folder)?;
    let now = ctx.clock.now();
    let name = format!("{game}-{slot}.{ext}");
    folder
        .write_atomic(OsStr::new(&name), 0o644, |tmp| {
            tmp.write_all(data)?;
            tmp.set_modified(now)
        })
        .map_err(failed)?;
    for other in ["png", "jpg"] {
        if other != ext {
            folder
                .remove(OsStr::new(&format!("{game}-{slot}.{other}")))
                .map_err(failed)?;
        }
    }
    Ok(staged_path(ctx, game, slot, ext))
}

/// Deletes the regular files of every `art/<folder>/staged` older than
/// [`STAGED_TTL`] (an editor closed without a save), the number deleted.
/// A folder or file that is a link is never entered, followed or deleted;
/// what cannot be read is left alone.
pub fn prune_staged(ctx: &Ctx) -> Result<usize> {
    let Ok(art) = Folder::open_beneath(&ctx.paths.art_dir(), &[], false) else {
        return Ok(0);
    };
    let now = ctx.clock.now();
    let mut removed = 0;
    for name in art.names().map_err(failed)? {
        let Ok(Some(meta)) = art.lstat(&name) else {
            continue;
        };
        if meta.kind != Kind::Dir {
            continue;
        }
        let Ok(staged) = art
            .open_dir(&name)
            .and_then(|d| d.open_dir(OsStr::new(STAGED)))
        else {
            continue;
        };
        for file in staged.names().unwrap_or_default() {
            let Ok(Some(meta)) = staged.lstat(&file) else {
                continue;
            };
            let old = now
                .duration_since(meta.mtime)
                .is_ok_and(|age| age > STAGED_TTL);
            if meta.kind == Kind::Regular && old && staged.remove(&file).unwrap_or(false) {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Deletes `game`'s staged uploads: the editor closed without a save. The
/// entry and its stored pictures stay. The number deleted.
pub fn discard(ctx: &Ctx, game: &GameId) -> Result<usize> {
    let Some(staged) = folder(ctx, &[SHARED, STAGED], false)? else {
        return Ok(0);
    };
    let mut removed = 0;
    for slot in SLOTS {
        for ext in ["png", "jpg"] {
            let name = format!("{game}-{slot}.{ext}");
            if staged.remove(OsStr::new(&name)).map_err(failed)? {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// `art` of the entry `game` as the save writes it: each slot that holds
/// this game's staged upload for that slot becomes the stored picture
/// `art/_shared/<id>-<slot>-<sha256[:12]>.<ext>`, copied when it is not
/// there yet. Every other value is kept. `Invalid` with a field `art.<slot>`
/// for a slot that names another slot's or game's staged upload, or an
/// upload that is gone or no longer a PNG or JPEG picture: such a path is
/// deleted by the next upload or prune. A value is resolved by [`walked`].
pub fn store(ctx: &Ctx, game: &GameId, art: &Art) -> Result<Art> {
    let roots = Roots::resolve(&ctx.paths);
    let art_dir = ctx.paths.art_dir();
    let real_art = canonicalize_lax(&art_dir);
    let fence = Fence::new(&ctx.paths, &config::load(ctx)?, &art_dir);
    let mut plan = Vec::new();
    let mut fields = serde_json::Map::new();
    for slot in SLOTS {
        let Some(path) = walked(&fence, &roots, slot_value(art, slot)) else {
            continue;
        };
        let own = ["png", "jpg"]
            .into_iter()
            .find(|ext| path == canonicalize_lax(&staged_path(ctx, game, slot, ext)));
        match own {
            Some(ext) => plan.push((slot, ext)),
            None if is_staged(&path, &real_art) => {
                fields.insert(
                    format!("art.{slot}"),
                    "names another upload's staged picture".into(),
                );
            }
            None => {}
        }
    }
    let mut out = art.clone();
    let shared = folder(ctx, &[SHARED], !plan.is_empty())?;
    for (slot, ext) in plan {
        let stored = shared
            .as_ref()
            .and_then(|s| store_one(s, game, slot, ext).transpose());
        match stored {
            Some(Ok(name)) => set_slot(&mut out, slot, stored_value(ctx, &name)),
            Some(Err(e)) => return Err(e),
            None => {
                fields.insert(format!("art.{slot}"), "the staged upload is gone".into());
            }
        }
    }
    if fields.is_empty() {
        return Ok(out);
    }
    let detail = fields
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("; ");
    Err(Error::new(Code::Invalid, detail).with("fields", fields))
}

/// The `art` value of stored picture `name`.
fn stored_value(ctx: &Ctx, name: &str) -> String {
    let path = ctx.paths.art_dir().join(SHARED).join(name);
    path.to_string_lossy().into_owned()
}

/// Copies staged `<id>-<slot>.<ext>` under its content name into `shared`
/// and returns that name; None when the staged file is gone or no longer
/// holds a picture of that type.
fn store_one(shared: &Folder, game: &GameId, slot: &str, ext: &str) -> Result<Option<String>> {
    let staged = shared.open_dir(OsStr::new(STAGED));
    let staged = match staged {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e)),
    };
    let name = format!("{game}-{slot}.{ext}");
    let Opened::Regular(file, meta) = staged.open_regular(OsStr::new(&name)).map_err(failed)?
    else {
        return Ok(None);
    };
    if meta.len() > ART_BYTES_MAX {
        return Ok(None);
    }
    let Some(data) = fsx::read_capped(file, ART_BYTES_MAX).map_err(failed)? else {
        return Ok(None);
    };
    if image_ext(&data) != Some(ext) {
        return Ok(None);
    }
    keep(shared, game, slot, ext, &data).map(Some)
}

/// Writes picture `data` of type `ext` under its content name into
/// `shared`, unless it is there, and returns that name.
fn keep(shared: &Folder, game: &GameId, slot: &str, ext: &str, data: &[u8]) -> Result<String> {
    let digest = fsx::hex(&Sha256::digest(data));
    let stored = format!("{game}-{slot}-{}.{ext}", &digest[..12]);
    let have = shared.lstat(OsStr::new(&stored)).map_err(failed)?;
    if !matches!(have, Some(m) if m.kind == Kind::Regular) {
        shared
            .write_atomic(OsStr::new(&stored), 0o644, |tmp| tmp.write_all(data))
            .map_err(failed)?;
    }
    Ok(stored)
}

/// A stored picture as the service answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    pub data: Vec<u8>,
    /// `image/png` or `image/jpeg`, from the file's first bytes.
    pub mime: &'static str,
    /// `"<mtime ns hex>-<size hex>"`, quotes included; the answer is
    /// `private, no-cache` and revalidated by it.
    pub etag: String,
}

/// The picture `art[slot]` of a game names, for a device: a regular PNG or
/// JPEG file of at most `body_image_bytes` that `allows` (the rules of a
/// device's listing: [`crate::ops::fs::Reach::allows_at`]) or that lies in
/// the artwork folder, which that rule would refuse as part of the data
/// folder. The path is walked ([`fsx::walk`]) with that rule as the judge:
/// every component before it is touched, on the way the artwork folder's
/// own folders passed through; the path read back from the descriptor is
/// judged at the end, so a link swapped in after a check leads nowhere the
/// rule did not see. The file itself is opened with
/// [`Folder::open_regular`] (`O_NOFOLLOW`, `fstat` of the open file). The
/// type is decided by the first bytes read, never by the file name (which
/// must end in `.png`, `.jpg` or `.jpeg`, any case). `NotFound` for
/// anything else, with one text for every reason: a caller learns nothing
/// about files outside. `Invalid` for an unknown slot.
pub fn serve(
    ctx: &Ctx,
    art: &Art,
    slot: &str,
    allows: &dyn Fn(&Path, Place) -> bool,
) -> Result<Served> {
    if !SLOTS.contains(&slot) {
        return Err(field("slot", &format!("one of {}", SLOTS.join(", "))));
    }
    let none = || Error::new(Code::NotFound, "no artwork for this game and slot");
    let found = located(ctx, art, slot, allows).ok_or_else(none)?;
    let Some(name) = &found.name else {
        return Err(none());
    };
    let dir = found.folder().map_err(|_| none())?;
    let Ok(Opened::Regular(file, meta)) = dir.open_regular(name) else {
        return Err(none());
    };
    picture(file, &meta).ok_or_else(none)
}

/// The open `file` as an answer: a PNG or JPEG of at most
/// `body_image_bytes` by its first bytes, else None.
pub(crate) fn picture(file: std::fs::File, meta: &std::fs::Metadata) -> Option<Served> {
    if meta.len() > BODY_IMAGE_BYTES {
        return None;
    }
    let data = fsx::read_capped(file, BODY_IMAGE_BYTES).ok()??;
    let mime = match image_ext(&data)? {
        "png" => "image/png",
        _ => "image/jpeg",
    };
    let etag = format!("\"{:x}-{:x}\"", mtime_ns(meta), meta.len());
    Some(Served { data, mime, etag })
}

/// [`serve`] would answer `art[slot]` by its path, kind and name; the
/// file is not opened. For a list that names the slots it can show: one
/// that read every picture would read up to five per game. A file that
/// changed since is judged again by `serve`, which reads its bytes.
pub fn servable(ctx: &Ctx, art: &Art, slot: &str, allows: &dyn Fn(&Path, Place) -> bool) -> bool {
    SLOTS.contains(&slot) && located(ctx, art, slot, allows).is_some()
}

/// The regular file `art[slot]` names with a picture's file name, walked
/// as [`serve`] describes; None for anything else.
fn located(
    ctx: &Ctx,
    art: &Art,
    slot: &str,
    allows: &dyn Fn(&Path, Place) -> bool,
) -> Option<fsx::Reached> {
    let raw = trim_space(slot_value(art, slot));
    let expanded = Roots::resolve(&ctx.paths).expand(raw).ok()?;
    if !expanded.starts_with('/') {
        return None;
    }
    let art_root = canonicalize_lax(&ctx.paths.art_dir());
    let judge = |p: &Path, place: Place| {
        let open = p.starts_with(&art_root)
            || (place == Place::Way && art_root.starts_with(p))
            || allows(p, place);
        (!open).then_some(())
    };
    let Ok(Walked::Found(found)) = fsx::walk(Path::new(&expanded), &judge, &[]) else {
        return None;
    };
    let ext = found
        .real
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let picture = ["png", "jpg", "jpeg"].contains(&ext.as_str());
    (picture && found.kind == Kind::Regular && found.name.is_some()).then_some(found)
}

fn mtime_ns(meta: &std::fs::Metadata) -> i128 {
    i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec())
}

/// Deletes the stored pictures (`art/<folder>/<file>`) that `before` named
/// and no entry of `games` names any more; staged uploads and files
/// elsewhere are never touched. Run after the config write. The number
/// deleted. A value is resolved by [`walked`].
pub fn sweep(ctx: &Ctx, before: &[Art], games: &[RawGame]) -> Result<usize> {
    let roots = Roots::resolve(&ctx.paths);
    let art_dir = ctx.paths.art_dir();
    let real_art = canonicalize_lax(&art_dir);
    let fence = Fence::new(&ctx.paths, &config::load(ctx)?, &art_dir);
    let resolve = |raw: &str| walked(&fence, &roots, raw);
    let kept: BTreeSet<PathBuf> = games
        .iter()
        .flat_map(|g| SLOTS.iter().map(move |s| slot_value(&g.art, s)))
        .filter_map(resolve)
        .collect();
    let mut removed = 0;
    let mut done = BTreeSet::new();
    for art in before {
        for slot in SLOTS {
            let Some(path) = resolve(slot_value(art, slot)) else {
                continue;
            };
            let (Some(file), Some(dir)) = (path.file_name(), path.parent()) else {
                continue;
            };
            if dir.parent() != Some(real_art.as_path())
                || kept.contains(&path)
                || !done.insert(path.clone())
            {
                continue;
            }
            let Some(folder_name) = dir.file_name() else {
                continue;
            };
            let Ok(folder) = Folder::open_beneath(&art_dir, &[folder_name], false) else {
                continue;
            };
            if folder.remove(file).unwrap_or(false) {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// `art/<parts>` opened without following a link; None when it does not
/// exist and is not made. `Forbidden` when a part is a link.
fn folder(ctx: &Ctx, parts: &[&str], create: bool) -> Result<Option<Folder>> {
    let base = ctx.paths.art_dir();
    if create {
        Folder::own(&base).map_err(failed)?;
    }
    let parts: Vec<&OsStr> = parts.iter().map(OsStr::new).collect();
    match Folder::open_beneath(&base, &parts, create) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(e)
            if matches!(e.raw_os_error(), Some(c)
            if c == rustix::io::Errno::LOOP.raw_os_error()
                || c == rustix::io::Errno::NOTDIR.raw_os_error()) =>
        {
            Err(Error::new(Code::Forbidden, "the artwork folder is a link"))
        }
        Err(e) => Err(failed(e)),
    }
}

/// `raw`, an `art` value, resolved by [`fsx::walk`] with `fence` (the
/// artwork folder open) as the judge: what it names, or the missing path.
/// None for a blank value, one that is no absolute path, and one the walk
/// refuses or cannot follow: such a value is no stored picture.
fn walked(fence: &Fence, roots: &Roots, raw: &str) -> Option<PathBuf> {
    let raw = trim_space(raw);
    if raw.is_empty() {
        return None;
    }
    let expanded = roots.expand(raw).ok()?;
    match fsx::walk(Path::new(&expanded), &|p, place| fence.judge(p, place), &[]) {
        Ok(Walked::Found(found)) => Some(found.real),
        Ok(Walked::Missing(path)) => Some(path),
        Ok(Walked::Refused(_)) | Err(_) => None,
    }
}

/// `raw`, an `art` value, names a path in the artwork folder (a staged
/// upload or a stored picture), walked with every other place refused, so
/// a link out of it does not count. A device's save takes such a value
/// without its browse-root check, which refuses the data folder; what
/// [`store`] refuses there it still refuses.
pub fn in_artwork(ctx: &Ctx, raw: &str) -> bool {
    let Ok(expanded) = Roots::resolve(&ctx.paths).expand(trim_space(raw)) else {
        return false;
    };
    if !expanded.starts_with('/') {
        return false;
    }
    let art_root = canonicalize_lax(&ctx.paths.art_dir());
    let judge = |p: &Path, place: Place| {
        let open = p.starts_with(&art_root) || (place == Place::Way && art_root.starts_with(p));
        (!open).then_some(())
    };
    matches!(
        fsx::walk(Path::new(&expanded), &judge, &[]),
        Ok(Walked::Found(_) | Walked::Missing(_))
    )
}

/// `path`, resolved, is a staged upload of some game: `art/<folder>/staged/<file>`.
fn is_staged(path: &Path, real_art: &Path) -> bool {
    path.parent().is_some_and(|p| {
        p.file_name() == Some(OsStr::new(STAGED))
            && p.parent().and_then(Path::parent) == Some(real_art)
    })
}

fn field(key: &str, why: &str) -> Error {
    let mut fields = serde_json::Map::new();
    fields.insert(key.to_owned(), why.into());
    Error::new(Code::Invalid, format!("{key}: {why}")).with("fields", fields)
}

fn failed(e: io::Error) -> Error {
    Error::new(Code::Internal, format!("the artwork failed: {e}"))
}

fn missing_folder() -> Error {
    Error::new(
        Code::Internal,
        "the staging folder is missing after it was made",
    )
}
