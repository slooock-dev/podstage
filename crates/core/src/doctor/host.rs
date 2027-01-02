//! The host checks: podman, pasta, the GPU, its encoder and how many
//! sessions it carries, ntsync, Steam and the desktop entries.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::Access;

use super::old::property;
use super::{Env, Finding, Host, may};
use crate::podman::cgroup;
use crate::podman::gpu::{self, Vendor};
use crate::run::Outcome;
use crate::setup::{Install, Starts, desktop};
use crate::steam::libraries;

/// `podman --version`, 4.2 or newer. podman 3 ignores the overlay volume
/// options (`:O,upperdir=`), silently; 4.0 and 4.1 build every stage of the
/// session image, also the one whose files are not there.
pub(super) fn podman(env: &Env) -> Finding {
    match env.ask("podman", &["--version"]) {
        Outcome::NotFound => Finding::fail("podman not found, sessions run in podman containers"),
        Outcome::NoAnswer => Finding::unknown("podman gave no answer"),
        Outcome::Ran { status: 0, out, .. } => {
            let version = out.trim();
            let number = version.split_whitespace().find_map(|word| {
                let mut parts = word.split('.').map(|part| part.parse::<u32>().ok());
                Some((parts.next()??, parts.next().flatten().unwrap_or(0)))
            });
            match number {
                Some(n) if n < (4, 2) => Finding::fail(format!(
                    "{version}, sessions and their image need podman 4.2 or newer"
                )),
                _ => Finding::ok(version),
            }
        }
        Outcome::Ran { status, .. } => {
            Finding::fail(format!("podman --version failed (exit {status})"))
        }
    }
}

/// The stream path's CPU weight (`podman::cgroup`): podman's cgroup
/// manager and the cpu controller of the user manager. Without either a
/// start still runs, and under load the stream stutters.
pub(super) fn cpu_weight(env: &Env) -> Finding {
    const WITHOUT: &str = "the stream runs without its CPU weight";
    let manager = match env.ask("podman", &cgroup::MANAGER_ARGS) {
        Outcome::Ran { status: 0, out, .. } if !out.trim().is_empty() => out.trim().to_owned(),
        _ => return Finding::unknown("podman names no cgroup manager"),
    };
    if manager != cgroup::SYSTEMD {
        return Finding::warn(format!("podman's cgroup manager is {manager}: {WITHOUT}"))
            .without_fix();
    }
    let show = ["--user", "show", "--property=ControlGroup"];
    let user = match env.ask("systemctl", &show) {
        Outcome::Ran { status: 0, out, .. } => property(&out, "ControlGroup")
            .filter(|c| c.starts_with('/') && !c.split('/').any(|part| part == ".."))
            .map(str::to_owned),
        _ => None,
    };
    let Some(user) = user else {
        return Finding::unknown("systemctl names no control group of the user manager");
    };
    let path = env
        .host
        .path(&format!("/sys/fs/cgroup{user}/cgroup.controllers"));
    match fs::read_to_string(&path) {
        Ok(text) if text.split_whitespace().any(|c| c == "cpu") => Finding::ok(format!(
            "cgroup manager {manager}, cpu controller delegated to the user manager"
        )),
        Ok(_) => Finding::warn(format!(
            "the user manager has no cpu controller delegated: {WITHOUT}"
        ))
        .without_fix(),
        Err(e) => Finding::unknown(format!("cgroup.controllers: {e}")),
    }
}

/// Sessions publish their ports through pasta (`--network pasta`).
pub(super) fn pasta(env: &Env) -> Finding {
    match env.ask("pasta", &["--version"]) {
        Outcome::NotFound => Finding::fail(
            "pasta not found, sessions publish their ports through it (package passt)",
        ),
        Outcome::NoAnswer => Finding::unknown("pasta gave no answer"),
        Outcome::Ran { status: 0, out, .. } => {
            Finding::ok(out.lines().next().unwrap_or("present").trim())
        }
        Outcome::Ran { status, .. } => {
            Finding::fail(format!("pasta --version failed (exit {status})"))
        }
    }
}

/// What puts a session on the LAN between the sessions, run by the host.
const LAN_PROGRAMS: [(&str, &str, &str); 2] = [
    ("ip", "-V", "iproute2"),
    ("nsenter", "--version", "util-linux"),
];

/// `ip` and `nsenter`, for the LAN between the sessions. Never a blocker:
/// without them a session starts and streams, and LAN games in it find no
/// other session. INFO only while no session would join.
pub(super) fn session_lan(env: &Env) -> Finding {
    let joins = match env.config() {
        Ok(cfg) => cfg.host.session_lan && cfg.sandboxes.len() > 1,
        Err(f) => return f,
    };
    let mut missing = Vec::new();
    for (program, version, package) in LAN_PROGRAMS {
        match env.ask(program, &[version]) {
            Outcome::NotFound => missing.push(format!("{program} (package {package})")),
            Outcome::NoAnswer => {
                return Finding::unknown_optional(format!("{program} gave no answer"));
            }
            Outcome::Ran { .. } => {}
        }
    }
    if missing.is_empty() {
        return Finding::ok(if joins {
            "ip and nsenter present"
        } else {
            "ip and nsenter present; no session joins a LAN (one sandbox, or session_lan off)"
        });
    }
    let text = format!(
        "{} not found: sessions run, but LAN games in them do not find each other",
        missing.join(" and ")
    );
    if joins {
        Finding::warn(text).without_fix()
    } else {
        Finding::info(text)
    }
}

/// The vendor of the GPU a start would use.
fn vendor(env: &Env) -> Vendor {
    gpu::vendor_at(env.ctx, &env.host.path("/sys"))
}

fn vendor_name(v: Vendor) -> &'static str {
    match v {
        Vendor::Nvidia => "NVIDIA",
        Vendor::Amd => "AMD",
        Vendor::Intel => "Intel",
        Vendor::Unknown => "unknown",
    }
}

/// A start refuses an unknown vendor (`gpu_unknown`) instead of guessing
/// the NVIDIA flags.
pub(super) fn gpu_vendor(env: &Env) -> Finding {
    let v = vendor(env);
    if v == Vendor::Unknown {
        return Finding::fail(
            "no GPU of a known vendor under /sys/class/drm; set PODSTAGE_GPU_VENDOR to nvidia, amd or intel",
        )
        .without_fix();
    }
    let overridden = env
        .ctx
        .paths
        .gpu_vendor_override
        .as_deref()
        .is_some_and(|name| matches!(name, "nvidia" | "amd" | "intel"));
    if overridden {
        Finding::ok(format!("{} (PODSTAGE_GPU_VENDOR)", vendor_name(v)))
    } else {
        Finding::ok(vendor_name(v))
    }
}

/// The session generates its own CDI spec with `nvidia-ctk`; the system's
/// spec alone carries the device-node hook that breaks a nested sandbox.
pub(super) fn nvidia_cdi(env: &Env) -> Finding {
    match vendor(env) {
        Vendor::Unknown => return Finding::info("not checked, no GPU vendor known"),
        Vendor::Nvidia => {}
        _ => return Finding::ok("not needed, this GPU uses /dev/dri directly"),
    }
    match env.ask("nvidia-ctk", &["--version"]) {
        Outcome::NoAnswer => Finding::unknown("nvidia-ctk gave no answer"),
        Outcome::Ran { status: 0, .. } => Finding::ok(
            "nvidia-ctk present, a session generates its own spec without the device-node hook",
        ),
        Outcome::Ran { status, .. } => {
            Finding::fail(format!("nvidia-ctk --version failed (exit {status})"))
        }
        Outcome::NotFound => {
            if env.host.path("/etc/cdi/nvidia.yaml").exists() {
                Finding::warn(
                    "nvidia-ctk not found, only the system CDI spec exists: it carries the device-node hook that breaks nested sandboxes in a session",
                )
            } else {
                Finding::fail("nvidia-ctk not found, no CDI spec can be generated for the GPU")
            }
        }
    }
}

/// Whether a render node exists in `/dev/dri`; None when the folder cannot
/// be listed for another reason than its absence.
fn render_node(env: &Env) -> Option<bool> {
    match fs::read_dir(env.host.path("/dev/dri")) {
        Ok(entries) => Some(
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("renderD")),
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

pub(super) fn gpu_encoder(env: &Env) -> Finding {
    let v = vendor(env);
    match v {
        Vendor::Unknown => Finding::info("not checked, no GPU vendor known"),
        Vendor::Amd | Vendor::Intel => {
            let name = vendor_name(v);
            match render_node(env) {
                None => Finding::unknown("/dev/dri cannot be listed"),
                Some(false) => Finding::fail(format!(
                    "{name} GPU detected but no render node in /dev/dri"
                )),
                Some(true) => Finding::ok(format!("{name} GPU, render node found")),
            }
        }
        Vendor::Nvidia => match env.ask(
            "nvidia-smi",
            &["--query-gpu=name,driver_version", "--format=csv,noheader"],
        ) {
            Outcome::NotFound => {
                Finding::warn("nvidia-smi not found (non-NVIDIA GPU or driver issue)")
            }
            Outcome::NoAnswer => Finding::unknown("nvidia-smi gave no answer"),
            Outcome::Ran { status: 0, out, .. } if !out.trim().is_empty() => {
                Finding::ok(out.lines().next().unwrap_or_default().trim())
            }
            Outcome::Ran { status, .. } => {
                Finding::warn(format!("nvidia-smi gave nothing usable (exit {status})"))
            }
        },
    }
}

/// The concurrent Vulkan Video encode sessions the GeForce driver allows,
/// system-wide: a session past them gets no stream.
const GEFORCE_ENCODES: u32 = 12;

/// The GPU, its VRAM and `host.max_sessions`, so a person sees what the
/// limit is set against: every session encodes its own stream and holds
/// its own frames. INFO only, but a GeForce with `max_sessions` above
/// [`GEFORCE_ENCODES`] warns: the session past that limit starts and
/// never streams. No fix, it is a setting.
pub(super) fn session_capacity(env: &Env) -> Finding {
    let max = match env.config() {
        Ok(cfg) => cfg.host.max_sessions,
        Err(f) => return f,
    };
    let (gpu, vram) = match vendor(env) {
        Vendor::Unknown => {
            return Finding::info(format!("max_sessions {max}; no GPU vendor known"));
        }
        Vendor::Nvidia => match env.ask(
            "nvidia-smi",
            &["--query-gpu=name,memory.total", "--format=csv,noheader"],
        ) {
            Outcome::NoAnswer => return Finding::unknown_optional("nvidia-smi gave no answer"),
            Outcome::Ran { status: 0, out, .. } => {
                let first = out.lines().next().unwrap_or_default().trim();
                match first.rsplit_once(',') {
                    Some((name, mem)) if !name.trim().is_empty() => {
                        (name.trim().to_owned(), Some(mem.trim().to_owned()))
                    }
                    _ => return Finding::unknown_optional("nvidia-smi gave nothing usable"),
                }
            }
            _ => return Finding::unknown_optional("nvidia-smi gave nothing usable"),
        },
        v => (format!("{} GPU", vendor_name(v)), vram_of(env, v)),
    };
    let text = format!(
        "{gpu}, {} VRAM, max_sessions {max}",
        vram.as_deref().unwrap_or("unknown")
    );
    if gpu.contains("GeForce") && max > GEFORCE_ENCODES {
        return Finding::warn(format!(
            "{text}: the GeForce driver encodes at most {GEFORCE_ENCODES} streams at once, a session past them gets no stream"
        ))
        .without_fix();
    }
    Finding::info(text)
}

/// The VRAM of the first card of vendor `v` that reports it
/// (`mem_info_vram_total`, amdgpu's), in MiB as `nvidia-smi` says it.
fn vram_of(env: &Env, v: Vendor) -> Option<String> {
    let drm = env.host.path("/sys/class/drm");
    let mut cards: Vec<PathBuf> = fs::read_dir(drm)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.strip_prefix("card")
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .collect();
    cards.sort();
    cards.into_iter().find_map(|card| {
        let device = card.join("device");
        let id = fs::read_to_string(device.join("vendor")).ok()?;
        if gpu::vendor_of_pci(id.trim()) != Some(v) {
            return None;
        }
        let bytes: u64 = fs::read_to_string(device.join("mem_info_vram_total"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        Some(format!("{} MiB", bytes >> 20))
    })
}

/// ntsync gives Proton in-kernel NT sync primitives. Optional: a session
/// runs without it, so no verdict here is worse than `info`.
pub(super) fn ntsync(env: &Env) -> Finding {
    let node = env.host.path("/dev/ntsync");
    if node.exists() {
        return if may(&node, Access::READ_OK | Access::WRITE_OK) {
            Finding::ok("/dev/ntsync usable, Proton uses ntsync")
        } else {
            Finding::info(
                "/dev/ntsync not writable for this user, Proton falls back to fsync/esync",
            )
        };
    }
    match env.ask("modinfo", &["-n", "ntsync"]) {
        Outcome::NoAnswer => Finding::unknown_optional("modinfo gave no answer"),
        Outcome::NotFound => Finding::unknown_optional("modinfo is not installed"),
        Outcome::Ran { status: 0, out, .. } if !out.trim().is_empty() => {
            Finding::info("ntsync module present but not loaded, Proton falls back to fsync/esync")
                .with_fix()
        }
        _ => {
            Finding::info("no ntsync in this kernel (needs 6.14 or newer), Proton uses fsync/esync")
        }
    }
}

/// Where a login screen finds the desktop sessions of a host.
const SESSION_DIRS: [&str; 6] = [
    "/usr/share/wayland-sessions",
    "/usr/share/xsessions",
    "/usr/local/share/wayland-sessions",
    "/usr/local/share/xsessions",
    "/run/current-system/sw/share/wayland-sessions",
    "/run/current-system/sw/share/xsessions",
];

/// The host has a desktop somebody could log in to; a server has none.
pub fn has_desktop(host: &Host) -> bool {
    SESSION_DIRS
        .iter()
        .filter_map(|dir| fs::read_dir(host.path(dir)).ok())
        .flat_map(|entries| entries.flatten())
        .any(|e| e.path().extension().is_some_and(|x| x == "desktop"))
}

/// The desktop Steam install, which sandboxes share their games with. An
/// unreadable library is no short list: it is "could not look". A host
/// without a desktop session cannot have one and misses nothing: its
/// sandboxes install their games themselves, or share the host's own
/// library, which has a row of its own (`library`) and is not counted
/// here.
pub(super) fn steam(env: &Env) -> Finding {
    let found = match libraries::host(env.ctx) {
        Ok(found) => found,
        Err(e) => {
            return Finding::unknown(format!(
                "the desktop Steam cannot be located ({})",
                e.code.as_str()
            ));
        }
    };
    let Some(root) = &found.steam_root else {
        let no_steam_used = env
            .config()
            .is_ok_and(|c| !c.sandboxes.is_empty() && c.sandboxes.iter().all(|s| !s.steam));
        return if no_steam_used {
            Finding::info("no Steam install; no sandbox uses Steam")
        } else if found.shared.is_some() {
            Finding::info("no desktop Steam; the sandboxes share this host's own Steam library")
        } else if !has_desktop(env.host) {
            Finding::info("no desktop on this host, so no desktop Steam to share games with")
        } else {
            Finding::fail("no Steam install found")
        };
    };
    let desktops = |path: &Path| !found.is_shared(path);
    let unreadable = found.unreadable.iter();
    let unreadable = unreadable.filter(|u| desktops(&u.path)).count();
    if unreadable > 0 {
        return Finding::unknown(format!(
            "{unreadable} Steam file(s) or folder(s) cannot be read, the game list may be short"
        ));
    }
    let n = found.folders.iter().filter(|l| desktops(&l.path)).count();
    let mut detail = format!(
        "{} ({n} librar{})",
        env.show(root),
        if n == 1 { "y" } else { "ies" }
    );
    let missing = found.missing.iter().filter(|m| desktops(&m.path)).count();
    if missing > 0 {
        detail.push_str(&format!(", {missing} missing"));
    }
    Finding::ok(detail)
}

/// The menu and autostart entries start a file that exists: a launcher
/// that moved fails silently at login or on a click. An entry that starts
/// another podstage install that exists is that install's, not broken:
/// said, and left to the person. An unreadable record of the AppImage's
/// move is logged: this install is then judged by the path it was started
/// from.
pub(super) fn desktop_entries(env: &Env) -> Finding {
    let paths = &env.ctx.paths;
    desktop::log_unreadable_move(paths);
    let install = Install::of(paths);
    let entries = [
        ("autostart", desktop::autostart_path(paths)),
        ("menu", desktop::menu_path(paths)),
    ];
    let mut starts = Vec::new();
    let mut other = None;
    let mut old_autostart = None;
    for (label, path) in entries {
        let Some(path) = path else { continue };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Finding::unknown(format!("the {label} entry cannot be read")),
        };
        let Some(launcher) = desktop::entry_launcher(&text) else {
            continue;
        };
        let launcher = PathBuf::from(launcher);
        // A bare name is found on the search path; that is not judged here.
        if launcher.is_absolute() {
            match launcher.try_exists() {
                Ok(true) => {}
                Ok(false) => {
                    return Finding::warn(format!(
                        "{label} starts {}, which is gone",
                        env.show(&launcher)
                    ));
                }
                Err(_) => {
                    return Finding::unknown(format!(
                        "the launcher of the {label} entry cannot be looked at"
                    ));
                }
            }
        }
        match install.starts(&launcher) {
            Starts::Other => {
                other.get_or_insert((label, env.show(&launcher)));
            }
            Starts::This if label == "autostart" => old_autostart = Some(env.show(&launcher)),
            _ => {}
        }
        starts.push(env.show(&launcher));
    }
    // No form of an autostart entry starts the tray: login start is the
    // unit's tray mark, and the refresh moves the entry there.
    if let Some(shown) = old_autostart {
        return Finding::warn(format!(
            "an autostart entry starts {shown}; login start belongs to the unit's tray mark"
        ));
    }
    if let Some((label, shown)) = other {
        return Finding::info(format!("{label} starts another podstage install ({shown})"));
    }
    match starts.first() {
        None => Finding::ok("no entries installed"),
        Some(first) => Finding::ok(format!("entries start {first}")),
    }
}
