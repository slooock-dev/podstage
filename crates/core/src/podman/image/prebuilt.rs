//! The stream host, the launcher and the Vulkan layer that came compiled
//! with this program (`tools/build_appimage.sh` makes them in the recipe's
//! stage `host-source`), below `lib/podstage` beside the program's `bin`. A
//! build that takes them installs no compiler.
//!
//! The stamp decides alone: its first line is the source hash the files
//! were compiled from, then one line per file of [`FILES`] as `sha256sum`
//! prints it. Other sources, a missing, unreadable or changed file, or
//! another set of files: the image build compiles, and says why. A binary of
//! other sources in an image would show in a session only.

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::fsx::{self, beneath};
use crate::paths::Paths;

/// The stage's folder of the files, next to the recipe, whose stage
/// `host-prebuilt` copies each by name; another name breaks the build.
pub(super) const STAGED_DIR: &str = "prebuilt";

/// Every file the recipe's `host-source` stage leaves below `/out`, sorted.
pub(super) const FILES: [&str; 4] = [
    "podstage-host",
    "podstage-launcher",
    "wsi/usr/lib/ferriscope/libferriscope_wsi.so",
    "wsi/usr/share/vulkan/implicit_layer.d/VkLayer_FERRISCOPE_wsi.x86_64.json",
];

/// The stamp's name in the folder.
const STAMP: &str = "stamp";

/// More than the stamp or a file ever holds.
const STAMP_MAX: u64 = 64 << 10;
const FILE_MAX: u64 = 512 << 20;

/// Where an image build takes the stream host from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostBuild {
    /// These files, each as read once and checked: its path of [`FILES`]
    /// and its bytes.
    Prebuilt(Vec<(&'static str, Vec<u8>)>),
    /// The recipe compiles it; why.
    Source(String),
}

impl HostBuild {
    /// What this program has for an image of the sources `hash`.
    pub(crate) fn of(paths: &Paths, hash: &str) -> HostBuild {
        let lib = paths
            .exe
            .as_deref()
            .and_then(|exe| exe.parent()?.parent())
            .map(|usr| usr.join("lib/podstage"));
        let files = match lib {
            Some(lib) => checked(&lib, hash),
            None => Err("the program's own place is unknown".to_owned()),
        };
        files.map_or_else(HostBuild::Source, HostBuild::Prebuilt)
    }

    /// The recipe's `HOST_BUILD`, and the value of [`super::HOST_BUILD_LABEL`].
    pub fn stage(&self) -> &'static str {
        match self {
            HostBuild::Prebuilt(_) => PREBUILT,
            HostBuild::Source(_) => SOURCE,
        }
    }

    /// The line a build starts with.
    pub(crate) fn line(&self) -> String {
        match self {
            HostBuild::Prebuilt(_) => {
                "the stream host came prebuilt with podstage, nothing is compiled".to_owned()
            }
            HostBuild::Source(why) => format!("the stream host is compiled here: {why}"),
        }
    }
}

/// The values of `HOST_BUILD`.
pub const PREBUILT: &str = "prebuilt";
pub const SOURCE: &str = "source";

/// The files below `lib`, or why they are not used.
fn checked(lib: &Path, hash: &str) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let read = |name: &str, max: u64| -> io::Result<Option<Vec<u8>>> {
        beneath::read(lib, Path::new(name), max)
    };
    let stamp = read(STAMP, STAMP_MAX)
        .map_err(|e| format!("the stamp of the prebuilt files cannot be read ({e})"))?
        .ok_or("none came with this program")?;
    let stamp = String::from_utf8_lossy(&stamp);
    let mut lines = stamp.lines();
    if lines.next() != Some(hash) {
        return Err("the prebuilt files belong to other sources".to_owned());
    }
    let named: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once("  ")).collect();
    if !named.iter().map(|(_, name)| *name).eq(FILES) {
        return Err("the stamp names other files than the recipe takes".to_owned());
    }
    let mut files = Vec::with_capacity(FILES.len());
    for (name, (sum, _)) in FILES.into_iter().zip(named) {
        let bytes = read(name, FILE_MAX)
            .map_err(|e| format!("the prebuilt {name} cannot be read ({e})"))?
            .ok_or_else(|| format!("the prebuilt {name} is missing"))?;
        if fsx::hex(&Sha256::digest(&bytes)) != sum {
            return Err(format!("the prebuilt {name} is damaged"));
        }
        files.push((name, bytes));
    }
    Ok(files)
}
