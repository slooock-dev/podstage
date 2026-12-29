//! The settings that live outside the config: login start (the unit's
//! tray mark and the autostart entry), the menu entry and the AppImage's
//! place. They are read from the disk for every answer, never kept, and
//! only a local caller changes them: a device never rewrites the service's
//! own unit or the host's menu and autostart entries (F-API-07, T-API-21).
//! `web.lan` counts with them, it enables the unit, and so does
//! `app.game_dirs`, host paths a device never changes (F-DEV-07); it needs
//! no put-back, the config write alone holds it.

use std::fs;
use std::io;
use std::path::PathBuf;

use podstage_proto::Code;
use podstage_proto::api::{AppImagePlaced, LoginStart};

use super::{AppSettings, SettingsPatch};
use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::fsx;
use crate::run::{Caller, Ctx, Progress};
use crate::setup::{self, desktop, unit};

/// The local-only fields of a patch.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Local {
    lan: Option<bool>,
    game_dirs: bool,
    login_start: Option<LoginStart>,
    menu_entry: Option<bool>,
}

impl Local {
    pub(super) fn of(patch: &SettingsPatch) -> Local {
        Local {
            lan: patch.web.lan,
            game_dirs: patch.app.game_dirs.is_some(),
            login_start: patch.app.login_start,
            menu_entry: patch.app.menu_entry,
        }
    }

    /// `Code::LocalOnly` for a device that names one of them: the whole
    /// patch is refused before anything is written.
    pub(super) fn refuse_device(&self, caller: &Caller) -> Result<()> {
        if !matches!(caller, Caller::Device(_)) {
            return Ok(());
        }
        let set = [
            self.lan.is_some(),
            self.game_dirs,
            self.login_start.is_some(),
            self.menu_entry.is_some(),
        ];
        let named: Vec<&str> = super::LOCAL_FIELDS
            .into_iter()
            .zip(set)
            .filter_map(|(field, set)| set.then_some(field))
            .collect();
        if named.is_empty() {
            return Ok(());
        }
        Err(Error::new(
            Code::LocalOnly,
            format!("only a local caller changes {}", named.join(", ")),
        ))
    }

    /// What a put-back needs, when the patch names a local field: the
    /// config `cfg` as it is and the menu entry's bytes. Called inside the
    /// patch's config update, before the patch is applied, so both are
    /// read under the lock the write takes and before anything is
    /// written; a menu file that cannot be read refuses the patch then,
    /// with nothing written.
    pub(super) fn undo(&self, ctx: &Ctx, cfg: &Config) -> Result<Option<Undo>> {
        if self.lan.is_none() && self.login_start.is_none() && self.menu_entry.is_none() {
            return Ok(None);
        }
        let menu = match self.menu_entry {
            Some(_) => Some(MenuFile::read(ctx)?),
            None => None,
        };
        Ok(Some(Undo {
            before: cfg.clone(),
            after: cfg.clone(),
            menu,
        }))
    }

    /// Runs after the config is written: the menu entry, then login start
    /// (entry and unit) or the unit sync for LAN access. A failure of
    /// either is `Code::UnitFailed`, and the patch is taken back whole, so
    /// that a refused patch writes nothing: `desktop::autostart` and
    /// `unit::write` put their own files back, the menu entry gets its
    /// bytes back, and the config goes back to `before` unless another
    /// writer changed it since (then the detail says the patch's fields
    /// stay written). Without the put-back the other fields of the patch
    /// would stay written while the answer is a refusal, silently.
    ///
    /// A put-back does not undo what the patch did outside the config and
    /// these files: the access requests a switch of
    /// `web.access_requests` denied stay denied, and the icon file an
    /// entry write put down stays.
    pub(super) fn apply(&self, ctx: &Ctx, undo: Option<Undo>) -> Result<()> {
        let Some(undo) = undo else {
            return Ok(());
        };
        // One hold of the lock for the menu write, login start and their
        // put-backs; `unit::sync` takes its own.
        let mut held = None;
        let mut menu_written = false;
        let done = (|| {
            if self.menu_entry.is_some() || self.login_start.is_some() {
                held = Some(setup::files_lock(ctx)?);
            }
            if let Some(on) = self.menu_entry {
                menu_written = true;
                desktop::menu_entry(ctx, on).map_err(|e| {
                    Error::new(
                        Code::UnitFailed,
                        format!("the menu entry could not be changed: {}", e.detail),
                    )
                })?;
            }
            match (self.login_start, self.lan) {
                (Some(mode), _) => desktop::autostart(ctx, mode),
                (None, Some(_)) => {
                    held = None;
                    unit::sync(ctx).map(|_| ())
                }
                (None, None) => Ok(()),
            }
        })();
        let Err(failed) = done else {
            return Ok(());
        };
        let mut detail = failed.detail;
        if let Some(menu) = undo.menu.filter(|_| menu_written)
            && let Err(back) = held
                .take()
                .map_or_else(|| setup::files_lock(ctx), Ok)
                .and_then(|_lock| menu.put_back())
        {
            detail = format!(
                "{detail}; the menu entry could not be put back ({})",
                back.detail
            );
        }
        drop(held);
        if let Err(back) = put_back(ctx, &undo.before, &undo.after) {
            detail = format!("{detail}; {}", back.detail);
        }
        Err(Error::new(Code::UnitFailed, detail))
    }
}

/// What a put-back of a patch's local fields needs: the config before and
/// after the patch, and the menu entry's file when the patch names it.
pub(super) struct Undo {
    before: Config,
    after: Config,
    menu: Option<MenuFile>,
}

impl Undo {
    /// With the config as the patch left it, which the put-back finds
    /// unless another writer came in between.
    pub(super) fn patched(mut self, cfg: &Config) -> Undo {
        self.after = cfg.clone();
        self
    }
}

/// The menu entry's file as it was: its bytes, None when absent.
struct MenuFile {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl MenuFile {
    fn read(ctx: &Ctx) -> Result<MenuFile> {
        let path = desktop::menu_path(&ctx.paths).ok_or_else(|| {
            Error::new(Code::Internal, "the XDG folders of this run have no parent")
        })?;
        let bytes = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(Error::io("read", &path, &e)),
        };
        Ok(MenuFile { path, bytes })
    }

    fn put_back(self) -> Result<()> {
        match self.bytes {
            Some(bytes) => fsx::write_atomic(&self.path, &bytes),
            None => match fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(Error::io("remove", &self.path, &e)),
            },
        }
    }
}

/// The config back to `before`, when it still holds what the patch wrote
/// (`after`). Content equal to the file is not written again, so a config
/// written by an update before comes back byte for byte.
fn put_back(ctx: &Ctx, before: &Config, after: &Config) -> Result<()> {
    let changed = config::update(ctx, |cfg| {
        if cfg != after {
            return Ok(true);
        }
        *cfg = before.clone();
        Ok(false)
    })
    .map_err(|e| {
        Error::new(
            e.code,
            format!(
                "the config could not be put back, the patch's fields stay written ({})",
                e.detail
            ),
        )
    })?;
    if changed {
        return Err(Error::new(
            Code::UnitFailed,
            "the config changed since the patch, its fields stay written",
        ));
    }
    Ok(())
}

/// Login start, the menu entry and the AppImage state as they are on the
/// disk now, into `app`.
pub(super) fn fill(ctx: &Ctx, app: &mut AppSettings) -> Result<()> {
    app.login_start = desktop::login_start(ctx)?;
    app.menu_entry = desktop::menu_entry_on(ctx);
    app.appimage = desktop::appimage_state(ctx);
    Ok(())
}

/// What the start of `settings.appimage_place` refuses before a job runs:
/// `Code::LocalOnly` for a device, else what [`desktop::movable`] says.
pub fn appimage_check(ctx: &Ctx, caller: Caller) -> Result<()> {
    if matches!(caller, Caller::Device(_)) {
        return Err(local_only_appimage());
    }
    desktop::movable(ctx).map(|_| ())
}

fn local_only_appimage() -> Error {
    Error::new(Code::LocalOnly, "only a local caller places the AppImage")
}

/// The job body of `settings.appimage_place`: moves the AppImage into
/// `~/Applications` and repoints unit, autostart and menu
/// (`desktop::move_appimage`). `Code::LocalOnly` for a device; the job's
/// codes are `not_found`, `nothing_to_fix`, `target_exists` and
/// `move_failed`, each meaning nothing changed. Once the file is in place
/// the answer is a success whose `left` names what was not finished.
pub fn appimage_place(
    ctx: &Ctx,
    caller: Caller,
    _progress: &dyn Progress,
) -> Result<AppImagePlaced> {
    if matches!(caller, Caller::Device(_)) {
        return Err(local_only_appimage());
    }
    desktop::move_appimage(ctx)
}
