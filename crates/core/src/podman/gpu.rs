//! The GPU vendor, which decides the device branch of a session container
//! (F-RUN-06). `PODSTAGE_GPU_VENDOR` overrides detection; with several
//! vendors present NVIDIA wins over AMD over Intel.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::paths::GPU_VENDOR_VAR;
use crate::run::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    /// No card of a known vendor. Its own value: the argument builder
    /// decides what it gets, this layer never passes it off as one of the
    /// others.
    Unknown,
}

/// PCI vendor ids as `/sys/class/drm/card*/device/vendor` spells them.
const PCI: [(&str, Vendor); 3] = [
    ("0x10de", Vendor::Nvidia),
    ("0x1002", Vendor::Amd),
    ("0x8086", Vendor::Intel),
];

/// Who wins when several are present.
const ORDER: [Vendor; 3] = [Vendor::Nvidia, Vendor::Amd, Vendor::Intel];

/// [`vendor_at`] on the host's `/sys`.
pub fn vendor(ctx: &Ctx) -> Vendor {
    vendor_at(ctx, Path::new("/sys"))
}

/// The vendor from the override in `ctx.paths`, else from the cards under
/// `sys` (`class/drm/card*/device/vendor`). An override that names no
/// vendor is ignored with a warning; an entry that cannot be read (a
/// connector such as `card0-DP-1` has no vendor file) is skipped.
pub fn vendor_at(ctx: &Ctx, sys: &Path) -> Vendor {
    if let Some(name) = &ctx.paths.gpu_vendor_override {
        match name.as_str() {
            "nvidia" => return Vendor::Nvidia,
            "amd" => return Vendor::Amd,
            "intel" => return Vendor::Intel,
            other => {
                log::warn!("{GPU_VENDOR_VAR}={other:?} is not nvidia, amd or intel; ignored")
            }
        }
    }
    let found = present(sys);
    ORDER
        .into_iter()
        .find(|v| found.contains(v))
        .unwrap_or(Vendor::Unknown)
}

/// The known vendors of the cards under `sys`, in no order.
fn present(sys: &Path) -> Vec<Vendor> {
    let Ok(entries) = fs::read_dir(sys.join("class/drm")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().as_bytes().starts_with(b"card"))
        .filter_map(|e| fs::read_to_string(e.path().join("device/vendor")).ok())
        .filter_map(|id| vendor_of_pci(id.trim()))
        .collect()
}

/// The vendor of a PCI vendor id as sysfs writes it (`0x10de`), None for
/// one of no known vendor.
pub fn vendor_of_pci(id: &str) -> Option<Vendor> {
    PCI.iter()
        .find(|(pci, _)| id.eq_ignore_ascii_case(pci))
        .map(|(_, v)| *v)
}
