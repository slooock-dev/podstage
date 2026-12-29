//! The move step of a switch: the source renamed into place, or copied
//! through `prefix.partial-<stamp>` and compared before the rename, with
//! a replaced prefix set aside first.

use super::folders::PREFIX;
use super::steps::{Steps, failed, io_failed};
use super::{copy, journal, rows, seed};
use crate::error::Result;
use crate::fsx::{Folder, Kind};
use podstage_proto::session_files::{JournalOp, MoveMethod, SwitchFile};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

impl Steps<'_> {
    /// Where the source of a to_shared lies: its parent opened beneath the
    /// sandbox's HOME with no link followed, and its name. A detach's D is
    /// walked through the fence of the plan ([`World::walk`]) and only read.
    ///
    /// [`World::walk`]: super::folders::World::walk
    pub(super) fn source(
        &self,
        j: &SwitchFile,
    ) -> Result<(Option<Folder>, PathBuf, std::ffi::OsString)> {
        let src = PathBuf::from(j.source.clone().unwrap_or_default());
        let name = src.file_name().unwrap_or_default().to_owned();
        let parent_path = src.parent().map(Path::to_path_buf).unwrap_or_default();
        if j.op == JournalOp::Detach {
            // D's folder walked again, through the fence the plan walked
            // it: a link set since into a HOME refuses here.
            let opened = self
                .world
                .open_walked(&self.game.id, &parent_path)
                .map_err(|why| failed(format!("{} {why}", parent_path.display())))?;
            return Ok((opened, src, name));
        }
        let open = {
            let place = self
                .world
                .place(j.sandbox.as_deref().unwrap_or_default())
                .ok_or_else(|| failed("the sandbox of the change is gone"))?;
            let rest = parent_path
                .strip_prefix(&place.home)
                .map_err(|_| failed(format!("{} lies outside its HOME", src.display())))?;
            let parts: Vec<&OsStr> = rest.iter().collect();
            Folder::open_beneath(&place.home, &parts, false)
        };
        match open {
            Ok(f) => Ok((Some(f), src, name)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, src, name)),
            Err(e) => Err(io_failed("cannot open", &src, &e)),
        }
    }

    /// Step move of a to_shared or a detach: the chosen source becomes S.
    /// Rename: source present and S absent moves it; S present and source
    /// absent is a finished rename; both present is an error left to the
    /// user. Copy: a partial left by a killed copy is removed, the copy
    /// restarts from the intact source and is compared byte by byte before
    /// its rename makes it S.
    pub(super) fn move_step(&self, j: &mut SwitchFile) -> Result<Option<String>> {
        let g = self.dir.folder();
        let gp = self.dir.path();
        let s_name = OsStr::new(PREFIX);
        let s_path = gp.join(PREFIX);
        let lstat = |f: &Folder, n: &OsStr, p: &Path| {
            f.lstat(n).map_err(|e| io_failed("cannot read", p, &e))
        };
        if let Some(kept) = j.replaced.as_deref().filter(|k| !k.is_empty()) {
            let kept_name = Path::new(kept).file_name().unwrap_or_default();
            if lstat(g, kept_name, Path::new(kept))?.is_none()
                && lstat(g, s_name, &s_path)?.is_some()
            {
                g.rename(s_name, g, kept_name)
                    .map_err(|e| io_failed("cannot keep", &s_path, &e))?;
                self.say(&format!("kept the existing {} as {kept}", s_path.display()));
            }
        }
        if j.method == Some(MoveMethod::Empty) {
            return Ok(None);
        }
        if let Some(rec) = &j.copier
            && rows::partial_name(&rec.dest, &gp)
            && seed::copier_live(self.ctx, rec)
        {
            return Ok(Some(rec.dest.clone()));
        }
        let mut partials: Vec<String> = g
            .names()
            .map_err(|e| io_failed("cannot list", &gp, &e))?
            .into_iter()
            .filter_map(|n| n.into_string().ok())
            .filter(|n| n.starts_with("prefix.partial-"))
            .collect();
        partials.sort();
        for partial in partials {
            copy::remove_copy(g, OsStr::new(&partial))
                .map_err(|e| io_failed("cannot remove", &gp.join(&partial), &e))?;
            self.say(&format!(
                "removed the incomplete copy {}",
                gp.join(&partial).display()
            ));
        }
        let (parent, src, name) = self.source(j)?;
        let mut s = match &parent {
            Some(p) => lstat(p, &name, &src)?.is_some(),
            None => false,
        };
        let mut t = lstat(g, s_name, &s_path)?.is_some();
        if s && t
            && g.open_dir(s_name)
                .and_then(|d| copy::is_empty(&d))
                .unwrap_or(false)
        {
            g.rmdir(s_name)
                .map_err(|e| io_failed("cannot remove", &s_path, &e))?;
            t = false;
        }
        if s && j.op == JournalOp::ToShared {
            self.recheck(j, parent.as_ref(), &name, &src)?;
        }
        if j.method == Some(MoveMethod::Rename) {
            if s && t {
                return Err(failed(format!(
                    "both {} and {} exist",
                    src.display(),
                    s_path.display()
                )));
            }
            if !s && !t {
                return Err(failed(format!(
                    "neither {} nor {} exists",
                    src.display(),
                    s_path.display()
                )));
            }
            if let (true, Some(p)) = (s, &parent) {
                match p.rename(&name, g, s_name) {
                    Ok(()) => {
                        g.sync().map_err(|e| io_failed("cannot sync", &gp, &e))?;
                        self.say(&format!("moved {} to {}", src.display(), s_path.display()));
                        t = true;
                        s = false;
                    }
                    Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                        j.method = Some(MoveMethod::Copy);
                        self.write(j)?;
                        self.say(&format!(
                            "{} lies on another file system, copying",
                            src.display()
                        ));
                    }
                    Err(e) => return Err(io_failed("cannot move", &src, &e)),
                }
            }
        }
        if j.method == Some(MoveMethod::Copy) && !t {
            let Some(p) = parent.as_ref().filter(|_| s) else {
                return Err(failed(format!(
                    "neither {} nor {} exists",
                    src.display(),
                    s_path.display()
                )));
            };
            self.copy(p, &name, &src)?;
        }
        if j.kind == "umu"
            && let Ok(target) = g.open_dir(s_name)
            && copy::point_pfx_home(&target)
                .map_err(|e| io_failed("cannot point", &s_path.join("pfx"), &e))?
        {
            self.say(&format!(
                "pointed {} at its own folder",
                s_path.join("pfx").display()
            ));
        }
        Ok(None)
    }

    /// The survey's rules on the source again, at the move: not another
    /// game's, no link, and umu-run's default folder only while the game
    /// is alone in it and no journal keeps it.
    pub(super) fn recheck(
        &self,
        j: &SwitchFile,
        parent: Option<&Folder>,
        name: &OsStr,
        src: &Path,
    ) -> Result<()> {
        let text = src.to_string_lossy().into_owned();
        if journal::taken(self.ctx, &self.game.id).contains(&text) {
            return Err(failed(format!(
                "{text} is another game's; it stays where it is"
            )));
        }
        if let Some(p) = parent
            && p.lstat(name)
                .ok()
                .flatten()
                .is_some_and(|m| m.kind == Kind::Link)
        {
            return Err(failed(format!(
                "{text} is a symbolic link; move it by hand"
            )));
        }
        let place = self.world.place(j.sandbox.as_deref().unwrap_or_default());
        let is_u = place
            .and_then(|p| super::folders::u_of(&p.home, self.game))
            .is_some_and(|u| u == src);
        if is_u
            && (self.world.others_claim(&self.game.id, src)
                || journal::kept(self.ctx).contains_key(&text))
        {
            return Err(failed(format!(
                "{text} is umu-run's default folder and not this game's alone; it stays where it is"
            )));
        }
        Ok(())
    }

    pub(super) fn copy(&self, parent: &Folder, name: &OsStr, src: &Path) -> Result<()> {
        let g = self.dir.folder();
        let gp = self.dir.path();
        let partial = format!("prefix.partial-{}", super::micro_stamp(self.ctx));
        let partial_os = OsStr::new(&partial);
        let made = (|| -> io::Result<Option<PathBuf>> {
            let source = parent.open_dir(name)?;
            let into = copy::copy_new(&source, g, partial_os, |_| Ok(()))?;
            copy::differs(&source, &into)
        })();
        match made {
            Ok(None) => {}
            Ok(Some(at)) => {
                let _ = copy::remove_copy(g, partial_os);
                return Err(failed(format!(
                    "the copy of {} differs at {}; the source is unchanged",
                    src.display(),
                    at.display()
                )));
            }
            Err(e) => {
                let _ = copy::remove_copy(g, partial_os);
                return Err(io_failed("cannot copy", src, &e));
            }
        }
        g.rename(partial_os, g, OsStr::new(PREFIX))
            .and_then(|()| g.sync())
            .map_err(|e| io_failed("cannot rename", &gp.join(&partial), &e))?;
        self.say(&format!(
            "copied {} to {}, verified; the source stays as it is",
            src.display(),
            gp.join(PREFIX).display()
        ));
        Ok(())
    }
}
