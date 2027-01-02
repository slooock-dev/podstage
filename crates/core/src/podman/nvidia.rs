//! NVIDIA's graphics part on a host that lacks it: a server's driver
//! packages hold the kernel module and the compute libraries only, so a
//! session there has no OpenGL, EGL or Vulkan of NVIDIA. This module tells
//! what is missing ([`look`]) and names the part podstage fetched once the
//! owner agreed ([`Part`], `setup::nvidia` fetches it), which the CDI spec
//! ([`super::cdi`]) and the argument builder then add to a container.
//!
//! The host's own libraries always win: a side (64 or 32 bit) the host has
//! is never taken from the fetched part, whatever version it is. A fetched
//! part counts only for the version of the running kernel module: NVIDIA's
//! libraries refuse another module, and a session would show nothing.
//!
//! The part's folders are the owner's agreement too: while one is there,
//! the service fetches the version a driver update asks for.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::gpu::{self, Vendor};
use crate::error::Error;
use crate::fsx;
use crate::paths::Paths;
use crate::run::Ctx;

/// What is read of a version file of the kernel module.
const VERSION_FILE_MAX: u64 = 4096;
/// What is read of the loader cache; a desktop's has some 100 KiB.
const CACHE_MAX: u64 = 32 << 20;

/// Where the distributions put the 64-bit libraries, beside the folders
/// the loader cache names.
const LIB64_DIRS: [&str; 7] = [
    "usr/lib64",
    "usr/lib",
    "usr/lib/x86_64-linux-gnu",
    "usr/lib/x86_64-linux-gnu/nvidia/current",
    "usr/local/lib64",
    "usr/local/lib",
    "run/opengl-driver/lib",
];

/// Where they put the 32-bit ones, in search order.
pub(super) const LIB32_DIRS: [&str; 3] = ["usr/lib32", "usr/lib/i386-linux-gnu", "usr/lib"];

/// NixOS's folder of them, which its nvidia-ctk names in the CDI spec.
const NIX_LIB32: &str = "run/opengl-driver-32/lib";

/// The library that brings OpenGL and Vulkan, and the one that brings EGL:
/// a host with both has a graphics part of its own.
const GLX: &str = "libGLX_nvidia.so.";
const EGL: &str = "libEGL_nvidia.so.";

/// Files of a fetched part, below its folder.
pub(crate) const LIB64: &str = "lib64";
pub(crate) const LIB32: &str = "lib32";
pub(crate) const SHARE: &str = "share";
pub(crate) const WINE: &str = "wine";
pub(crate) const GLXSERVER: &str = "xorg/libglxserver_nvidia.so";
pub(crate) const LICENCE: &str = "LICENSE";
/// The library GBM loads by the driver's name.
const ALLOCATOR: &str = "libnvidia-allocator.so.1";

/// Beside the versions: why the last fetch of a driver update failed.
const FAILED: &str = "failed";

/// The version of an NVIDIA driver: two to four numbers joined by dots. It
/// becomes part of an address and of a folder's name, so nothing else
/// passes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(String);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let numbers: Vec<&str> = text.split('.').collect();
        let number = |n: &&str| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
        ((2..=4).contains(&numbers.len()) && numbers.iter().all(number))
            .then(|| Version(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The version of the kernel module that runs below `root`; None without
/// one or when neither file names a version.
pub fn module_version(root: &Path) -> Option<Version> {
    let read = |file: &str| {
        let bytes =
            fsx::read_capped(File::open(root.join(file)).ok()?, VERSION_FILE_MAX).ok()??;
        String::from_utf8(bytes).ok()
    };
    read("sys/module/nvidia/version")
        .and_then(|text| Version::parse(text.trim()))
        .or_else(|| {
            let text = read("proc/driver/nvidia/version")?;
            text.lines()
                .next()?
                .split_whitespace()
                .find_map(Version::parse)
        })
}

/// What the host lacks of its driver's graphics part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lack {
    /// The version of the running kernel module.
    pub version: Version,
    /// No 64-bit OpenGL, Vulkan or EGL of NVIDIA: a session has no picture.
    pub lib64: bool,
    /// No 32-bit one: 32-bit games run without the GPU.
    pub lib32: bool,
}

/// How the host stands with NVIDIA's graphics libraries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Graphics {
    /// Another GPU, no NVIDIA kernel module, or a container, from which the
    /// host's libraries cannot be seen: nothing is said and nothing offered.
    NotAsked,
    /// The host has both sides itself.
    Own,
    Lacks(Lack),
}

/// Looks at the host below `root`; reads only.
pub fn look(ctx: &Ctx, root: &Path) -> Graphics {
    let boxed = ["run/.containerenv", ".dockerenv"];
    if boxed.iter().any(|f| root.join(f).exists())
        || gpu::vendor_at(ctx, &root.join("sys")) != Vendor::Nvidia
    {
        return Graphics::NotAsked;
    }
    let Some(version) = module_version(root) else {
        return Graphics::NotAsked;
    };
    let mut dirs: Vec<PathBuf> = LIB64_DIRS.iter().map(|d| root.join(d)).collect();
    dirs.extend(cached_dirs(root));
    let lib64 = !(has(&dirs, GLX, Elf::Bits64) && has(&dirs, EGL, Elf::Bits64));
    let dirs: Vec<PathBuf> = LIB32_DIRS
        .iter()
        .chain([&NIX_LIB32])
        .map(|d| root.join(d))
        .collect();
    let lib32 = !has(&dirs, GLX, Elf::Bits32);
    match lib64 || lib32 {
        true => Graphics::Lacks(Lack {
            version,
            lib64,
            lib32,
        }),
        false => Graphics::Own,
    }
}

/// The class of an ELF file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Elf {
    Bits32,
    Bits64,
}

/// The class `path` (a link is followed) identifies as; None for a file
/// that cannot be read or is no ELF.
pub(super) fn elf(path: &Path) -> Option<Elf> {
    let mut ident = [0u8; 5];
    File::open(path).ok()?.read_exact(&mut ident).ok()?;
    match &ident {
        b"\x7fELF\x01" => Some(Elf::Bits32),
        b"\x7fELF\x02" => Some(Elf::Bits64),
        _ => None,
    }
}

/// A folder of `dirs` holds a library named `<prefix>*` of `class`.
fn has(dirs: &[PathBuf], prefix: &str, class: Elf) -> bool {
    dirs.iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|e| e.file_name().as_bytes().starts_with(prefix.as_bytes()))
        .any(|e| elf(&e.path()) == Some(class))
}

/// The folders of the NVIDIA OpenGL and EGL libraries the loader cache
/// names: a distribution that keeps them elsewhere has a graphics part all
/// the same, and must not be offered another.
fn cached_dirs(root: &Path) -> Vec<PathBuf> {
    let cache = File::open(root.join("etc/ld.so.cache"))
        .ok()
        .and_then(|f| fsx::read_capped(f, CACHE_MAX).ok()?)
        .unwrap_or_default();
    let names = [GLX, EGL].map(str::as_bytes);
    let mut dirs: Vec<PathBuf> = cache
        .split(|b| *b < b' ')
        .filter(|text| text.starts_with(b"/"))
        .filter_map(|text| {
            let slash = text.iter().rposition(|b| *b == b'/')?;
            let named = names.iter().any(|n| text[slash + 1..].starts_with(n));
            let dir = std::ffi::OsString::from_vec(text[1..slash.max(1)].to_vec());
            named.then(|| root.join(dir))
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// The folder of the fetched parts, one folder per version in it. Every
/// instance uses the same.
pub fn folder(paths: &Paths) -> PathBuf {
    paths.data_dir.join("nvidia")
}

/// The versions whose folder is there, sorted; empty where nothing was
/// ever fetched.
pub fn fetched(paths: &Paths) -> Vec<Version> {
    let mut found: Vec<Version> = fs::read_dir(folder(paths))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Version::parse(e.file_name().to_str()?))
        .collect();
    found.sort();
    found
}

/// The bytes of the files below `dir`; what cannot be read counts nothing.
pub fn size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Why the last fetch of `version` failed, None when none did.
pub fn failure(paths: &Paths, version: &Version) -> Option<String> {
    let text = fs::read_to_string(folder(paths).join(FAILED)).ok()?;
    let (of, why) = text.split_once('\n')?;
    (of == version.as_str()).then(|| why.trim().to_owned())
}

/// Keeps `why` the fetch of `version` failed for the doctor, which shows
/// it while an older version is there. None: nothing failed any more.
pub(crate) fn note_failure(paths: &Paths, version: &Version, why: Option<&str>) {
    let file = folder(paths).join(FAILED);
    let done = match why {
        Some(why) => fsx::write_atomic(&file, format!("{version}\n{why}\n").as_bytes()),
        None => match fs::remove_file(&file) {
            Err(e) if !fsx::absent(&e) => Err(Error::io("remove", &file, &e)),
            _ => Ok(()),
        },
    };
    if let Err(e) = done {
        log::warn!("the note on NVIDIA's graphics part is not up to date: {e}");
    }
}

/// What podstage has for what the host lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stand {
    /// Nothing was fetched: the owner has not agreed.
    Absent,
    /// Another version was, or this one is not whole: a driver update.
    Stale,
    Ready(Part),
}

/// What is fetched for `lack`.
pub fn stand(paths: &Paths, lack: &Lack) -> Stand {
    let have = fetched(paths);
    if have.is_empty() {
        return Stand::Absent;
    }
    let dir = folder(paths).join(lack.version.as_str());
    let whole = [
        PathBuf::from(LICENCE),
        Path::new(LIB64).join(format!("{GLX}0")),
        Path::new(LIB32).join(format!("{GLX}0")),
    ];
    if !have.contains(&lack.version) || !whole.iter().all(|f| dir.join(f).exists()) {
        return Stand::Stale;
    }
    Stand::Ready(Part {
        dir,
        lib64: lack.lib64,
        lib32: lack.lib32,
    })
}

/// The fetched part as a container of this host gets it: only the sides
/// the host lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    dir: PathBuf,
    lib64: bool,
    lib32: bool,
}

impl Part {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The part gives the 64-bit side, which goes through the CDI spec.
    pub fn gives64(&self) -> bool {
        self.lib64
    }

    /// The mounts of the 64-bit side, host path and path in the session
    /// image: every library and link, the manifests below `/usr/share`, and
    /// the allocator under the name GBM looks for.
    pub fn mounts(&self) -> Vec<(PathBuf, String)> {
        if !self.lib64 {
            return Vec::new();
        }
        let libs = self.dir.join(LIB64);
        let mut out: Vec<(PathBuf, String)> = listed(&libs)
            .into_iter()
            .map(|name| (libs.join(&name), format!("/usr/lib/{name}")))
            .collect();
        out.push((
            libs.join(ALLOCATOR),
            "/usr/lib/gbm/nvidia-drm_gbm.so".to_owned(),
        ));
        let share = self.dir.join(SHARE);
        for dir in [
            "vulkan/icd.d",
            "glvnd/egl_vendor.d",
            "egl/egl_external_platform.d",
        ] {
            let from = share.join(dir);
            out.extend(
                listed(&from)
                    .into_iter()
                    .map(|name| (from.join(&name), format!("/usr/share/{dir}/{name}"))),
            );
        }
        out.retain(|(host, _)| host.exists());
        out
    }

    /// The 32-bit libraries and links; empty where the host has its own.
    pub fn lib32(&self) -> Vec<PathBuf> {
        if !self.lib32 {
            return Vec::new();
        }
        let dir = self.dir.join(LIB32);
        listed(&dir).into_iter().map(|n| dir.join(n)).collect()
    }

    /// Xwayland's GLX module, of the 64-bit side.
    pub fn glxserver(&self) -> Option<PathBuf> {
        Some(self.dir.join(GLXSERVER)).filter(|p| self.lib64 && p.exists())
    }

    /// The Wine NGX files (DLSS), of the 64-bit side.
    pub fn wine(&self) -> Option<PathBuf> {
        Some(self.dir.join(WINE)).filter(|p| self.lib64 && p.join("nvngx.dll").exists())
    }
}

/// The names in `dir` that are UTF-8, sorted.
fn listed(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The part a container of the host below `root` gets; None where the host
/// has its own or no matching one is fetched.
pub fn in_use(ctx: &Ctx, root: &Path) -> Option<Part> {
    match look(ctx, root) {
        Graphics::Lacks(lack) => match stand(&ctx.paths, &lack) {
            Stand::Ready(part) => Some(part),
            Stand::Absent | Stand::Stale => None,
        },
        Graphics::NotAsked | Graphics::Own => None,
    }
}

/// The driver's version while a session would have no 64-bit graphics part
/// and show nothing, silently, and whether an older one was fetched: true
/// after a driver update, false where the owner has not agreed yet. None
/// where a session has one.
pub fn no_picture(ctx: &Ctx, root: &Path) -> Option<(Version, bool)> {
    let Graphics::Lacks(lack) = look(ctx, root) else {
        return None;
    };
    let stand = stand(&ctx.paths, &lack);
    let missing = lack.lib64 && !matches!(stand, Stand::Ready(_));
    missing.then(|| (lack.version, stand == Stand::Stale))
}
