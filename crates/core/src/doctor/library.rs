//! The row of this host's own Steam library (`steam::shared`). A host
//! without one has no such row.

use rustix::fs::Access;

use super::{Env, Finding, may, size_text};
use crate::fsx;
use crate::steam::libraries;
use crate::steam::shared::{self, SPARE_BYTES};

/// The host has the folder, or the config names one.
pub(super) fn present(env: &Env) -> bool {
    env.config()
        .is_ok_and(|cfg| shared::folder(env.ctx, cfg).is_some())
}

/// Whether podstage can install into the folder: it is there, no library
/// of the desktop Steam, writable and has space left. A folder whose drive
/// is away is a warning: its games are missing, the shares stay.
pub(super) fn folder(env: &Env) -> Finding {
    let cfg = match env.config() {
        Ok(cfg) => cfg,
        Err(finding) => return finding,
    };
    let Some(folder) = shared::folder(env.ctx, cfg) else {
        return Finding::ok("this host has no Steam library of its own");
    };
    let name = env.show(&folder);
    if let Err(e) = shared::place(env.ctx, cfg) {
        // Named for its field: the folder is the desktop's. Anything else
        // is a read that failed.
        return match e.extra.contains_key("fields") {
            true => Finding::fail(format!("{name} {}", shared::OF_DESKTOP)),
            false => Finding::unknown("the desktop Steam's folders cannot be read"),
        };
    }
    let libs = match libraries::host(env.ctx) {
        Ok(libs) => libs,
        Err(e) => {
            return Finding::unknown(format!("{name} cannot be read ({})", e.code.as_str()));
        }
    };
    if let Some(missing) = libs.missing.iter().find(|m| libs.is_shared(&m.path)) {
        return Finding::warn(format!(
            "{name} is missing ({}): its games cannot be played until its drive is back",
            missing.why
        ));
    }
    if libs
        .unreadable
        .iter()
        .any(|u| u.library && libs.is_shared(&u.path))
    {
        return Finding::unknown(format!("{name} cannot be read"));
    }
    let steamapps = folder.join("steamapps");
    if !may(&steamapps, Access::WRITE_OK | Access::EXEC_OK) {
        return Finding::fail(format!(
            "{name} cannot be written: no game can be installed, updated or removed"
        ));
    }
    let apps = libs.folders.iter().filter(|l| libs.is_shared(&l.path));
    let games = apps.flat_map(|l| &l.apps).filter(|a| !a.is_tool).count();
    let free = match fsx::free(&steamapps) {
        Ok(free) => free,
        Err(e) => {
            log::warn!("doctor: the free space of the Steam library: {e}");
            return Finding::unknown(format!("the free space of {name} cannot be read"));
        }
    };
    let detail = format!(
        "{name} ({games} game{}, {} free)",
        if games == 1 { "" } else { "s" },
        size_text(free)
    );
    match free < SPARE_BYTES {
        true => Finding::warn(format!("{detail}: too little to install a game")),
        false => Finding::ok(detail),
    }
}
