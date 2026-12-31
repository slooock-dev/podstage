//! A picture an `art` value names, read for a copy into a sandbox: the
//! launcher's art folder and the `grid` folder of the sandbox Steam.
//!
//! The value is a host path the session may reach: a game folder or an
//! extra mount it writes, where a game can put a link, a fifo or any bytes
//! under the name the value holds. Read by path, a link there makes the
//! host copy any file it can read (a key, the config, the device records)
//! into the session's HOME, silently. So the path is walked one judged
//! component at a time with the [`Fence`] (sandbox HOMEs and this
//! program's folders refused, the artwork folder open), the file the walk
//! found must have a picture's name, it is opened beneath its folder with
//! `O_NOFOLLOW|O_NONBLOCK` and checked with `fstat`, and its first bytes
//! must be a PNG or JPEG picture.

use std::path::Path;

use podstage_proto::api::limits::ART_BYTES_MAX;

use crate::config::Config;
use crate::fsx::{self, Kind, Opened, Place, Walked};
use crate::games::own::Fence;
use crate::run::Ctx;

use super::image_ext;

/// The names a picture may have, lowercase, without the dot.
const NAMES: [&str; 3] = ["png", "jpg", "jpeg"];

/// A picture read for a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub data: Vec<u8>,
    /// `png` or `jpg`, from the first bytes; the copy's extension.
    pub ext: &'static str,
}

/// Why [`read`] gave no picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoPicture {
    /// The value is blank, no absolute path, or has no png or jpg name.
    Name,
    /// Nothing is there.
    Missing,
    /// It lies in a sandbox HOME or a folder of this program.
    Fenced,
    /// It leads to a file without a png or jpg name.
    Target,
    /// No regular file: a fifo, a device, a folder, or a link put there
    /// after the walk.
    NotFile,
    /// Its first bytes are no PNG or JPEG picture.
    NotPicture,
    /// More than [`ART_BYTES_MAX`] bytes.
    TooLarge,
    /// A component or the file cannot be opened or read: the errno name.
    Unreadable(String),
}

impl NoPicture {
    /// One line for a log; names no path.
    pub fn text(&self) -> String {
        match self {
            NoPicture::Name => "no png or jpg file name".to_owned(),
            NoPicture::Missing => "not found".to_owned(),
            NoPicture::Fenced => "it lies in a sandbox HOME or a folder of this program".to_owned(),
            NoPicture::Target => "it leads to a file without a png or jpg name".to_owned(),
            NoPicture::NotFile => "no regular file".to_owned(),
            NoPicture::NotPicture => "no PNG or JPEG picture".to_owned(),
            NoPicture::TooLarge => format!("larger than {ART_BYTES_MAX} bytes"),
            NoPicture::Unreadable(errno) => format!("cannot be read ({errno})"),
        }
    }
}

/// The fence of a copy from `cfg`'s art values: every sandbox HOME and
/// this program's folders, the artwork folder open (a stored upload).
pub fn fence(ctx: &Ctx, cfg: &Config) -> Fence {
    Fence::new(&ctx.paths, cfg, &ctx.paths.art_dir())
}

/// The picture `value` (an expanded `art` value) names, read as the module
/// says. Nothing outside what the fence leaves open is opened, listed or
/// read for it.
pub fn read(fence: &Fence, value: &str) -> Result<Picture, NoPicture> {
    fetch(fence, Path::new(value.trim()), true)
}

/// [`read`] of a picture whose file has no picture's name, for the host's
/// own copy of what a game source names ([`super::take_unnamed`]): never
/// for a value a stored entry holds, which a session's write can redirect.
pub(super) fn read_unnamed(fence: &Fence, value: &str) -> Result<Picture, NoPicture> {
    fetch(fence, Path::new(value.trim()), false)
}

/// The picture at `path`; `named`: only under a picture's name, as written
/// and as found.
fn fetch(fence: &Fence, path: &Path, named: bool) -> Result<Picture, NoPicture> {
    if !path.is_absolute() || (named && !picture_name(path)) {
        return Err(NoPicture::Name);
    }
    let unreadable = |e: std::io::Error| NoPicture::Unreadable(fsx::errno_name(&e));
    let judge = |p: &Path, place: Place| fence.judge(p, place);
    let found = match fsx::walk(path, &judge, &[]).map_err(unreadable)? {
        Walked::Found(found) => found,
        Walked::Missing(_) => return Err(NoPicture::Missing),
        Walked::Refused(_) => return Err(NoPicture::Fenced),
    };
    if named && !picture_name(&found.real) {
        return Err(NoPicture::Target);
    }
    let (Kind::Regular, Some(name)) = (found.kind, &found.name) else {
        return Err(NoPicture::NotFile);
    };
    let folder = found.folder().map_err(unreadable)?;
    let (file, meta) = match folder.open_regular(name).map_err(unreadable)? {
        Opened::Regular(file, meta) => (file, meta),
        Opened::Missing => return Err(NoPicture::Missing),
        Opened::NotRegular => return Err(NoPicture::NotFile),
    };
    if meta.len() > ART_BYTES_MAX {
        return Err(NoPicture::TooLarge);
    }
    let data = fsx::read_capped(file, ART_BYTES_MAX)
        .map_err(unreadable)?
        .ok_or(NoPicture::TooLarge)?;
    let ext = image_ext(&data).ok_or(NoPicture::NotPicture)?;
    Ok(Picture { data, ext })
}

pub(super) fn picture_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| NAMES.contains(&e.to_string_lossy().to_lowercase().as_str()))
}
