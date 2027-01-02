//! Host files and nodes the session gets on top of its image: the NVIDIA
//! files CDI does not inject, the device nodes of the healthcheck mode,
//! and the `/home` link folder. Every lookup takes the host root, `/` in
//! a real start.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use rustix::fs::{Access, access};

use crate::config::SANDBOX_HOME;
use crate::error::{Error, Result};

use super::{Devices, LinkedHome, NvidiaFiles};
use crate::fsx::absent;
use crate::podman::nvidia::{Elf, LIB32_DIRS, Part, elf};

/// Name prefixes of the 32-bit GL stack (`<prefix>*`), each searched in
/// [`LIB32_DIRS`]: the first 32-bit file of a name wins.
const NV32_NAMES: [&str; 8] = [
    "libGLX_nvidia.so.",
    "libEGL_nvidia.so.",
    "libnvidia-glcore.so.",
    "libnvidia-glsi.so.",
    "libnvidia-tls.so.",
    "libnvidia-glvkspirv.so.",
    "libnvidia-eglcore.so.",
    "libnvidia-gpucomp.so.",
];

/// The Xwayland GLX module of the distributions; the first that exists.
const GLXSERVER: [&str; 4] = [
    "usr/lib64/xorg/modules/extensions/libglxserver_nvidia.so",
    "usr/lib/xorg/modules/extensions/libglxserver_nvidia.so",
    "usr/lib/nvidia/xorg/libglxserver_nvidia.so",
    "usr/lib/x86_64-linux-gnu/nvidia/xorg/libglxserver_nvidia.so",
];

/// Where the distributions put the Wine NGX files (Fedora, Arch, Debian).
const NV_WINE_DIRS: [&str; 3] = [
    "usr/lib64/nvidia/wine",
    "usr/lib/nvidia/wine",
    "usr/lib/x86_64-linux-gnu/nvidia/wine",
];

pub(super) const LIB32_TARGET: &str = "/usr/lib32";
pub(super) const GLX_TARGET: &str = "/usr/lib/xorg/modules/extensions";
/// Proton looks for `nvngx.dll` in `nvidia/wine` beside the loaded
/// `libGLX_nvidia.so.0`, which CDI puts in `/usr/lib` of this image.
pub(super) const WINE_TARGET: &str = "/usr/lib/nvidia/wine";

const INPUT_NODES: [&str; 3] = ["uinput", "uhid", "cuse"];

/// The NVIDIA files below `host`. 32-bit libraries: one per name, the
/// first in [`LIB32_DIRS`] order whose ELF class is 32-bit, checked before
/// the name is taken, so a 64-bit file in `/usr/lib32` does not hide the
/// 32-bit one of the multiarch folder (bound, it breaks 32-bit GL
/// silently). A file that cannot be read or is no ELF is no candidate.
pub fn nvidia_files(host: &Path) -> NvidiaFiles {
    let mut lib32 = Vec::new();
    let mut seen: Vec<OsString> = Vec::new();
    for dir in LIB32_DIRS.map(|d| host.join(d)) {
        let mut names: Vec<OsString> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        names.sort();
        for prefix in NV32_NAMES {
            for name in names
                .iter()
                .filter(|n| n.as_bytes().starts_with(prefix.as_bytes()))
            {
                let path = dir.join(name);
                if seen.contains(name) || path.to_str().is_none() || elf(&path) != Some(Elf::Bits32)
                {
                    continue;
                }
                seen.push(name.clone());
                lib32.push(path);
            }
        }
    }
    NvidiaFiles {
        lib32,
        glxserver: GLXSERVER
            .iter()
            .map(|p| host.join(p))
            .find(|p| p.to_str().is_some() && fs::metadata(p).is_ok()),
        wine: nvidia_wine_dir(host),
    }
}

/// The host folder of the driver's Wine NGX files (`nvngx.dll`), the
/// first of the distributions' places that has one. Without it bound,
/// DLSS is unavailable in every game, silently: CDI injects the
/// libraries, not these files.
pub fn nvidia_wine_dir(host: &Path) -> Option<PathBuf> {
    NV_WINE_DIRS
        .iter()
        .map(|d| host.join(d))
        .find(|d| d.to_str().is_some() && fs::metadata(d.join("nvngx.dll")).is_ok())
}

/// [`nvidia_files`], with the sides `part` gives from there: the host has
/// none of them.
pub(super) fn nvidia_files_with(host: &Path, part: Option<&Part>) -> NvidiaFiles {
    let own = nvidia_files(host);
    let Some(part) = part else { return own };
    let lib32 = part.lib32();
    NvidiaFiles {
        lib32: if lib32.is_empty() { own.lib32 } else { lib32 },
        glxserver: own.glxserver.or_else(|| part.glxserver()),
        wine: own.wine.or_else(|| part.wine()),
    }
}

/// The healthcheck mode's nodes below `host/dev`, spelled as in the
/// container.
pub(super) fn devices(host: &Path) -> Devices {
    let dev = host.join("dev");
    let mut render_nodes: Vec<PathBuf> = fs::read_dir(dev.join("dri"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n.as_bytes().starts_with(b"renderD") && n.to_str().is_some())
        .map(|n| Path::new("/dev/dri").join(n))
        .collect();
    render_nodes.sort();
    Devices {
        render_nodes,
        input_nodes: INPUT_NODES
            .iter()
            .filter(|n| fs::symlink_metadata(dev.join(n)).is_ok())
            .map(|n| Path::new("/dev").join(n))
            .collect(),
        ntsync: access(dev.join("ntsync"), Access::READ_OK | Access::WRITE_OK).is_ok(),
    }
}

/// Puts the `/home` folder right, whatever it holds: a folder with the
/// mount point of the HOME (an empty folder), the one link, nothing else.
/// What is out of place and holds no data (a link, an empty file, folders
/// of empty folders as a runtime makes for mount points) is replaced; what
/// holds data is never deleted, `Code::TargetExists` names it. Every
/// session mounts the folder read-only, so only the user's own processes
/// write it meanwhile; two starts of the instance that run this at once
/// end on the same folder.
pub(super) fn link_folder(linked: &LinkedHome) -> Result<()> {
    let dir = &linked.dir;
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => clear(dir)?,
        Err(e) if absent(&e) => {}
        Err(e) => return Err(Error::io("look at", dir, &e)),
    }
    fs::create_dir_all(dir).map_err(|e| Error::io("create", dir, &e))?;
    let mount_point = Path::new(SANDBOX_HOME).file_name().unwrap_or_default();
    let user = OsStr::new(&linked.link.user);
    let want = &linked.link.home;
    let entries = fs::read_dir(dir).map_err(|e| Error::io("list", dir, &e))?;
    for entry in entries {
        let path = entry.map_err(|e| Error::io("list", dir, &e))?.path();
        let name = path.file_name().unwrap_or_default();
        let right = if name == mount_point {
            fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
        } else {
            name == user && fs::read_link(&path).is_ok_and(|t| t == *want)
        };
        if !right {
            clear(&path)?;
        }
    }
    let point = dir.join(mount_point);
    match fs::create_dir(&point) {
        Ok(()) => {}
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&point).is_ok_and(|m| m.is_dir()) => {}
        Err(e) => return Err(Error::io("create", &point, &e)),
    }
    let link = dir.join(user);
    match symlink(want, &link) {
        Ok(()) => Ok(()),
        // Another start of this instance made the same link meanwhile.
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && fs::read_link(&link).is_ok_and(|t| t == *want) =>
        {
            Ok(())
        }
        Err(e) => Err(Error::io("create the link", &link, &e)),
    }
}

/// Removes `path` when it holds no data ([`holds_data`]); gone meanwhile
/// is done. `Code::TargetExists` naming it otherwise, and nothing of it
/// removed.
fn clear(path: &Path) -> Result<()> {
    if holds_data(path).map_err(|e| Error::io("look at", path, &e))? {
        return Err(Error::new(
            Code::TargetExists,
            format!(
                "{} holds data in the session's /home folder, which podstage does not delete; \
                 move it away and start again",
                path.display()
            ),
        ));
    }
    // remove_dir_all follows no link: only the empty folders and links
    // seen above go.
    let removed = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io("remove", path, &e)),
    }
}

/// `path` or anything below it holds data: a file with content, or
/// anything that is no link, file or folder (a socket, a device node).
/// Follows no link.
fn holds_data(path: &Path) -> io::Result<bool> {
    let mut todo = vec![path.to_path_buf()];
    while let Some(p) = todo.pop() {
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let kind = m.file_type();
        if kind.is_symlink() || (kind.is_file() && m.len() == 0) {
            continue;
        }
        if !kind.is_dir() {
            return Ok(true);
        }
        for entry in fs::read_dir(&p)? {
            todo.push(entry?.path());
        }
    }
    Ok(false)
}
