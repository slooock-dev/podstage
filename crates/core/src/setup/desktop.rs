//! The menu and autostart entries of this install, their icons, and login start.
//!
//! Both entries are plain `.desktop` files under this instance's name that
//! run `"<launcher>" open` (the service on demand, then the web UI as a local
//! session): autostart in `$XDG_CONFIG_HOME/autostart`, the menu entry in
//! `$XDG_DATA_HOME/applications`, the icon and the tray's monochrome mark
//! in the hicolor theme below `$XDG_DATA_HOME/icons`. An instance's
//! entries start the launcher through `env PODSTAGE_INSTANCE=<name>`.
//!
//! Login start has two modes: `off`, and `tray`, the user unit enabled (the
//! service shows the tray), no entry. This program writes no autostart entry
//! of its own. An autostart entry of this install that exists (0.10 wrote
//! a plain one for its window and one ending in `--tray`, an older refresh
//! one running `open`) reads as `tray`, but none of its forms starts the
//! tray: the CLI refuses a bare launcher and `--tray`, and `open` opens a
//! browser at login. [`retire_autostart`] turns it into the unit's tray
//! mark; the desktop refresh and the unit's install run it, and the doctor
//! asks for the refresh while such an entry exists. [`repoint`] still
//! points one at a moved AppImage until then.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::{LoginStart, UninstallWhy};

use super::{Install, Starts, TRAY_ARG, plain_path, unit};
use crate::error::{Error, Result};
use crate::fsx;
use crate::paths::Paths;
use crate::run::{Cmd, Ctx};

pub(crate) use super::appimage::log_unreadable_move;
pub use super::appimage::{appimage_state, applications_dir, movable, move_appimage};

/// The icon of the entries, written where `Icon=` finds it.
const ICON: &[u8] = include_bytes!("../../../../packaging/podstage.svg");
/// The tray's mark, which the panel loads by name and recolours.
const SYMBOLIC: &[u8] = include_bytes!("../../../../packaging/podstage-symbolic.svg");
/// The mark cut back around the tray's state badge.
const BADGED: &[u8] = include_bytes!("../../../../packaging/podstage-badged-symbolic.svg");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Autostart,
    Menu,
}

/// `$XDG_CONFIG_HOME/autostart/<entry>`.
pub fn autostart_path(paths: &Paths) -> Option<PathBuf> {
    Some(
        paths
            .config_dir
            .parent()?
            .join("autostart")
            .join(paths.desktop_entry_name()),
    )
}

/// `$XDG_DATA_HOME/applications/<entry>`.
pub fn menu_path(paths: &Paths) -> Option<PathBuf> {
    Some(menu_dir(paths)?.join(paths.desktop_entry_name()))
}

fn menu_dir(paths: &Paths) -> Option<PathBuf> {
    Some(paths.data_dir.parent()?.join("applications"))
}

/// `$XDG_DATA_HOME/icons/hicolor/scalable/apps/<icon>.svg`.
pub fn icon_path(paths: &Paths) -> Option<PathBuf> {
    Some(
        paths
            .data_dir
            .parent()?
            .join("icons/hicolor/scalable/apps")
            .join(format!("{}.svg", paths.icon_name())),
    )
}

/// `$XDG_DATA_HOME/icons/hicolor/symbolic/apps/<icon>-symbolic.svg`.
pub fn symbolic_icon_path(paths: &Paths) -> Option<PathBuf> {
    mark_path(paths, &paths.symbolic_icon_name())
}

/// `$XDG_DATA_HOME/icons/hicolor/symbolic/apps/<icon>-badged-symbolic.svg`.
pub fn badged_icon_path(paths: &Paths) -> Option<PathBuf> {
    mark_path(paths, &paths.badged_icon_name())
}

fn mark_path(paths: &Paths, name: &str) -> Option<PathBuf> {
    Some(
        paths
            .data_dir
            .parent()?
            .join("icons/hicolor/symbolic/apps")
            .join(format!("{name}.svg")),
    )
}

/// The tray's marks with their content.
fn marks(paths: &Paths) -> [(Option<PathBuf>, &'static [u8]); 2] {
    [
        (symbolic_icon_path(paths), SYMBOLIC),
        (badged_icon_path(paths), BADGED),
    ]
}

fn no_folder() -> Error {
    Error::new(
        podstage_proto::Code::Internal,
        "the XDG folders of this run have no parent",
    )
}

/// The word after the launcher on every `Exec=` line this program writes.
pub const OPEN_ARG: &str = "open";

/// The entry text for `launcher`: `Exec=` runs `open`, or `--tray` for a
/// `tray` entry of 0.10 being rewritten. `Code::Invalid` for a launcher an
/// `Exec=` line cannot carry unquoted.
fn text(paths: &Paths, launcher: &Path, kind: Kind, tray: bool) -> Result<String> {
    let launcher = plain_path(launcher)?;
    let name = if paths.instance.is_empty() {
        "podstage".to_owned()
    } else {
        format!("podstage ({})", paths.instance)
    };
    let env = if paths.instance.is_empty() {
        String::new()
    } else {
        format!("env PODSTAGE_INSTANCE={} ", paths.instance)
    };
    let arg = if tray { TRAY_ARG } else { OPEN_ARG };
    let mut text = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment=podstage streaming host\n\
         Exec={env}\"{launcher}\" {arg}\nIcon={}\nTerminal=false\n",
        paths.icon_name()
    );
    match kind {
        Kind::Autostart => text.push_str("X-KDE-autostart-after=panel\n"),
        Kind::Menu => text.push_str("Categories=Game;Utility;\nKeywords=stream;moonlight;steam;\n"),
    }
    Ok(text)
}

/// The launcher an entry's `Exec=` starts: its first word after an `env`
/// with its assignments, quotes removed. None without an `Exec=` line.
pub fn entry_launcher(text: &str) -> Option<String> {
    let mut rest = text
        .lines()
        .find_map(|l| l.strip_prefix("Exec="))?
        .trim_start();
    if let Some(after) = rest.strip_prefix("env ") {
        rest = after.trim_start();
        while let Some((word, tail)) = rest.split_once(' ') {
            if word.contains('=') && !word.starts_with('"') {
                rest = tail.trim_start();
            } else {
                break;
            }
        }
    }
    unit::first_word(rest)
}

/// The entry's `Exec=` ends in `--tray`.
fn entry_tray(text: &str) -> bool {
    text.lines()
        .find_map(|l| l.strip_prefix("Exec="))
        .is_some_and(|l| l.trim_end().ends_with(&format!(" {TRAY_ARG}")))
}

/// The entry at `path` when it exists: its launcher and its tray flag.
fn entry(path: &Path) -> Result<Option<(Option<PathBuf>, bool)>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some((
            entry_launcher(&text).map(PathBuf::from),
            entry_tray(&text),
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io("read", path, &e)),
    }
}

/// Writes the entry `kind` for `launcher`, and the icons.
fn write(paths: &Paths, path: &Path, launcher: &Path, kind: Kind, tray: bool) -> Result<()> {
    let text = text(paths, launcher, kind, tray)?;
    let icon = icon_path(paths).ok_or_else(no_folder)?;
    fsx::write_if_changed(&icon, ICON)?;
    write_marks(paths)?;
    fsx::write_if_changed(path, text.as_bytes())?;
    Ok(())
}

/// This build's tray marks, beside a menu entry that is this install's to
/// change ([`changeable`]): a service start calls it, so a replaced install's
/// marks are there without `open`. Without one, a panel misses the themed
/// name of a new mark, silently. Reads and writes under
/// `setup::files_lock`: beside it, an uninstall's removed marks come back.
pub fn refresh_marks(ctx: &Ctx) -> Result<()> {
    let Some(path) = menu_path(&ctx.paths) else {
        return Ok(());
    };
    let _lock = super::files_lock(ctx)?;
    let named = entry(&path)?.and_then(|(named, _)| named);
    if !changeable(&Install::of(&ctx.paths), named.as_deref()) {
        return Ok(());
    }
    write_marks(&ctx.paths)
}

fn write_marks(paths: &Paths) -> Result<()> {
    for (mark, content) in marks(paths) {
        fsx::write_if_changed(&mark.ok_or_else(no_folder)?, content)?;
    }
    Ok(())
}

/// Tells desktops that cache the menu that it changed. Best effort: most
/// pick up the file without it, and a missing tool is no failure.
fn menu_changed(ctx: &Ctx) {
    let Some(dir) = menu_dir(&ctx.paths) else {
        return;
    };
    let cmd = Cmd::new("update-desktop-database")
        .arg(&dir)
        .timeout(Duration::from_secs(30));
    let outcome = ctx.run.run(&cmd);
    log::debug!("{}: {outcome:?}", cmd.display());
}

fn remove(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::io("remove", path, &e)),
    }
}

/// The login start of this install: `tray` when the unit carries the tray
/// mark or an autostart entry of this install exists, whatever its `Exec=`
/// runs after the launcher (0.10's `window` mode loads as `tray`: there is
/// no window to start), else `off`. An entry that starts another install
/// is none of this one's.
pub fn login_start(ctx: &Ctx) -> Result<LoginStart> {
    if unit::read(&ctx.paths)?.is_some_and(|u| u.tray) {
        return Ok(LoginStart::Tray);
    }
    let Some(path) = autostart_path(&ctx.paths) else {
        return Ok(LoginStart::Off);
    };
    let install = Install::of(&ctx.paths);
    Ok(match entry(&path)? {
        Some((Some(launcher), _)) if install.starts(&launcher) == Starts::This => LoginStart::Tray,
        _ => LoginStart::Off,
    })
}

/// The autostart entry exists and is this install's: it starts this
/// install or a launcher that is gone.
pub fn autostart_ours(ctx: &Ctx) -> Result<bool> {
    let Some(path) = autostart_path(&ctx.paths) else {
        return Ok(false);
    };
    let install = Install::of(&ctx.paths);
    Ok(entry(&path)?.is_some_and(|(named, _)| changeable(&install, named.as_deref())))
}

/// Retires an autostart entry of this install, whatever its `Exec=` runs:
/// login start becomes `tray` in the unit and the entry goes, together or
/// not at all ([`autostart`]). True when there was one. Left in place, the
/// entry opens a browser at login or fails there, silently either way.
pub fn retire_autostart(ctx: &Ctx) -> Result<bool> {
    if !autostart_ours(ctx)? {
        return Ok(false);
    }
    autostart(ctx, LoginStart::Tray)?;
    Ok(true)
}

/// Sets login start: both modes remove the autostart entry; the unit's
/// tray mark follows, and the unit is enabled or disabled as LAN access and
/// the mode ask (`unit::wanted`).
///
/// The entry and the unit change together or not at all: a failed unit
/// write (which puts the unit back itself) puts the entry back to what it
/// was, content and presence, and is `Code::UnitFailed`. Should that fail
/// too, the detail says that the entry and the unit disagree: login start
/// then reads from both and may not be what either change meant.
pub fn autostart(ctx: &Ctx, mode: LoginStart) -> Result<()> {
    let path = autostart_path(&ctx.paths).ok_or_else(no_folder)?;
    let install = Install::of(&ctx.paths);
    let launcher = install.launcher()?;
    let before = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::io("read", &path, &e)),
    };
    remove(&path)?;
    let Err(failed) = unit::write(ctx, launcher, mode == LoginStart::Tray) else {
        return Ok(());
    };
    let restored = match &before {
        Some(bytes) => fsx::write_atomic(&path, bytes),
        None => remove(&path).map(|_| ()),
    };
    let detail = match restored {
        Ok(()) => failed.detail,
        Err(e) => format!(
            "{}; the autostart entry could not be put back ({}), so it and the unit disagree",
            failed.detail, e.detail
        ),
    };
    Err(Error::new(Code::UnitFailed, detail))
}

/// The menu entry exists and starts this install.
pub fn menu_entry_on(ctx: &Ctx) -> bool {
    let Some(path) = menu_path(&ctx.paths) else {
        return false;
    };
    matches!(
        entry(&path),
        Ok(Some((Some(launcher), _))) if Install::of(&ctx.paths).starts(&launcher) == Starts::This
    )
}

/// Writes (`on`) or removes the menu entry.
pub fn menu_entry(ctx: &Ctx, on: bool) -> Result<()> {
    let path = menu_path(&ctx.paths).ok_or_else(no_folder)?;
    if on {
        let install = Install::of(&ctx.paths);
        write(&ctx.paths, &path, install.launcher()?, Kind::Menu, false)?;
    } else {
        remove(&path)?;
    }
    menu_changed(ctx);
    Ok(())
}

/// The launcher `named` of an entry may be rewritten or removed by
/// `install`: it starts `install`, or it is an absolute path to nothing.
/// An entry of another install, a bare name and an entry without `Exec=`
/// are not this install's to change.
fn changeable(install: &Install, named: Option<&Path>) -> bool {
    named.is_some_and(|n| matches!(install.starts(n), Starts::This | Starts::Gone))
}

/// Retires an autostart entry of this install ([`retire_autostart`]) and
/// rewrites the menu entry of `install` ([`menu_refresh`]). A menu entry
/// of another install, or whose launcher cannot be judged, stays as it
/// is; an autostart entry of another install too. Absent entries stay
/// absent. Returns the files removed or rewritten. The doctor's fix
/// `desktop.refresh`: it retires the autostart entry whoever's the unit
/// is, as setup writes the unit for this install anyway.
pub(crate) fn refresh(ctx: &Ctx, install: &Install) -> Result<Vec<PathBuf>> {
    let launcher = install.launcher()?;
    let mut rewritten = Vec::new();
    if retire_autostart(ctx)? {
        rewritten.extend(autostart_path(&ctx.paths));
    }
    rewritten.extend(menu_refresh(ctx, install, launcher)?);
    Ok(rewritten)
}

/// What a start of this copy does with the entries (`setup::take_over`).
/// Returns the files removed or rewritten.
///
/// | entry | starts | at the start |
/// |---|---|---|
/// | menu | this install, with a text this build does not write | rewritten |
/// | menu | a file that is gone | rewritten to start this install |
/// | autostart | this install or a file that is gone | retired into the unit's tray mark ([`retire_autostart`]) while an installed unit is this run's (`unit::ours`); else it stays |
/// | either | another copy that exists, a bare name, nothing (no `Exec=`) | stays |
/// | either | absent, or unreadable | stays (unreadable: refused) |
///
/// The retire waits for the unit: written while another copy's unit
/// stands, the tray mark would take that unit over, and with other
/// `Environment=` lines it would point the service at this run's folders.
/// Without a unit the entry stays: the retire would install one, and a
/// start installs none (setup does, with the folders it is asked for).
/// The entries lie below this run's XDG folders, so a run with other
/// folders reads other files and never reaches these.
pub fn take_over(ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let install = Install::of(&ctx.paths);
    let launcher = install.launcher()?;
    let mut rewritten = Vec::new();
    if autostart_ours(ctx)? && unit::ours(&ctx.paths)? {
        autostart(ctx, LoginStart::Tray)?;
        rewritten.extend(autostart_path(&ctx.paths));
    }
    rewritten.extend(menu_refresh(ctx, &install, launcher)?);
    Ok(rewritten)
}

/// Rewrites the menu entry to start `launcher` (`install`'s) with `open`,
/// `--tray` kept, when it starts a file that is gone or starts `install`
/// with a text this build does not write or without this build's tray marks
/// installed; tells the desktop. The path when it was rewritten. An absent
/// entry stays absent.
fn menu_refresh(ctx: &Ctx, install: &Install, launcher: &Path) -> Result<Option<PathBuf>> {
    let Some(path) = menu_path(&ctx.paths) else {
        return Ok(None);
    };
    let have = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io("read", &path, &e)),
    };
    let Some(named) = entry_launcher(&have).map(PathBuf::from) else {
        return Ok(None);
    };
    let tray = entry_tray(&have);
    let stale = match install.starts(&named) {
        Starts::Gone => true,
        Starts::This => {
            have != text(&ctx.paths, launcher, Kind::Menu, tray)?
                || marks(&ctx.paths).into_iter().any(|(path, content)| {
                    path.is_some_and(|p| fs::read(p).ok().as_deref() != Some(content))
                })
        }
        Starts::Other | Starts::Unsure => false,
    };
    if !stale {
        return Ok(None);
    }
    write(&ctx.paths, &path, launcher, Kind::Menu, tray)?;
    menu_changed(ctx);
    Ok(Some(path))
}

/// What an uninstall does with the entries and the icons: `remove` the
/// files of this install, `kept` the others with the reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Sweep {
    pub(crate) remove: Vec<PathBuf>,
    pub(crate) kept: Vec<(PathBuf, UninstallWhy)>,
}

/// Plans the uninstall's [`remove_files`]: an entry goes when it starts
/// this install or a file that is gone; one that starts another install,
/// or whose launcher cannot be judged (a bare name, no `Exec=`,
/// unreadable), stays. The icons go only when no entry stays: a kept
/// entry shows one, and the other install's tray names the mark.
pub(crate) fn sweep(paths: &Paths) -> Sweep {
    let install = Install::of(paths);
    let mut plan = Sweep::default();
    for path in [menu_path(paths), autostart_path(paths)]
        .into_iter()
        .flatten()
    {
        match entry(&path) {
            Ok(None) => {}
            Ok(Some((named, _))) if changeable(&install, named.as_deref()) => {
                plan.remove.push(path);
            }
            Ok(Some((Some(named), _))) if install.starts(&named) == Starts::Other => {
                plan.kept.push((path, UninstallWhy::OtherInstall));
            }
            Ok(Some(_)) | Err(_) => plan.kept.push((path, UninstallWhy::Unjudged)),
        }
    }
    let keep = !plan.kept.is_empty();
    for icon in [
        icon_path(paths),
        symbolic_icon_path(paths),
        badged_icon_path(paths),
    ]
    .into_iter()
    .flatten()
    .filter(|p| p.exists())
    {
        if keep {
            plan.kept.push((icon, UninstallWhy::ShowsKeptEntry));
        } else {
            plan.remove.push(icon);
        }
    }
    plan
}

/// Removes `files` (the `remove` list of a [`sweep`]), each tried: the
/// files that were there and went, and each that could not be removed
/// with the reason. The menu database is refreshed when the menu entry
/// went.
pub(crate) fn remove_files(ctx: &Ctx, files: &[PathBuf]) -> (Vec<PathBuf>, Vec<(PathBuf, Error)>) {
    let (mut went, mut failed) = (Vec::new(), Vec::new());
    for path in files {
        match remove(path) {
            Ok(true) => went.push(path.clone()),
            Ok(false) => {}
            Err(e) => failed.push((path.clone(), e)),
        }
    }
    if went
        .iter()
        .any(|p| Some(p) == menu_path(&ctx.paths).as_ref())
    {
        menu_changed(ctx);
    }
    (went, failed)
}

/// Points the entries that start `from` (the AppImage before its move),
/// this install or a file that is gone at `to`: `open`, or `--tray` kept;
/// an entry of another install stays. Returns per kind (autostart, menu)
/// whether the entry is done: false only for an entry of this install
/// that could not be rewritten.
pub(crate) fn repoint(ctx: &Ctx, from: &Path, to: &Path) -> (bool, bool) {
    let (before, now) = (Install::at(from.to_path_buf()), Install::of(&ctx.paths));
    let mut ok = (true, true);
    let entries = [
        (autostart_path(&ctx.paths), Kind::Autostart),
        (menu_path(&ctx.paths), Kind::Menu),
    ];
    for (path, kind) in entries {
        let Some(path) = path else { continue };
        let done = match entry(&path) {
            Ok(None) => true,
            Ok(Some((named, tray))) => {
                let ours = changeable(&now, named.as_deref())
                    || named.is_some_and(|n| before.starts(&n) == Starts::This);
                !ours || write(&ctx.paths, &path, to, kind, tray).is_ok()
            }
            Err(_) => false,
        };
        match kind {
            Kind::Autostart => ok.0 = done,
            Kind::Menu => ok.1 = done,
        }
    }
    if menu_path(&ctx.paths).is_some_and(|p| p.exists()) {
        menu_changed(ctx);
    }
    ok
}
