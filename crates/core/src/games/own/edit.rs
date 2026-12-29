//! An own file read and written as text by the surfaces.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use podstage_proto::Code;
use podstage_proto::api::OwnSource;

use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind, Opened};
use crate::run::Ctx;

use super::super::model::{self, Game, Roots};
use super::scope::Located;
use super::text::{
    self, NEWLINES, TEXT_MAX, decode, newline_of, not_text, too_large, with_newline,
};
use super::{
    OwnText, Scope, Target, copy_folder, copy_name, failed, field, forbidden, gone,
    internal_folder, logged, not_regular_copy,
};

/// The text of own file `path` of `game`: the sandbox's copy, or the host
/// file while no copy exists (the first write makes it). `path` is a
/// caller's spelling. `TooLarge` above [`TEXT_MAX`] bytes, `NotText` for
/// anything but UTF-8 without control characters (see [`not_text`]),
/// `OwnRefused` for a file that gets no copy, `Forbidden` through a link,
/// `OwnFailed` for a file or folder that cannot be read, with its line in
/// the service log ([`logged`]).
pub fn read(ctx: &Ctx, scope: &Scope, game: &Game, path: &str) -> Result<OwnText> {
    let sandbox = scope.sandbox();
    let host = listed(ctx, game, path)?;
    let at = Target::new(ctx, scope, sandbox, game, &host)?;
    let name = copy_name(&host);
    let found = || -> Result<(Option<Vec<u8>>, OwnSource)> {
        if let Some(folder) = copy_folder(&ctx.paths, sandbox, &game.id, false)?
            && let Some(data) = read_capped(&folder, &name, "the sandbox's copy")?
        {
            return Ok((Some(data), OwnSource::Copy));
        }
        let data = match &at.located {
            Located::Regular { dir, name } => read_capped(dir, name, "the host file")?,
            _ => None,
        };
        Ok((data, OwnSource::Desktop))
    };
    let (data, source) = found().map_err(|e| logged(scope, game, e))?;
    let data = data.ok_or_else(|| gone(false))?;
    let size = data.len() as u64;
    let text = decode(data).ok_or_else(text::not_text_error)?;
    Ok(OwnText {
        host,
        size,
        newline: newline_of(&text),
        text,
        source,
    })
}

/// Writes `text` as the sandbox's copy of own file `path`; the host file
/// stays. `newline` (one of CRLF, LF, CR) turns every line break of `text`
/// into it, as a browser text area hands back LF only; None writes the
/// text as sent. Atomic: a temp file of its own in the copy's folder,
/// renamed over the copy. A first copy takes the host file's permissions.
/// `Invalid` for a control character other than tab and line breaks or a
/// bad `newline`, `TooLarge` above [`TEXT_MAX`] bytes, otherwise as
/// [`read`] and `OwnFailed` for a failed write, logged as there. Nothing is
/// made, the copy's folder included, for a host file that is gone while no
/// copy exists.
pub fn write(
    ctx: &Ctx,
    scope: &Scope,
    game: &Game,
    path: &str,
    text: &str,
    newline: Option<&str>,
) -> Result<()> {
    let sandbox = scope.sandbox();
    if not_text(text) {
        return Err(field(
            "text",
            "text without control characters other than tab and line breaks",
        ));
    }
    if let Some(n) = newline
        && !NEWLINES.contains(&n)
    {
        return Err(field("newline", "must be \\n, \\r\\n or \\r"));
    }
    let data = match newline {
        Some(n) => with_newline(text, n),
        None => text.to_owned(),
    };
    if data.len() as u64 > TEXT_MAX {
        return Err(too_large("the text"));
    }
    let host = listed(ctx, game, path)?;
    let at = Target::new(ctx, scope, sandbox, game, &host)?;
    let name = copy_name(&host);
    let written = || -> Result<()> {
        let existing = copy_folder(&ctx.paths, sandbox, &game.id, false)?;
        let mut mode = None;
        if let Some(folder) = &existing {
            match folder.lstat(&name).map_err(failed)? {
                None => {}
                Some(m) if m.kind == Kind::Regular => {
                    match folder.open_regular(&name).map_err(failed)? {
                        Opened::Regular(_, meta) => {
                            mode = Some(meta.permissions().mode() & 0o777);
                        }
                        _ => return Err(not_regular_copy()),
                    }
                }
                Some(_) => return Err(not_regular_copy()),
            }
        }
        let mode = match mode {
            Some(m) => m,
            None => match &at.located {
                Located::Regular { dir, name } => match dir.open_regular(name).map_err(failed)? {
                    Opened::Regular(_, meta) => meta.permissions().mode() & 0o777,
                    _ => return Err(gone(false)),
                },
                _ => return Err(gone(false)),
            },
        };
        let mode = if mode == 0 { 0o644 } else { mode };
        let folder = match existing {
            Some(f) => f,
            None => {
                copy_folder(&ctx.paths, sandbox, &game.id, true)?.ok_or_else(internal_folder)?
            }
        };
        folder
            .write_atomic(&name, mode, |tmp| {
                io::Write::write_all(tmp, data.as_bytes())
            })
            .map_err(failed)
    };
    written().map_err(|e| logged(scope, game, e))
}

/// The own file of `game` that `path` (a caller's spelling, resolved by
/// [`model::own_path`]) names: the one lookup of the read, the write and
/// the routes' answers. `Invalid` with the field `path` for a path that is
/// not one, `NotFound` when the game does not list it.
pub fn listed(ctx: &Ctx, game: &Game, path: &str) -> Result<PathBuf> {
    let want = model::own_path(path, &Roots::resolve(&ctx.paths))?;
    game.own_files
        .iter()
        .find(|f| **f == want)
        .cloned()
        .ok_or_else(|| Error::new(Code::NotFound, "the game lists no such own file"))
}

/// The bytes of regular file `name` of `dir`, None when it does not exist.
fn read_capped(dir: &Folder, name: &OsStr, what: &str) -> Result<Option<Vec<u8>>> {
    match dir.open_regular(name).map_err(failed)? {
        Opened::Missing => Ok(None),
        Opened::NotRegular => Err(forbidden("the file is no regular file")),
        Opened::Regular(file, meta) => {
            if meta.len() > TEXT_MAX {
                return Err(too_large(what));
            }
            let mut data = Vec::new();
            file.take(TEXT_MAX + 1)
                .read_to_end(&mut data)
                .map_err(failed)?;
            if data.len() as u64 > TEXT_MAX {
                return Err(too_large(what));
            }
            Ok(Some(data))
        }
    }
}
