//! The user unit `~/.config/systemd/user/podstage[-<instance>].service`. It
//! is always installed, because a local session starts the service through it; it
//! is enabled, so that it starts at login, exactly while LAN access is on
//! or login start is `tray`, and starts on demand otherwise.
//!
//! The tray login start is kept in the unit itself, as the key
//! `X-Podstage-LoginStart=tray` (systemd ignores `X-` keys): with LAN access
//! switched off, the unit must stay enabled for it, and nothing else says
//! so. The enable carries `--now`, the disable does not: the caller may be
//! the service itself, and it starts on demand anyway.
//!
//! A unit is this run's to rewrite when it starts this install or a file
//! that is gone and its `Environment=` lines are this run's ([`outdated`]).
//! [`sync`] and a start of this copy ([`take_over`]) rewrite such a unit
//! when its text is not the one this build writes: a unit of a moved or
//! renamed AppImage is taken over, and a key a later build adds (such as
//! `KillMode=`) reaches every install, not only those that run setup
//! again. A variable a later build adds to the environment does not: its
//! line makes the `Environment=` lines differ, and only setup and
//! `unit.install` write those. A unit of another copy that exists, and one
//! whose `Environment=` lines name other folders, stays as it is.
//! [`sync`] restarts a unit that serves an older build of this install's
//! file (`served::restart_if_stale`): deferred while a job or a session
//! lock is held, and never when the caller is the service itself, which a
//! settings change through the API is. Nothing else here restarts it.
//!
//! A stop signals the main process only (`KillMode=mixed`) and then waits
//! for the unit's other processes to exit (`ExitType=cgroup`). An AppImage
//! runs `serve` from a FUSE mount whose server is a second process of the
//! unit: SIGTERM to every process unmounts the image while `serve` still
//! pages in its shutdown code, and `serve` dies with SIGBUS, its socket
//! left behind. A SIGKILL right after the main exit (`mixed` alone) cuts the
//! server's own unmount short and leaves a dead mount in `/tmp`. systemd
//! older than 250 ignores `ExitType=` with a warning and keeps the dead
//! mount, never the SIGBUS. `ExitType=cgroup` also keeps the unit active
//! while any process of it lives: a crash of `serve` during an image build
//! leaves the unit active without a service until the build ends, and a
//! stop then kills the build after the stop timeout.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::Code;

use super::{Install, Starts, plain_path, service_env, systemctl};
use crate::config;
use crate::error::{Error, Result};
use crate::fsx;
use crate::paths::Paths;
use crate::run::Ctx;
use crate::served::{self, Restart};

const TRAY_KEY: &str = "X-Podstage-LoginStart=tray";

/// Where the unit lies: `~/.config/systemd/user`, whatever the XDG folders
/// of this run are. A user manager that itself runs with
/// `XDG_CONFIG_HOME` set reads `$XDG_CONFIG_HOME/systemd/user` instead;
/// the enable then fails loudly (no such unit).
pub fn path(paths: &Paths) -> Result<PathBuf> {
    let home = paths.home.as_ref().ok_or_else(|| {
        Error::new(
            Code::Invalid,
            "no home directory, so no folder for the user unit",
        )
        .with("fields", serde_json::json!({"home": "not set"}))
    })?;
    Ok(home.join(".config/systemd/user").join(paths.unit_name()))
}

/// The unit that starts `launcher serve`, with the environment this run
/// needs (instance, XDG folders off their default) and the tray mark.
/// `Code::Invalid` for a launcher a unit cannot carry (relative, or with a
/// quote, a backslash, `$`, `%` or a control character).
pub fn text(paths: &Paths, launcher: &Path, tray: bool) -> Result<String> {
    let launcher = plain_path(launcher)?;
    let mut text = String::from(
        "[Unit]\nDescription=podstage service\nStartLimitIntervalSec=300\nStartLimitBurst=5\n",
    );
    if tray {
        text.push_str(TRAY_KEY);
        text.push('\n');
    }
    text.push_str("\n[Service]\n");
    for (key, value) in service_env(paths) {
        let pair = format!("{key}={value}");
        let line = plain_value(&pair)?;
        text.push_str(&format!("Environment=\"{line}\"\n"));
    }
    text.push_str(&format!(
        "ExecStart=\"{launcher}\" serve\nKillMode=mixed\nExitType=cgroup\nRestart=on-failure\nRestartSec=10\n\n[Install]\nWantedBy=default.target\n"
    ));
    Ok(text)
}

/// A value a quoted unit word can carry as it is.
fn plain_value(value: &str) -> Result<&str> {
    if value
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\' | '%' | '$'))
    {
        return Err(super::invalid(
            "environment",
            format!("{value} cannot stand in a unit"),
        ));
    }
    Ok(value)
}

/// What an installed unit says: the program its `ExecStart=` starts and
/// the tray mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFile {
    pub launcher: Option<PathBuf>,
    pub tray: bool,
}

/// The installed unit; None when there is none, and without a home (no
/// folder the user manager reads it from).
pub fn read(paths: &Paths) -> Result<Option<UnitFile>> {
    if paths.home.is_none() {
        return Ok(None);
    }
    let path = path(paths)?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io("read", &path, &e)),
    };
    let launcher = text
        .lines()
        .find_map(|l| l.strip_prefix("ExecStart="))
        .and_then(first_word)
        .map(PathBuf::from);
    let tray = text.lines().any(|l| l.trim() == TRAY_KEY);
    Ok(Some(UnitFile { launcher, tray }))
}

/// The first word of a command line, quotes removed.
pub(crate) fn first_word(line: &str) -> Option<String> {
    let line = line.trim_start();
    if let Some(quoted) = line.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => out.extend(chars.next()),
                c => out.push(c),
            }
        }
        return None;
    }
    line.split_whitespace().next().map(str::to_owned)
}

/// Whether the unit should be enabled: LAN access is on, or login start
/// is `tray`.
pub fn wanted(ctx: &Ctx) -> Result<bool> {
    let lan = config::load(ctx)?.web.lan == Some(true);
    Ok(lan || super::desktop::login_start(ctx)? == podstage_proto::api::LoginStart::Tray)
}

/// Writes the unit for this install, keeping its tray mark, and enables or
/// disables it as [`wanted`] says. Returns whether it is enabled. An
/// autostart entry of this install is retired into the tray mark first
/// (`desktop::retire_autostart`), which writes the unit itself. The caller
/// holds `setup::files_lock` ([`super::install_unit`]).
pub(crate) fn install(ctx: &Ctx) -> Result<bool> {
    if super::desktop::retire_autostart(ctx)? {
        return Ok(true);
    }
    let tray = read(&ctx.paths)?.is_some_and(|u| u.tray);
    let install = Install::of(&ctx.paths);
    write(ctx, install.launcher()?, tray)
}

/// Enables or disables the unit as [`wanted`] says, installing it first
/// when it is missing and rewriting it when it is [`outdated`] (a unit of
/// a gone launcher is taken over), then restarts it when it serves an
/// older build of this install's file ([`restart_stale`]). Returns whether
/// it is enabled. Runs under `setup::files_lock`.
pub fn sync(ctx: &Ctx) -> Result<bool> {
    let _lock = super::files_lock(ctx)?;
    let Some(unit) = read(&ctx.paths)? else {
        return install(ctx);
    };
    let want = match outdated(&ctx.paths)? {
        Some(launcher) => write(ctx, &launcher, unit.tray)?,
        None => {
            let want = wanted(ctx)?;
            switch(ctx, want).map_err(|e| Error::new(Code::UnitFailed, e))?;
            want
        }
    };
    restart_stale(ctx);
    Ok(want)
}

/// What a start of this copy does with the unit (`setup::take_over`):
/// the unit is written for this install when [`outdated`] names it, its
/// tray mark kept, and enabled or disabled as [`wanted`] says. True when
/// it was written. Nothing else: a missing unit stays missing (setup
/// installs it, and a start without one runs `serve` on its own), a
/// current one is not switched, and no restart is asked here.
pub fn take_over(ctx: &Ctx) -> Result<bool> {
    let Some(unit) = read(&ctx.paths)? else {
        return Ok(false);
    };
    let Some(launcher) = outdated(&ctx.paths)? else {
        return Ok(false);
    };
    write(ctx, &launcher, unit.tray)?;
    Ok(true)
}

/// The launcher to write when the installed unit is this run's to
/// rewrite ([`owned`]) and its text, `Environment=` lines aside, is not
/// what [`text`] writes for it with its tray mark: it starts this install
/// with an older text, or a file that is gone (a moved or renamed
/// AppImage, whose unit starts nothing). None without a unit, for a unit
/// of another existing copy, for one whose launcher cannot be judged (a
/// bare name, no `ExecStart=`) and while this install's own file is not
/// known: those are not rewritten here.
pub fn outdated(paths: &Paths) -> Result<Option<PathBuf>> {
    let Some(owned) = owned(paths)? else {
        return Ok(None);
    };
    let (_, have_rest) = environment(&owned.have);
    let (_, want_rest) = environment(&owned.want);
    Ok((have_rest != want_rest).then_some(owned.launcher))
}

/// Whether a unit is installed and this run's to rewrite ([`owned`]): it
/// starts this install or a file that is gone, with this run's
/// `Environment=` lines. False without a unit: a start installs none.
pub fn ours(paths: &Paths) -> Result<bool> {
    Ok(owned(paths)?.is_some())
}

/// An installed unit this run may rewrite, with its text and the text
/// this build writes for it.
struct Owned {
    launcher: PathBuf,
    have: String,
    want: String,
}

/// The installed unit when it starts this install (`Starts::This`) or a
/// file that is gone (`Starts::Gone`) and its `Environment=` lines equal
/// the ones [`text`] writes for this run.
///
/// The `Environment=` lines are the instance and the XDG folders of the
/// run that wrote the unit ([`super::service_env`]), not a part a build
/// fixes. Compared as text, a run with a scratch config would read the
/// installed unit as its own, and its rewrite would point the service at
/// the scratch folders, silently.
fn owned(paths: &Paths) -> Result<Option<Owned>> {
    let Some(UnitFile {
        launcher: Some(named),
        tray,
    }) = read(paths)?
    else {
        return Ok(None);
    };
    let install = Install::of(paths);
    let starts = install.starts(&named);
    if !matches!(starts, Starts::This | Starts::Gone) {
        return Ok(None);
    }
    let Ok(own) = install.launcher() else {
        return Ok(None);
    };
    // The unit keeps the path it names: `/home` may be a link to
    // `/var/home`, and the same file by its other path is no older text.
    let launcher = match starts {
        Starts::This => named.as_path(),
        _ => own,
    };
    let path = path(paths)?;
    let have = fs::read_to_string(&path).map_err(|e| Error::io("read", &path, &e))?;
    let want = text(paths, launcher, tray)?;
    if environment(&have).0 != environment(&want).0 {
        return Ok(None);
    }
    Ok(Some(Owned {
        launcher: launcher.to_path_buf(),
        have,
        want,
    }))
}

/// The `Environment=` lines of a unit text, and the rest.
fn environment(text: &str) -> (Vec<&str>, Vec<&str>) {
    text.split_inclusive('\n')
        .partition(|l| l.starts_with("Environment="))
}

/// `served::restart_if_stale` for this install's launcher. What it did is
/// logged, a failed restart included: the switch it follows is done, and
/// the next caller that finds the service asks again.
fn restart_stale(ctx: &Ctx) {
    let install = Install::of(&ctx.paths);
    let Ok(launcher) = install.launcher() else {
        return;
    };
    match served::restart_if_stale(ctx, launcher) {
        Ok(Restart::Restarted) => log::info!("the service ran an older build; restarted"),
        Ok(Restart::Deferred(why)) => log::info!("the service runs an older build: {why}"),
        Ok(Restart::Unknown(why)) => log::info!("whether the service is current: {why}"),
        Ok(Restart::Fresh) => {}
        Err(e) => log::warn!("the restart of the service failed: {e}"),
    }
}

/// The unit for `launcher` with the tray mark `tray`, then the switch. A
/// failure of the reload or of the switch puts the previous file back (or
/// removes the new one), reloads again and is `Code::UnitFailed`: a unit
/// file that the manager refused is no installed unit. The failed state of
/// a unit that existed is reset first, or the enable meets a start limit.
pub(crate) fn write(ctx: &Ctx, launcher: &Path, tray: bool) -> Result<bool> {
    let path = path(&ctx.paths)?;
    let text = text(&ctx.paths, launcher, tray)?;
    let previous = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::io("read", &path, &e)),
    };
    // The tray mark is part of the file: wanted() reads it from there.
    fsx::write_if_changed(&path, text.as_bytes())?;
    let unit = ctx.paths.unit_name();
    let switched = systemctl(ctx, &["daemon-reload"]).and_then(|()| {
        if previous.is_some()
            && let Err(e) = systemctl(ctx, &["reset-failed", &unit])
        {
            log::info!("{e}");
        }
        let want = wanted(ctx).map_err(|e| e.detail)?;
        switch(ctx, want).map(|()| want)
    });
    match switched {
        Ok(want) => Ok(want),
        Err(why) => {
            let restored = match &previous {
                Some(bytes) => fsx::write_atomic(&path, bytes),
                None => fs::remove_file(&path).map_err(|e| Error::io("remove", &path, &e)),
            };
            if let Err(e) = restored {
                log::error!("the unit could not be put back: {e}");
            }
            if let Err(e) = systemctl(ctx, &["daemon-reload"]) {
                log::warn!("{e}");
            }
            Err(Error::new(Code::UnitFailed, why))
        }
    }
}

/// Has the unit start `launcher` from its next start on, and nothing else:
/// one atomic rename, which is the whole of an update (`selfupdate`). The
/// unit stays enabled or disabled as it is, since the config that says so
/// may be another version's by now. A reload that fails is a log line: the
/// file counts at the next start of the user manager anyway. The caller
/// holds `setup::files_lock`.
pub(crate) fn point_at(ctx: &Ctx, launcher: &Path) -> Result<()> {
    let tray = read(&ctx.paths)?.is_some_and(|u| u.tray);
    let text = text(&ctx.paths, launcher, tray)?;
    fsx::write_if_changed(&path(&ctx.paths)?, text.as_bytes())?;
    if let Err(e) = systemctl(ctx, &["daemon-reload"]) {
        log::warn!("{e}");
    }
    Ok(())
}

/// Brings the unit's folder to the disk.
pub(crate) fn sync_folder(paths: &Paths) -> Result<()> {
    let path = path(paths)?;
    let folder = path.parent().unwrap_or(Path::new("/"));
    fsx::sync_folder(folder).map_err(|e| Error::io("sync", folder, &e))
}

fn switch(ctx: &Ctx, want: bool) -> std::result::Result<(), String> {
    let unit = ctx.paths.unit_name();
    if want {
        systemctl(ctx, &["enable", "--now", &unit])
    } else {
        systemctl(ctx, &["disable", &unit])
    }
}

/// Disables and stops the unit and removes its file. True when there was
/// one. The stop ends the service: the uninstall runs outside it. A
/// `disable --now` that fails is `Code::UnitFailed` and leaves the file:
/// the unit may still run.
pub(crate) fn remove(ctx: &Ctx) -> Result<bool> {
    let path = path(&ctx.paths)?;
    if !path.exists() {
        return Ok(false);
    }
    let unit = ctx.paths.unit_name();
    systemctl(ctx, &["disable", "--now", &unit]).map_err(|e| Error::new(Code::UnitFailed, e))?;
    fs::remove_file(&path).map_err(|e| Error::io("remove", &path, &e))?;
    if let Err(e) = systemctl(ctx, &["daemon-reload"]) {
        log::warn!("{e}");
    }
    Ok(true)
}
