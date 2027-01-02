//! The `podman run` arguments of the host's own containers, all from the
//! session image: the head (`head`), the GPU probe (`caps`), the one run
//! that makes the identity (`identity new`), the check of a new build
//! ([`check`]) and the one that unpacks NVIDIA's installer ([`unpack`]). The in-container paths
//! are the entrypoint's: it refuses `head` and `identity` without a
//! folder at [`IDENTITY_TARGET`], `head` without one at [`SOCKET_TARGET`].
//! A head flag naming another path than the entrypoint checks would pass
//! its check and act on the container layer, where an identity is lost at
//! the container's end without a word.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

use podstage_proto::Code;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsx::absent;
use crate::podman::cdi;
use crate::podman::cgroup;
use crate::podman::gpu::{self, Vendor};
use crate::podman::nvidia;
use crate::run::Ctx;
use crate::session::apps::safe_name;

use super::gather::{gpu_unknown, not_found, spellable};
use super::{Args, INSTANCE_LABEL, text};

/// The head's folder in its container.
pub const HEAD_TARGET: &str = "/run/podstage-head";
/// The identity folder in the head and the identity containers.
pub const IDENTITY_TARGET: &str = "/run/podstage-head/identity";
/// The folder of the head's socket in its container.
pub const SOCKET_TARGET: &str = "/run/podstage-head/sock";
/// The caps file in the head's container.
pub const CAPS_TARGET: &str = "/run/podstage-head/caps.json";
pub use crate::podman::calls::HEAD_LABEL;

/// Where the head's ports are open ([`crate::ops::host::listen`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listen {
    /// On every address of the host, for Moonlight.
    Lan,
    /// Nowhere: no Moonlight has a reason to come. The head runs without a
    /// network; its socket is a file and works as before.
    Closed,
}

/// The arguments after `podman` that start the head, detached: on the
/// host network at the config's port base or on none (`listen`), no
/// device, no GPU, a read-only root, the identity folder and the caps file
/// read-only, the socket's folder writable. Creates the socket's folder
/// (0700) when missing. `Code::NotFound` without the identity folder or
/// the caps file (podman would create either empty: an empty identity
/// folder no later `identity new` fills, a caps folder the head cannot
/// read); `Code::Invalid` for a path `-v` cannot spell and for a
/// `host.port_base` whose block takes a sandbox's port or `web.port`
/// ([`Config::head_ports`]); `Code::Internal` for a socket path that names
/// no file in a folder (binding `/` would hand the head the whole tree).
/// The head announces itself under [`safe_name`] of `host.name`.
/// `cgroup_parent`: podman manages cgroups through systemd, and the head
/// goes into the containers' slice.
pub fn head(ctx: &Ctx, cfg: &Config, cgroup_parent: bool, listen: Listen) -> Result<Vec<String>> {
    cfg.head_ports()?;
    let paths = &ctx.paths;
    let identity = paths.identity_dir();
    let caps = paths.caps_file();
    let socket = paths.head_socket();
    let (Some(folder), Some(socket_name)) = (socket.parent(), socket.file_name()) else {
        return Err(Error::new(
            Code::Internal,
            format!("{} names no file in a folder", socket.display()),
        ));
    };
    let socket_name = socket_name.to_string_lossy().into_owned();
    for (what, path) in [
        ("the identity folder", identity.as_path()),
        ("the caps file", caps.as_path()),
        ("the head socket's folder", folder),
    ] {
        must_spell(what, path)?;
    }
    must_exist(&identity, true, "the identity folder")?;
    must_exist(&caps, false, "the caps file")?;
    private_folder(folder)?;
    let mut a = Args(Vec::new());
    a.push(["run", "-d", "--rm", "--pull=never"]);
    a.push(["--name", &paths.head_container()]);
    a.push(["--label", &format!("{HEAD_LABEL}=1")]);
    a.push(["--label", &format!("{INSTANCE_LABEL}={}", paths.instance)]);
    a.push(["--log-driver=journald"]);
    if cgroup_parent {
        // containers.conf may disable cgroups, which drops the parent.
        a.push(["--cgroups=enabled"]);
        a.push(["--cgroup-parent", cgroup::CONTAINER_SLICE]);
    }
    a.push(["--security-opt", "label=disable", "--userns=keep-id"]);
    let network = match listen {
        Listen::Lan => "host",
        Listen::Closed => "none",
    };
    a.push(["--network", network, "--read-only"]);
    a.volume(&identity, Path::new(IDENTITY_TARGET), ":ro");
    a.volume(folder, Path::new(SOCKET_TARGET), "");
    a.volume(&caps, Path::new(CAPS_TARGET), ":ro");
    a.push([paths.session_image().as_str(), "head"]);
    a.push(["--identity", IDENTITY_TARGET]);
    a.push(["--socket", &format!("{SOCKET_TARGET}/{socket_name}")]);
    a.push(["--port-base", &cfg.host.port_base.to_string()]);
    a.push(["--name", &safe_name(&cfg.host.name_in_use(ctx))]);
    a.push(["--caps", CAPS_TARGET]);
    Ok(a.0)
}

/// The arguments after `podman` of one GPU probe in the foreground: the
/// stream session's GPU flags (and on NVIDIA its CDI spec), no network,
/// no folder of the host, `--rm`. The caps it prints are what a session
/// encodes only while both see the same devices. `Code::GpuUnknown`
/// without a card of a known vendor.
pub fn caps(ctx: &Ctx) -> Result<Vec<String>> {
    caps_at(ctx, Path::new("/"))
}

/// [`caps`] of the host below `root`.
pub fn caps_at(ctx: &Ctx, root: &Path) -> Result<Vec<String>> {
    let vendor = gpu::vendor_at(ctx, &root.join("sys"));
    let cdi_dir = match vendor {
        Vendor::Unknown => return Err(gpu_unknown()),
        Vendor::Nvidia => cdi::spec(ctx, nvidia::in_use(ctx, root).as_ref())?,
        _ => None,
    };
    let mut a = Args(Vec::new());
    if let Some(dir) = &cdi_dir {
        must_spell("the CDI spec folder", dir)?;
        a.push(["--cdi-spec-dir", &text(dir)]);
    }
    a.push(["run", "--rm", "--pull=never", "--log-driver=journald"]);
    super::gpu_flags(&mut a, vendor == Vendor::Nvidia, true, &[]);
    a.push(["--security-opt", "label=disable", "--userns=keep-id"]);
    a.push(["--network", "none"]);
    a.push([ctx.paths.session_image().as_str(), "caps"]);
    Ok(a.0)
}

/// The arguments after `podman` of `identity new` in the foreground: a
/// read-only root, no network, the identity folder the one writable
/// path. Creates the host folder and the identity folder (0700) when
/// missing; `identity new` refuses one that holds anything.
/// `Code::Invalid` for a path `-v` cannot spell.
pub fn identity_new(ctx: &Ctx) -> Result<Vec<String>> {
    let paths = &ctx.paths;
    let identity = paths.identity_dir();
    must_spell("the identity folder", &identity)?;
    private_folder(&paths.host_dir())?;
    private_folder(&identity)?;
    let mut a = Args(Vec::new());
    a.push(["run", "--rm", "--pull=never", "--log-driver=journald"]);
    a.push(["--security-opt", "label=disable", "--userns=keep-id"]);
    a.push(["--network", "none", "--read-only"]);
    a.volume(&identity, Path::new(IDENTITY_TARGET), "");
    a.push([paths.session_image().as_str(), "identity"]);
    a.push(["new", "--dir", IDENTITY_TARGET]);
    Ok(a.0)
}

/// The image's probe report (`containers/session/healthcheck.sh`).
const PROBE: &str = "/usr/local/bin/podstage-healthcheck";

/// The arguments after `podman` of the check of a build before it becomes
/// the session image: its probe report in the foreground, killed after
/// `limit_s`. The user, `/proc` and `/run` are a session's, or the nested
/// sandbox in it fails; no network, no device and no folder of the host.
pub fn check(ctx: &Ctx, limit_s: u64) -> Vec<String> {
    let mut a = Args(Vec::new());
    a.push(["run", "--rm", "--pull=never", "--entrypoint", PROBE]);
    a.push(["--log-driver=none", "--timeout", &limit_s.to_string()]);
    a.push(["--security-opt", "label=disable", "--userns=keep-id"]);
    a.push(["--security-opt", "unmask=/proc/*"]);
    a.push(["--network", "none", "--tmpfs", "/run:rw,mode=1777"]);
    a.push([ctx.paths.next_image().as_str()]);
    a.0
}

/// Where [`unpack`] sees its one folder.
const UNPACK_TARGET: &str = "/unpack";

/// The arguments after `podman` of the run in which NVIDIA's installer
/// `file` of the folder `work` unpacks itself to `into` there, killed after
/// `limit_s`. The installer is a program of someone else: it gets no
/// network, no capability, no device, a read-only root and `work` as the
/// one path of the host. `Code::Invalid` for a path `-v` cannot spell.
pub fn unpack(ctx: &Ctx, work: &Path, file: &str, into: &str, limit_s: u64) -> Result<Vec<String>> {
    must_spell("the folder of NVIDIA's installer", work)?;
    let mut a = Args(Vec::new());
    a.push(["run", "--rm", "--pull=never", "--log-driver=none"]);
    a.push(["--timeout", &limit_s.to_string()]);
    a.push(["--security-opt", "label=disable", "--userns=keep-id"]);
    a.push(["--security-opt", "no-new-privileges", "--cap-drop=all"]);
    a.push(["--network", "none", "--read-only"]);
    a.volume(work, Path::new(UNPACK_TARGET), "");
    a.push(["--workdir", UNPACK_TARGET, "--entrypoint", "/bin/sh"]);
    a.push([ctx.paths.session_image().as_str()]);
    a.push([&format!("{UNPACK_TARGET}/{file}"), "--extract-only"]);
    a.push(["--target", &format!("{UNPACK_TARGET}/{into}")]);
    Ok(a.0)
}

fn must_spell(what: &str, path: &Path) -> Result<()> {
    if spellable(path, false) {
        return Ok(());
    }
    Err(Error::new(
        Code::Invalid,
        format!(
            "{what} {} holds ':' or is not UTF-8, which podman's -v cannot spell",
            path.display()
        ),
    ))
}

fn must_exist(path: &Path, dir: bool, what: &str) -> Result<()> {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() == dir => Ok(()),
        Ok(_) => Err(not_found(what, path)),
        Err(e) if absent(&e) => Err(not_found(what, path)),
        Err(e) => Err(Error::io("look at", path, &e)),
    }
}

/// Creates `path` with mode 0700 when missing, its parents as `mkdir -p`
/// does. An existing folder keeps its mode; anything else there is
/// `Code::TargetExists`.
pub(crate) fn private_folder(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(Error::new(
                Code::TargetExists,
                format!("{} is no folder", path.display()),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io("look at", path, &e)),
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| Error::io("create", path, &e))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|e| Error::io("set the mode of", path, &e))
}
