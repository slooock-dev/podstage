//! Setup and uninstall: what puts this install's footprint on the host and
//! takes it off again. The udev rule and the modules file (`udev`), the
//! fixes behind the doctor's fix ids (`fix`), the user unit (`unit`), the
//! menu and autostart entries and the AppImage's place (`desktop`), the
//! uninstall (`uninstall`), NVIDIA's graphics part for a host without it
//! (`nvidia`), the releases and their checksum (`release`), the update
//! check (`update`), the update by button (`selfupdate`) and opening the web
//! UI in the browser (`browser`).
//!
//! A root part is one shell line of fixed text over files staged below
//! `data_dir/setup` (`shell`). Only `elevate` runs one, through `pkexec`,
//! for a local caller of the service; a device shows the line to copy, the
//! CLI prints it. Every program a function starts goes through `ctx.run`.
//!
//! "This install" is [`Install`]: the file that starts this program. Units
//! and entries name it; an entry or a unit naming another existing file is
//! another podstage install's, not a broken one.

mod appimage;
pub mod browser;
pub mod clientpkg;
pub mod desktop;
pub mod elevate;
pub mod fix;
pub mod nvidia;
mod pending;
mod record;
pub mod release;
pub mod selfupdate;
pub mod shell;
mod steps;
pub mod udev;
pub mod uninstall;
pub mod unit;
pub mod update;

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::locks;
use crate::paths::Paths;
use crate::run::{Cmd, Ctx, Outcome};

/// The argument of an autostart entry of 0.10 that starts the tray only.
/// A rewrite keeps it: dropping it would turn a tray login into an open
/// browser window (`open`), silently.
pub const TRAY_ARG: &str = "--tray";

/// What a user manager call may take.
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(30);

/// The file that starts this program: the AppImage when it runs from one
/// (its mount is gone after the exit), else its executable. After a done
/// move of the AppImage it is the placed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    launcher: Option<PathBuf>,
}

/// What a launcher named in a unit or an entry is, against this install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starts {
    /// The file this install starts from.
    This,
    /// An existing file that is not this install's: another podstage.
    Other,
    /// An absolute path to nothing: it starts nothing, silently.
    Gone,
    /// A bare name (looked up on the search path), a file that cannot be
    /// looked at, or this install's own file is not known.
    Unsure,
}

impl Install {
    /// The install of this run: the AppImage it runs from, where a
    /// recorded move put it (`appimage::current`), else its executable.
    pub fn of(paths: &Paths) -> Install {
        Install {
            launcher: appimage::current(paths).or_else(|| paths.exe.clone()),
        }
    }

    /// An install that starts from `launcher` (the AppImage at its new
    /// place).
    pub fn at(launcher: PathBuf) -> Install {
        Install {
            launcher: Some(launcher),
        }
    }

    /// The launcher, when it is known and exists. `Code::NotFound`
    /// otherwise: a unit or an entry naming it would start nothing.
    pub fn launcher(&self) -> Result<&Path> {
        let path = self.launcher.as_deref().ok_or_else(|| {
            Error::new(
                Code::NotFound,
                "the file this program runs from is not known",
            )
        })?;
        if path.is_file() {
            Ok(path)
        } else {
            Err(Error::new(
                Code::NotFound,
                format!("{} does not exist", path.display()),
            ))
        }
    }

    /// Whether `named` (the first word of an `ExecStart=` or `Exec=`)
    /// starts this install: the same path, or the same file by device and
    /// inode (another spelling of it).
    pub fn starts(&self, named: &Path) -> Starts {
        if !named.is_absolute() {
            return Starts::Unsure;
        }
        let there = match std::fs::metadata(named) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Starts::Gone,
            Err(_) => return Starts::Unsure,
        };
        let Some(own) = self.launcher.as_deref() else {
            return Starts::Unsure;
        };
        if own == named {
            return Starts::This;
        }
        match std::fs::metadata(own) {
            Ok(meta) if meta.dev() == there.dev() && meta.ino() == there.ino() => Starts::This,
            Ok(_) => Starts::Other,
            Err(_) => Starts::Unsure,
        }
    }
}

/// What a start of this copy (`podstage open`, the AppImage without
/// arguments, `--tray`) does before it asks for the service: the unit and
/// the entries of a gone launcher are taken over, those of this install
/// with an older text rewritten, those of another copy that exists left
/// as they are (`unit::take_over`, `desktop::take_over`). The unit goes
/// first: an autostart entry is retired into its tray mark only once it
/// is this run's. Returns the files written or removed. Each failure is a
/// log line and the start goes on: a unit that starts nothing fails the
/// start the way it did before. All of it runs under [`files_lock`].
pub fn take_over(ctx: &Ctx) -> Vec<PathBuf> {
    let _lock = match files_lock(ctx) {
        Ok(lock) => lock,
        Err(e) => {
            log::warn!("the unit and the entries are not taken over: {e}");
            return Vec::new();
        }
    };
    let mut changed = Vec::new();
    match unit::take_over(ctx) {
        Ok(true) => {
            log::info!("{} taken over by this copy", ctx.paths.unit_name());
            changed.extend(unit::path(&ctx.paths).ok());
        }
        Ok(false) => {}
        Err(e) => log::warn!("{} is not taken over: {e}", ctx.paths.unit_name()),
    }
    match desktop::take_over(ctx) {
        Ok(entries) => {
            for path in &entries {
                log::info!("{} taken over by this copy", path.display());
            }
            changed.extend(entries);
        }
        Err(e) => log::warn!("the menu and autostart entries are not taken over: {e}"),
    }
    changed
}

/// How long [`files_lock`] is waited for. A takeover or a sync holds it for
/// a few `systemctl` calls; the uninstall holds it through the session
/// stops, the image removal and the sandbox removal, and a takeover, a
/// setup step or a settings patch beside it gives up after this wait.
const FILES_WAIT: Duration = Duration::from_secs(30);

/// The lock of the unit and the desktop entries, `data/runtime/
/// setup-files.lock`. Its holders read, decide and write under it: a
/// start's takeover ([`take_over`]), `unit::sync`, [`install_unit`],
/// [`refresh_entries`], `desktop::refresh_marks`, a settings patch of login
/// start or the menu entry, the AppImage move and the uninstall. Without it two copies that start at
/// once both read a gone launcher's unit as theirs and the second rewrites
/// the first's, and a failed switch puts the gone unit back over the
/// other's, silently. Outside the lock order (`locks::file_lock`) and not
/// reentrant: it is taken by the operation, never by `unit::install`,
/// `desktop::refresh`, `desktop::autostart` or `desktop::menu_entry`,
/// which run under it.
pub(crate) fn files_lock(ctx: &Ctx) -> Result<locks::FileGuard> {
    let path = ctx.paths.data_dir.join("runtime/setup-files.lock");
    locks::file_lock(&path, FILES_WAIT)
}

/// Writes the unit for this install under [`files_lock`]
/// (`unit::install`): the entry point of a caller that holds no lock.
pub fn install_unit(ctx: &Ctx) -> Result<bool> {
    let _lock = files_lock(ctx)?;
    unit::install(ctx)
}

/// Retires the autostart entry and rewrites the menu entry of `install`
/// under [`files_lock`] (`desktop::refresh`): the entry point of a caller
/// that holds no lock.
pub fn refresh_entries(ctx: &Ctx, install: &Install) -> Result<Vec<PathBuf>> {
    let _lock = files_lock(ctx)?;
    desktop::refresh(ctx, install)
}

/// `path` as text a unit, a desktop entry or a shell line can carry
/// without quoting rules of its own: absolute, UTF-8, and none of the
/// characters that are specifiers, escapes or word ends there (`"`, `\`,
/// `` ` ``, `$`, `%`, `'`, control characters). `Code::Invalid` otherwise:
/// a written file would start another path than meant, silently.
pub(crate) fn plain_path(path: &Path) -> Result<&str> {
    let text = path.to_str().filter(|t| {
        path.is_absolute()
            && !t
                .chars()
                .any(|c| c.is_control() || matches!(c, '"' | '\\' | '`' | '$' | '%' | '\''))
    });
    text.ok_or_else(|| {
        invalid(
            "path",
            format!(
                "{} holds a character a unit or a desktop entry cannot carry",
                path.display()
            ),
        )
    })
}

/// `list` as owned words, the argv of one step.
pub(crate) fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| (*w).to_owned()).collect()
}

/// `Code::Invalid` with one field.
pub(crate) fn invalid(field: &str, why: impl Into<String>) -> Error {
    let why = why.into();
    let mut fields = Map::new();
    fields.insert(field.to_owned(), Value::String(why.clone()));
    Error::new(Code::Invalid, why).with("fields", Value::Object(fields))
}

/// The environment a process of this install needs beside the one the
/// user manager gives it: the instance, and each XDG folder this run uses
/// that is not the default the manager's process would derive. Without it
/// a service started for an instance would read the default install's
/// config and data, silently.
pub(crate) fn service_env(paths: &Paths) -> Vec<(&'static str, String)> {
    let mut env = Vec::new();
    if !paths.instance.is_empty() {
        env.push(("PODSTAGE_INSTANCE", paths.instance.clone()));
    }
    let home = paths.home.as_deref();
    let differs = |base: Option<&Path>, default: &str| match (base, home) {
        (Some(base), Some(home)) => base != home.join(default),
        (Some(_), None) => true,
        (None, _) => false,
    };
    let config_home = paths.config_dir.parent();
    if differs(config_home, ".config")
        && let Some(dir) = config_home
    {
        env.push(("XDG_CONFIG_HOME", dir.to_string_lossy().into_owned()));
    }
    let data_home = paths.data_dir.parent();
    if differs(data_home, ".local/share")
        && let Some(dir) = data_home
    {
        env.push(("XDG_DATA_HOME", dir.to_string_lossy().into_owned()));
    }
    let uid = rustix::process::getuid().as_raw();
    if let Some(rt) = &paths.runtime_dir
        && *rt != Path::new("/run/user").join(uid.to_string())
    {
        env.push(("XDG_RUNTIME_DIR", rt.to_string_lossy().into_owned()));
    }
    env
}

/// `systemctl --user <args>` with its outcome: `Ok` on exit 0, else the
/// error the caller names. A user manager that does not answer is no
/// success.
pub(crate) fn systemctl(ctx: &Ctx, args: &[&str]) -> std::result::Result<(), String> {
    systemctl_within(ctx, args, SYSTEMCTL_TIMEOUT)
}

/// [`systemctl`] for a call that may take longer: a stop waits for the
/// unit's last process.
pub(crate) fn systemctl_within(
    ctx: &Ctx,
    args: &[&str],
    timeout: Duration,
) -> std::result::Result<(), String> {
    let cmd = Cmd::new("systemctl")
        .arg("--user")
        .args(args)
        .timeout(timeout);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(()),
        Outcome::Ran {
            status, out, err, ..
        } => Err(format!(
            "{} failed (exit {status}): {}",
            cmd.display(),
            format!("{out}{err}").trim()
        )),
        Outcome::NoAnswer => Err(format!("{} gave no answer", cmd.display())),
        Outcome::NotFound => Err("systemctl is not installed".to_owned()),
    }
}
