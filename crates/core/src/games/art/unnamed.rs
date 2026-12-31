//! Pictures of a source whose files have no picture's name (Heroic's
//! cache): told by their first bytes, and copied when their game is added.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use podstage_proto::GameId;
use podstage_proto::api::limits::ART_BYTES_MAX;

use crate::config::{self, Art, trim_space};
use crate::error::Result;
use crate::fsx::{self, Opened};
use crate::games::model::Roots;
use crate::run::Ctx;

use super::{
    PNG, SHARED, SLOTS, copy, folder, image_ext, keep, missing_folder, set_slot, slot_value,
    stored_value,
};

/// `name` in the folder `dir` below `base` is a regular file of at most
/// [`ART_BYTES_MAX`] bytes that starts as a PNG or JPEG picture, whatever
/// its name. No link below `base` is followed. False for a file that is
/// missing or cannot be read.
pub(crate) fn starts_as_picture(base: &Path, dir: &str, name: &str) -> bool {
    let head = || -> io::Result<bool> {
        let Some(folder) = fsx::beneath::find_dir(base, Path::new(dir))? else {
            return Ok(false);
        };
        let Opened::Regular(mut file, meta) = folder.open_regular(OsStr::new(name))? else {
            return Ok(false);
        };
        let mut head = [0; PNG.len()];
        let n = fsx::read_full(&mut file, &mut head)?;
        Ok(meta.len() <= ART_BYTES_MAX && image_ext(&head[..n]).is_some())
    };
    head().unwrap_or(false)
}

/// `art` of the entry `game` as the host built it from a source, before
/// [`store`]: a picture whose file has no picture's name (Heroic's cache)
/// becomes a stored picture, since every reader of an `art` value asks for
/// the name. Read through [`copy::read_unnamed`]; one that is refused, gone
/// or cannot be stored leaves its slot empty and is logged, the game is
/// added without it. Every other value is kept.
pub fn take_unnamed(ctx: &Ctx, game: &GameId, art: &Art) -> Result<Art> {
    let mut out = art.clone();
    let roots = Roots::resolve(&ctx.paths);
    let mut fence = None;
    for slot in SLOTS {
        let value = trim_space(slot_value(art, slot));
        if value.is_empty() || copy::picture_name(Path::new(value)) {
            continue;
        }
        let fence = match &mut fence {
            Some(fence) => fence,
            none => none.insert(copy::fence(ctx, &config::load(ctx)?)),
        };
        let kept = roots
            .expand(value)
            .map_err(|e| e.detail)
            .and_then(|path| copy::read_unnamed(fence, &path).map_err(|why| why.text()))
            .and_then(|picture| {
                folder(ctx, &[SHARED], true)
                    .and_then(|shared| shared.ok_or_else(missing_folder))
                    .and_then(|shared| keep(&shared, game, slot, picture.ext, &picture.data))
                    .map_err(|e| e.detail)
            });
        let value = match kept {
            Ok(name) => stored_value(ctx, &name),
            Err(why) => {
                log::info!("{game}: {slot} picture of the source not taken: {why}");
                String::new()
            }
        };
        set_slot(&mut out, slot, value);
    }
    Ok(out)
}
