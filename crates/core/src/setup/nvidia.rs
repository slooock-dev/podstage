//! Fetches NVIDIA's graphics part for a host whose driver came without it
//! ([`crate::podman::nvidia`] tells): the installer of exactly the version
//! of the running kernel module, from NVIDIA's own download server, once
//! the owner agreed. Nothing here runs on a host that has the part.
//!
//! The installer never runs on the host. It only unpacks itself, in a
//! container of the session image without network that sees one folder of
//! the data folder ([`argv::unpack`]). The files a session needs are moved
//! out unchanged with NVIDIA's licence beside them, the rest is deleted.
//! The new version takes its place in one rename and the older one goes
//! after it, so a fetch that fails leaves what was there.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;

use super::release::read_sum;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder};
use crate::locks::{self, FileGuard};
use crate::ops;
use crate::podman::nvidia::{self, Graphics, Lack, Stand, Version};
use crate::podman::{argv, image};
use crate::run::{Cmd, Ctx, Outcome, Progress};

/// Where NVIDIA offers its Linux drivers; the one server asked.
const DOWNLOADS: &str = "https://download.nvidia.com/XFree86/Linux-x86_64";
/// NVIDIA's licence of the driver, as the step names it.
pub const LICENCE_URL: &str = "https://www.nvidia.com/en-us/drivers/nvidia-license/linux/";

/// What must be free before a fetch: the installer (0.55 GB), what it
/// unpacks to (1.9 GB), and room for a larger version.
pub const SPACE: u64 = 3_200_000_000;
/// The longest installer taken; one of 2026 has 0.55 GB.
const INSTALLER_MAX: u64 = 2_000_000_000;
const SUM_MAX: u64 = 4096;
/// A whole installer over a slow line.
const DOWNLOAD_S: u64 = 7200;
/// The unpacking, about a minute on an SSD.
const UNPACK_S: u64 = 1800;

/// The folder one fetch works in, beside the versions.
const WORK: &str = ".work";
const INSTALLER: &str = "installer.run";
const UNPACKED: &str = "unpacked";
const PICKED: &str = "picked";

/// One library of the installer.
struct Lib {
    /// Its name before `.so.`.
    name: &'static str,
    /// The number of its soname, whose link the loader looks for; None for
    /// one whose soname is its file name.
    soname: Option<&'static str>,
    /// It has a 32-bit side.
    both: bool,
    /// An installer without it is not understood: nothing is taken then.
    needed: bool,
}

const fn lib(name: &'static str, soname: Option<&'static str>, both: bool, needed: bool) -> Lib {
    Lib {
        name,
        soname,
        both,
        needed,
    }
}

const LIBS: &[Lib] = &[
    lib("libGLX_nvidia", Some("0"), true, true),
    lib("libEGL_nvidia", Some("0"), true, true),
    lib("libGLESv1_CM_nvidia", Some("1"), true, false),
    lib("libGLESv2_nvidia", Some("2"), true, false),
    lib("libnvidia-glcore", None, true, true),
    lib("libnvidia-eglcore", None, true, true),
    lib("libnvidia-glsi", None, true, true),
    lib("libnvidia-tls", None, true, true),
    lib("libnvidia-glvkspirv", None, true, true),
    lib("libnvidia-gpucomp", None, true, false),
    lib("libnvidia-allocator", Some("1"), true, false),
    lib("libnvidia-rtcore", None, false, false),
    lib("libnvidia-present", None, false, false),
    lib("libnvidia-ngx", Some("1"), false, false),
    lib("libnvoptix", Some("1"), false, false),
    lib("libnvidia-egl-gbm", Some("1"), false, false),
    lib("libnvidia-egl-wayland", Some("1"), false, false),
    lib("libnvidia-egl-wayland2", Some("1"), false, false),
    lib("libnvidia-egl-xcb", Some("1"), false, false),
    lib("libnvidia-egl-xlib", Some("1"), false, false),
];

/// The manifests: file, folder below `/usr/share`, needed.
const MANIFESTS: [(&str, &str, bool); 7] = [
    ("nvidia_icd.json", "vulkan/icd.d", true),
    ("10_nvidia.json", "glvnd/egl_vendor.d", true),
    (
        "09_nvidia_wayland2.json",
        "egl/egl_external_platform.d",
        false,
    ),
    (
        "10_nvidia_wayland.json",
        "egl/egl_external_platform.d",
        false,
    ),
    ("15_nvidia_gbm.json", "egl/egl_external_platform.d", false),
    ("20_nvidia_xcb.json", "egl/egl_external_platform.d", false),
    ("20_nvidia_xlib.json", "egl/egl_external_platform.d", false),
];

/// The files Proton takes DLSS from, in the installer's top folder.
const WINE: [&str; 4] = [
    "nvngx.dll",
    "_nvngx.dll",
    "nvngx_dlssg.dll",
    "nvngx_update.exe",
];
/// More of them, a folder of its own there and in `nvidia/wine`.
const WINE_BUILTINS: &str = "ngx-builtins";

/// Fetches the graphics part the host below `root` lacks and returns what
/// is there now, for the person. The caller has the owner's agreement.
///
/// `Code::NothingToFix` where nothing is missing or the matching part is
/// there; `Code::Busy` while another fetch runs. Every other failure says
/// why, leaves no download behind and keeps an older version; the doctor
/// shows it for a driver update. `free`: the free bytes of a folder's file
/// system ([`free`]).
pub fn fetch(
    ctx: &Ctx,
    root: &Path,
    free: &dyn Fn(&Path) -> io::Result<u64>,
    progress: &dyn Progress,
) -> Result<String> {
    let nothing = |why: &str| Err(Error::new(Code::NothingToFix, why));
    let lack = match nvidia::look(ctx, root) {
        Graphics::Lacks(lack) => lack,
        Graphics::Own => return nothing("the host has NVIDIA's graphics libraries"),
        Graphics::NotAsked => return nothing("no NVIDIA driver runs here"),
    };
    let _lock = lock(ctx)?;
    if matches!(nvidia::stand(&ctx.paths, &lack), Stand::Ready(_)) {
        return nothing("NVIDIA's graphics libraries are there");
    }
    let folder = nvidia::folder(&ctx.paths);
    let done = place(ctx, &lack, &folder, free, progress);
    remove(&folder.join(WORK));
    match &done {
        Ok(()) => {
            nvidia::note_failure(&ctx.paths, &lack.version, None);
            if lack.lib64 {
                ops::host::forget_probe(ctx);
            }
            for old in nvidia::fetched(&ctx.paths) {
                if old != lack.version {
                    remove(&folder.join(old.as_str()));
                }
            }
        }
        // Only a driver update has something the doctor can name: the
        // first fetch answers the person who asked for it.
        Err(_) if nvidia::fetched(&ctx.paths).is_empty() => {
            let _ = fs::remove_dir(&folder);
        }
        Err(e) => nvidia::note_failure(&ctx.paths, &lack.version, Some(&e.detail)),
    }
    done.map(|()| {
        format!(
            "NVIDIA's graphics libraries {} are there ({}), NVIDIA's licence beside them",
            lack.version,
            crate::doctor::size_text(nvidia::size(&folder.join(lack.version.as_str())))
        )
    })
}

/// One fetch at a time, of the service and the command line together. The
/// file lies beside the image's lock, never in the part's folder: that one
/// exists only where something was fetched.
fn lock(ctx: &Ctx) -> Result<FileGuard> {
    let setup = ctx.paths.data_dir.join("setup");
    fs::create_dir_all(&setup).map_err(|e| Error::io("create", &setup, &e))?;
    locks::file_lock(&setup.join("nvidia.lock"), Duration::ZERO)
}

/// The fetch between the checks and the clean-up: at its end the version's
/// folder is whole and in place.
fn place(
    ctx: &Ctx,
    lack: &Lack,
    folder: &Path,
    free: &dyn Fn(&Path) -> io::Result<u64>,
    progress: &dyn Progress,
) -> Result<()> {
    // It unpacks the installer: without it the download would be for
    // nothing.
    if image::id(ctx, &ctx.paths.session_image())?.is_none() {
        return Err(failed(
            "the session image unpacks NVIDIA's installer and is not built; build it first",
        ));
    }
    let work = folder.join(WORK);
    remove(&work);
    fs::create_dir_all(&work).map_err(|e| Error::io("create", &work, &e))?;
    let room = free(&work).map_err(|e| Error::io("read the free space of", &work, &e))?;
    if room < SPACE {
        return Err(failed(format!(
            "not enough free disk space: {} are needed for the moment, {} are free",
            crate::doctor::size_text(SPACE),
            crate::doctor::size_text(room)
        )));
    }
    let installer = work.join(INSTALLER);
    download(ctx, &lack.version, &work, &installer, progress)?;
    progress.step(crate::tr_key!("Unpacking NVIDIA's installer …"));
    unpack(ctx, &work)?;
    let picked = work.join(PICKED);
    pick(&work.join(UNPACKED), &picked)?;
    // Written before the rename: a power cut would else leave a folder that
    // looks whole over empty libraries.
    Folder::own(&picked)
        .and_then(|f| f.sync_fs())
        .map_err(|e| Error::io("write", &picked, &e))?;
    let target = folder.join(lack.version.as_str());
    remove(&target);
    fs::rename(&picked, &target).map_err(|e| Error::io("rename", &picked, &e))
}

/// Downloads the installer of `version` and proves it by the checksum
/// NVIDIA puts beside it; a file that does not match is deleted.
fn download(
    ctx: &Ctx,
    version: &Version,
    work: &Path,
    installer: &Path,
    progress: &dyn Progress,
) -> Result<()> {
    progress.step(crate::tr_key!(
        "Downloading NVIDIA's installer, this takes a few minutes …"
    ));
    let name = format!("NVIDIA-Linux-x86_64-{version}.run");
    let url = format!("{DOWNLOADS}/{version}/{name}");
    let sum = work.join("installer.sha256");
    get(ctx, &format!("{url}.sha256sum"), &sum, SUM_MAX, 60)?;
    let want =
        read_sum(&sum).map_err(|_| failed(format!("{name}.sha256sum holds no sha256 sum")))?;
    get(ctx, &url, installer, INSTALLER_MAX, DOWNLOAD_S)?;
    progress.step(crate::tr_key!("Checking the download …"));
    let got = File::open(installer)
        .and_then(|mut f| fsx::sha256(&mut f))
        .map(|d| fsx::hex(&d))
        .map_err(|e| Error::io("read", installer, &e))?;
    if got == want {
        return Ok(());
    }
    remove(installer);
    Err(failed(format!(
        "the download does not match NVIDIA's checksum and was deleted ({name})"
    )))
}

/// `url` into `to` through curl: https only, no redirect followed, no
/// config file read, and an agent that names neither a version nor the
/// machine. A line that stands still for a minute ends it.
fn get(ctx: &Ctx, url: &str, to: &Path, max: u64, limit: u64) -> Result<()> {
    let cmd = Cmd::new("curl")
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--user-agent",
            "podstage",
            "--connect-timeout",
            "30",
            "--speed-limit",
            "1024",
            "--speed-time",
            "60",
        ])
        .args(["--max-time", &limit.to_string()])
        .args(["--max-filesize", &max.to_string()])
        .arg("--output")
        .arg(to)
        .arg(url)
        .timeout(Duration::from_secs(limit + 5));
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(()),
        // curl's status for an answer of 400 and above under --fail.
        Outcome::Ran {
            status: 22, err, ..
        } => Err(failed(format!(
            "NVIDIA does not offer this version: {} ({url})",
            err.trim()
        ))),
        // The reason before the address: the doctor cuts a long line.
        Outcome::Ran { status, err, .. } => Err(failed(format!(
            "the download failed, curl exit {status}: {} ({url})",
            err.trim()
        ))),
        Outcome::NoAnswer => Err(failed(format!("no answer in time from {url}"))),
        Outcome::NotFound => Err(failed("curl is not installed")),
    }
}

/// Lets the installer unpack itself in its container.
fn unpack(ctx: &Ctx, work: &Path) -> Result<()> {
    let cmd = Cmd::new("podman")
        .args(argv::unpack(ctx, work, INSTALLER, UNPACKED, UNPACK_S)?)
        .timeout(Duration::from_secs(UNPACK_S + 30));
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(()),
        Outcome::Ran { status, err, .. } => Err(failed(format!(
            "NVIDIA's installer did not unpack (exit {status}): {}",
            err.trim()
        ))),
        Outcome::NoAnswer => Err(failed("NVIDIA's installer did not unpack in time")),
        Outcome::NotFound => Err(failed("podman is not installed")),
    }
}

/// Moves what a session needs from the unpacked installer `tree` to `into`,
/// each file as it is, and makes the links the loader looks for, as
/// `ldconfig -n` would. Only regular files are taken. An installer without
/// a library, manifest or licence that must be there is refused.
pub fn pick(tree: &Path, into: &Path) -> Result<()> {
    for (from, side, narrow) in [
        (tree.to_path_buf(), nvidia::LIB64, false),
        (tree.join("32"), nvidia::LIB32, true),
    ] {
        let names = files(&from)?;
        let to = into.join(side);
        fs::create_dir_all(&to).map_err(|e| Error::io("create", &to, &e))?;
        for lib in LIBS.iter().filter(|l| l.both || !narrow) {
            let Some(file) = names.iter().find(|n| versioned(n, lib.name)) else {
                if lib.needed {
                    return Err(not_there(&format!("{side}/{}", lib.name)));
                }
                continue;
            };
            take(&from.join(file), &to.join(file))?;
            if let Some(n) = lib.soname {
                let link = to.join(format!("{}.so.{n}", lib.name));
                if !link.exists() {
                    symlink(file, &link).map_err(|e| Error::io("create", &link, &e))?;
                }
            }
        }
    }
    let share = into.join(nvidia::SHARE);
    let mut moves: Vec<(PathBuf, PathBuf, bool)> = MANIFESTS
        .iter()
        .map(|(file, dir, needed)| (tree.join(file), share.join(dir).join(file), *needed))
        .collect();
    moves.push((tree.join("LICENSE"), into.join(nvidia::LICENCE), true));
    let wine = into.join(nvidia::WINE);
    moves.extend(WINE.map(|f| (tree.join(f), wine.join(f), false)));
    let builtins = tree.join(WINE_BUILTINS);
    for file in files(&builtins).unwrap_or_default() {
        let to = wine.join(WINE_BUILTINS).join(&file);
        moves.push((builtins.join(&file), to, false));
    }
    let glx = files(tree)?
        .into_iter()
        .find(|n| versioned(n, "libglxserver_nvidia"));
    moves.extend(glx.map(|f| (tree.join(f), into.join(nvidia::GLXSERVER), false)));
    for (from, to, needed) in moves {
        if !fs::symlink_metadata(&from).is_ok_and(|m| m.is_file()) {
            if needed {
                return Err(not_there(
                    &from.file_name().unwrap_or_default().to_string_lossy(),
                ));
            }
            continue;
        }
        take(&from, &to)?;
    }
    Ok(())
}

/// `name` is `<lib>.so.` and a version of digits and dots.
fn versioned(name: &str, lib: &str) -> bool {
    name.strip_prefix(lib)
        .and_then(|rest| rest.strip_prefix(".so."))
        .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

/// The regular files in `dir`, sorted.
fn files(dir: &Path) -> Result<Vec<String>> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map_err(|e| Error::io("list", dir, &e))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    Ok(names)
}

fn take(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::io("create", dir, &e))?;
    }
    fs::rename(from, to).map_err(|e| Error::io("move", from, &e))
}

fn not_there(what: &str) -> Error {
    failed(format!(
        "NVIDIA's installer holds no {what}; this podstage does not know its layout"
    ))
}

fn failed(why: impl Into<String>) -> Error {
    Error::new(Code::FixFailed, why)
}

/// Removes `path` whatever it is; what stays is logged and goes with the
/// next fetch or the uninstall.
fn remove(path: &Path) {
    let gone = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match gone {
        Err(e) if !fsx::absent(&e) => log::warn!("{} stays: {e}", path.display()),
        _ => {}
    }
}

/// What the service does about the part at its start: the version to fetch
/// after a driver update, whose agreement the older version is. None on a
/// host where nothing was ever fetched, without a look at anything else.
/// Removes what a fetch that was killed left, and the whole part once the
/// host has its own graphics libraries.
pub fn due(ctx: &Ctx, root: &Path) -> Option<Version> {
    let folder = nvidia::folder(&ctx.paths);
    if !folder.exists() {
        return None;
    }
    // Held: a fetch runs, of the command line.
    let _lock = lock(ctx).ok()?;
    remove(&folder.join(WORK));
    match nvidia::look(ctx, root) {
        Graphics::Own => {
            log::info!("the host has NVIDIA's graphics libraries: the fetched part goes");
            remove(&folder);
            None
        }
        Graphics::NotAsked => None,
        Graphics::Lacks(lack) => {
            (nvidia::stand(&ctx.paths, &lack) == Stand::Stale).then_some(lack.version)
        }
    }
}
