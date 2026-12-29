//! The assistant's steps without the screens (F-CLT-03): place the client
//! in the data folder (off SteamOS with a menu entry) and create the Steam
//! shortcut. The host step is the sign-in page.
//!
//! Steam rewrites `shortcuts.vdf` from memory on exit, so the shortcut is
//! written only after Steam closed ([`create_shortcut`]), with the user's
//! consent to close it, never for a client Steam started: that would close
//! the Steam it runs under.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::run::{Cmd, Outcome, Runner};

use crate::steaminput::{self, Layout};
use crate::update::{CURRENT, MARKER};
use crate::{launchsh, shortcut};

pub const MENU_ENTRY: &str = "podstage-client.desktop";
/// The menu entry's icon in the data folder: the AppImage's own files are
/// gone once it exits.
pub const ICON: &str = "icon.png";
/// How long Steam gets to close after the consent.
pub const STEAM_WAIT: Duration = Duration::from_secs(60);
/// Adds a shortcut through a running Steam, without art or layout.
pub const ADD_TOOL: &str = "steamos-add-to-steam";
const ADD_TIMEOUT: Duration = Duration::from_secs(60);

/// `path` holds `bytes` with `mode`, through a temp file beside it and a
/// rename: `path` may be the running client, which cannot be written
/// (ETXTBSY) but can be replaced, and a reader never sees half a file.
/// False when it held these bytes already (its mode is set then).
pub fn install_bytes(path: &Path, bytes: &[u8], mode: u32) -> io::Result<bool> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        return Ok(false);
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = (|| {
        let _ = fs::remove_file(&tmp);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.map(|()| true)
}

/// What [`place`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub launcher: PathBuf,
    /// The menu entry, off SteamOS.
    pub menu_entry: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceError {
    /// The client was not started from an AppImage: nothing to place.
    NotAppImage,
    Io(String),
}

impl std::fmt::Display for PlaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaceError::NotAppImage => f.write_str("not started from an AppImage"),
            PlaceError::Io(e) => f.write_str(e),
        }
    }
}

/// Copies the running AppImage to `data`/`podstage.AppImage` and writes
/// `launch.sh` beside it; with `applications` (off SteamOS) also the menu
/// entry there. Nothing is copied that is in place already. A new client
/// drops the update marker: `launch.sh` would roll it back otherwise.
pub fn place(
    appimage: Option<&Path>,
    data: &Path,
    applications: Option<&Path>,
) -> Result<Placed, PlaceError> {
    let src = appimage
        .filter(|p| p.is_file())
        .ok_or(PlaceError::NotAppImage)?;
    let io = |what: &Path| {
        let what = what.display().to_string();
        move |e: io::Error| PlaceError::Io(format!("{what}: {e}"))
    };
    fs::create_dir_all(data).map_err(io(data))?;
    let current = data.join(CURRENT);
    if install_file(src, &current).map_err(io(&current))? {
        let _ = fs::remove_file(data.join(MARKER));
    }
    launchsh::write(data).map_err(io(&data.join(launchsh::NAME)))?;
    let launcher = data.join(launchsh::NAME);
    let menu_entry = match applications {
        Some(dir) => Some(write_menu_entry(&launcher, data, dir).map_err(io(dir))?),
        None => None,
    };
    Ok(Placed {
        launcher,
        menu_entry,
    })
}

/// Whether [`place`] ran before: client and `launch.sh` exist.
pub fn placed(data: &Path) -> bool {
    data.join(CURRENT).is_file() && data.join(launchsh::NAME).is_file()
}

/// `dst` holds the bytes of `src`, mode 0755, through a temp file and a
/// rename. False when it did already. Streams: an AppImage is large.
fn install_file(src: &Path, dst: &Path) -> io::Result<bool> {
    let same = fs::metadata(src)
        .ok()
        .zip(fs::metadata(dst).ok())
        .is_some_and(|(a, b)| {
            use std::os::unix::fs::MetadataExt;
            (a.dev(), a.ino()) == (b.dev(), b.ino())
        });
    if same || same_bytes(src, dst)? {
        fs::set_permissions(dst, fs::Permissions::from_mode(0o755))?;
        return Ok(false);
    }
    let dir = dst.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".{CURRENT}.place.{}", std::process::id()));
    let copied = fs::copy(src, &tmp)
        .and_then(|_| fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)))
        .and_then(|()| fs::File::open(&tmp)?.sync_all())
        .and_then(|()| fs::rename(&tmp, dst));
    if copied.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    copied.map(|()| true)
}

fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    use std::io::Read;
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else {
        return Ok(false);
    };
    if ma.len() != mb.len() {
        return Ok(false);
    }
    let (mut fa, mut fb) = (fs::File::open(a)?, fs::File::open(b)?);
    let (mut ba, mut bb) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = fa.read(&mut ba)?;
        if n == 0 {
            return Ok(true);
        }
        fb.read_exact(bb.get_mut(..n).unwrap_or_default())?;
        if ba.get(..n) != bb.get(..n) {
            return Ok(false);
        }
    }
}

/// `path` as a quoted `Exec` argument of the desktop entry specification:
/// the quoting's escapes, then the string escape of the value, then `%%`
/// for field codes.
fn exec_arg(path: &Path) -> String {
    let quoted: String = path
        .display()
        .to_string()
        .chars()
        .flat_map(|c| match c {
            '"' | '`' | '$' | '\\' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    format!("\"{}\"", quoted.replace('\\', "\\\\").replace('%', "%%"))
}

/// The menu entry in `applications` that starts `launcher` (`launch.sh`:
/// updates and rollback apply), its icon copied into `data`.
pub fn write_menu_entry(launcher: &Path, data: &Path, applications: &Path) -> io::Result<PathBuf> {
    let icon = data.join(ICON);
    install_bytes(&icon, shortcut::ICON, 0o644)?;
    let text = [
        "[Desktop Entry]".to_owned(),
        "Type=Application".to_owned(),
        "Name=podstage client".to_owned(),
        "Comment=Start podstage sandboxes and stream them".to_owned(),
        format!("Exec={}", exec_arg(launcher)),
        format!("Icon={}", icon.display()),
        "Terminal=false".to_owned(),
        "Categories=Game;".to_owned(),
    ]
    .join("\n")
        + "\n";
    fs::create_dir_all(applications)?;
    let path = applications.join(MENU_ENTRY);
    install_bytes(&path, text.as_bytes(), 0o644)?;
    Ok(path)
}

/// Whether a Steam client process runs. No answer (no `pgrep`) counts as
/// running: a write under a running Steam is lost without a trace.
pub fn steam_running(runner: &dyn Runner) -> bool {
    let cmd = Cmd::new("pgrep").args(["-x", "steam"]);
    !matches!(runner.run(&cmd), Outcome::Ran { status: 1, .. })
}

/// Asks Steam to exit and waits up to `wait`, looking every `pause`. True
/// once it is gone.
pub fn shutdown_steam(runner: &dyn Runner, wait: Duration, pause: Duration) -> bool {
    if !steam_running(runner) {
        return true;
    }
    let end = Instant::now() + wait;
    let ask = Cmd::new("steam")
        .arg("-shutdown")
        .timeout(wait.max(Duration::from_secs(1)));
    let _ = runner.run(&ask);
    while steam_running(runner) {
        if Instant::now() >= end {
            return false;
        }
        thread::sleep(pause);
    }
    true
}

/// How the shortcut step went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shortcut {
    /// Account folder and what [`shortcut::write`] came to, then the layout
    /// file and what [`steaminput::write`] came to, for each account whose
    /// shortcut was written. Empty: no Steam account found.
    Written {
        shortcuts: Vec<(PathBuf, Result<shortcut::Written, String>)>,
        layouts: Vec<(PathBuf, Result<Layout, String>)>,
    },
    /// Steam did not close: `steamos-add-to-steam` added `launch.sh`
    /// through it, without art or layout; its output.
    Fallback(String),
    /// Steam runs and closing it was not allowed: nothing written.
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutError {
    /// Only the Steam flatpak is installed: its sandbox cannot run
    /// `launch.sh`.
    SteamFlatpak,
    /// Steam did not close within the wait and the fallback tool is
    /// missing or failed.
    SteamRunning(String),
}

/// What [`create_shortcut`] works with.
pub struct ShortcutJob<'a> {
    pub runner: &'a dyn Runner,
    /// Where the Steam installs are looked for.
    pub home: &'a Path,
    /// The placed `launch.sh`.
    pub launcher: &'a Path,
    /// Started through Steam (`launch.sh` or Gaming Mode): Steam is never
    /// closed then.
    pub by_steam: bool,
    pub wait: Duration,
    pub pause: Duration,
}

/// Writes the shortcut and its layout for every account of every native
/// Steam install. While Steam runs `ask_close` decides; no (and any start
/// through Steam, asked or not) writes nothing. Steam still running after
/// the wait: `steamos-add-to-steam` adds `launch.sh` through it.
pub fn create_shortcut(
    job: &ShortcutJob<'_>,
    ask_close: &mut dyn FnMut() -> bool,
) -> Result<Shortcut, ShortcutError> {
    let runner = job.runner;
    let roots = shortcut::steam_roots(job.home);
    if roots.is_empty() && shortcut::flatpak_steam(job.home) {
        return Err(ShortcutError::SteamFlatpak);
    }
    if steam_running(runner) {
        if job.by_steam || !ask_close() {
            return Ok(Shortcut::Declined);
        }
        if !shutdown_steam(runner, job.wait, job.pause) {
            let wait = job.wait.as_secs();
            let add = Cmd::new(ADD_TOOL).arg(job.launcher).timeout(ADD_TIMEOUT);
            return match runner.run(&add) {
                Outcome::Ran {
                    status: 0,
                    out,
                    err,
                    ..
                } => Ok(Shortcut::Fallback(format!("{out}{err}").trim().to_owned())),
                Outcome::Ran { status, err, .. } => Err(ShortcutError::SteamRunning(format!(
                    "Steam did not close within {wait} s; {ADD_TOOL} exited {status}: {}",
                    err.trim()
                ))),
                Outcome::NotFound | Outcome::NoAnswer => Err(ShortcutError::SteamRunning(format!(
                    "Steam did not close within {wait} s"
                ))),
            };
        }
    }
    let mut shortcuts = Vec::new();
    let mut layouts = Vec::new();
    for root in &roots {
        for account in shortcut::account_dirs(root) {
            let written = shortcut::write(runner, &account, job.launcher);
            if written.is_ok() {
                let id = account
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                let layout = steaminput::write(runner, root, id, shortcut::NAME);
                layouts.push((steaminput::configset(root, id), layout));
            }
            shortcuts.push((account, written));
        }
    }
    Ok(Shortcut::Written { shortcuts, layouts })
}

/// Whether a Steam the client can start again is installed.
pub fn steam_present(home: &Path) -> bool {
    !shortcut::steam_roots(home).is_empty()
}

/// Starts Steam detached: it outlives the client.
pub fn start_steam(runner: &dyn Runner) {
    if let Err(e) = runner.spawn_detached(&Cmd::new("steam")) {
        log::warn!("Steam did not start: {}", e.detail);
    }
}
