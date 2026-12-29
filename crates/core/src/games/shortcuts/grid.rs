//! The account's `grid` folder: art copied in under the shortcut appid,
//! art of a stem no game names removed. Reached beneath the account's
//! `config` folder with no link followed; each picture read through
//! [`art::copy::read`], since an art value may name a file the session can
//! swap for a link.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::api::limits::ART_BYTES_MAX;

use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind as Entry};
use crate::games::art::{self, copy::NoPicture};
use crate::games::model::Game;
use crate::games::own::Fence;

/// The account's art folder below `config`.
pub(super) const GRID: &str = "grid";
/// The picture types Steam reads from `grid`.
const ART_EXTS: [&str; 3] = [".png", ".jpg", ".jpeg"];
/// Art slot and the suffix of its file stem after the appid, in the order
/// the reference handles them.
const ART: [(&str, &str); 5] = [
    ("grid", "p"),
    ("wide", ""),
    ("hero", "_hero"),
    ("logo", "_logo"),
    ("icon", "_icon"),
];

/// The `grid` folder of an account, made on the first copy.
pub(super) struct Grid<'a> {
    cfg: &'a Folder,
    path: PathBuf,
    folder: Option<Folder>,
}

impl<'a> Grid<'a> {
    pub(super) fn open(cfg: &'a Folder, cfg_path: &Path) -> Result<Grid<'a>> {
        let path = cfg_path.join(GRID);
        let folder = match cfg.open_dir(OsStr::new(GRID)) {
            Ok(folder) => Some(folder),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(Error::io("open", &path, &e)),
        };
        Ok(Grid { cfg, path, folder })
    }

    /// Brings the grid files of `appid` in line with `g`'s art (None:
    /// removes them all), each picture read within `fence`; a picture not
    /// copied is one line in `problems`. Returns the icon file's name, ""
    /// for none.
    pub(super) fn sync(
        &mut self,
        g: Option<&Game>,
        appid: u32,
        fence: &Fence,
        problems: &mut Vec<String>,
    ) -> Result<String> {
        let mut icon = String::new();
        for (slot, suffix) in ART {
            let stem = format!("{appid}{suffix}");
            let current = self.current(&stem)?;
            let mut wanted: Option<String> = None;
            if let Some(g) = g
                && let Some(src) = Some(art::slot_value(&g.art, slot)).filter(|s| !s.is_empty())
            {
                let id = &g.id;
                match art::copy::read(fence, src) {
                    Ok(picture) => {
                        let name = format!("{stem}.{}", picture.ext);
                        self.copy(&picture.data, &name)?;
                        if slot == "icon" {
                            icon = name.clone();
                        }
                        wanted = Some(name);
                    }
                    Err(NoPicture::Name) => {
                        problems.push(format!("{id}: {slot} art must be png or jpg ({src})"));
                    }
                    Err(NoPicture::Missing) => {
                        problems.push(format!("{id}: {slot} art not found ({src})"));
                    }
                    Err(why) => problems.push(format!(
                        "{id}: {slot} art not copied ({src}): {}",
                        why.text()
                    )),
                }
            }
            for name in current {
                if wanted.as_deref() != Some(name.as_str())
                    && let Some(folder) = &self.folder
                {
                    folder
                        .remove(OsStr::new(&name))
                        .map_err(|e| Error::io("remove", &self.path.join(&name), &e))?;
                }
            }
        }
        Ok(icon)
    }

    /// The grid files of `stem` that exist, folders left out.
    fn current(&self, stem: &str) -> Result<Vec<String>> {
        let Some(folder) = &self.folder else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for ext in ART_EXTS {
            let name = format!("{stem}{ext}");
            match folder.lstat(OsStr::new(&name)) {
                Ok(Some(m)) if m.kind != Entry::Dir => out.push(name),
                Ok(_) => {}
                Err(e) => return Err(Error::io("look at", &self.path.join(&name), &e)),
            }
        }
        Ok(out)
    }

    /// Writes `bytes` as grid file `name` unless it holds them.
    fn copy(&mut self, bytes: &[u8], name: &str) -> Result<()> {
        let same = self.folder.as_ref().is_some_and(|f| {
            f.read_regular(OsStr::new(name), ART_BYTES_MAX)
                .ok()
                .flatten()
                .is_some_and(|b| b == bytes)
        });
        if same {
            return Ok(());
        }
        if self.folder.is_none() {
            self.folder = Some(
                self.cfg
                    .open_below(&[OsStr::new(GRID)], true)
                    .map_err(|e| Error::io("make", &self.path, &e))?,
            );
        }
        let target = self.path.join(name);
        self.folder
            .as_ref()
            .ok_or_else(|| Error::new(Code::Internal, "no grid folder"))?
            .write_atomic(OsStr::new(name), 0o644, |f| f.write_all(bytes))
            .map_err(|e| Error::io("write", &target, &e))
    }
}
