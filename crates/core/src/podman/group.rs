//! The group a session's input devices are opened with.
//!
//! A session's gamepads belong to root. The session opens them through an
//! access entry for one group that exists only in its container: number
//! [`CONTAINER_GID`] there, on the host a number of the user's range in
//! `/etc/subgid` ([`host_gid`]). No program of the desktop is in it, so the
//! desktop Steam of the same user is refused. `podman run --group-add`
//! gives it to every process of the container, a `podman exec` and an app
//! sandbox in it included; the udev rule (`setup::udev`) grants it on the
//! devices. Rule and container hold one number only while both come from
//! here: with two, a session has no gamepad, silently.

use std::time::Duration;

use serde::Deserialize;

use super::calls::{answer, decode};
use crate::error::Result;
use crate::run::{Cmd, Ctx};

/// The group's number in the container. It names no group of the image,
/// lies in every range podman accepts (65536 ids by default), and the
/// installed rule holds what it maps to: another number here needs the
/// root step again on every host.
pub const CONTAINER_GID: u32 = 2900;

/// The question whose answer [`Mapping`] reads, with the rest of podman's
/// facts a start needs.
pub(super) const INFO_ARGS: [&str; 3] = ["info", "--format", "json"];

const INFO_TIMEOUT: Duration = Duration::from_secs(15);

/// One line of podman's rootless group map, as `podman info` names it:
/// `size` ids from `container_id` on are the host's from `host_id` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Range {
    pub container_id: u32,
    pub host_id: u32,
    pub size: u32,
}

/// `idMappings` of `podman info`. None or empty for a podman without a
/// map (run as root).
#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct Mapping {
    #[serde(default)]
    gidmap: Option<Vec<Range>>,
}

impl Mapping {
    /// [`host_gid`] for the group this process runs with, podman's too.
    pub(super) fn host_gid(&self) -> Option<u32> {
        host_gid(
            self.gidmap.as_deref().unwrap_or_default(),
            rustix::process::getgid().as_raw(),
        )
    }
}

/// The host's number of [`CONTAINER_GID`] in a `--userns=keep-id`
/// container of a user with the main group `own`, `map` being podman's
/// rootless map. keep-id gives `own` its own number and moves the ids
/// below it up by one, so the container's number N is N + 1 of `map` below
/// `own` and N above it. None when the map does not reach it (no range in
/// `/etc/subgid`, or a short one) and for `own` itself: podman refuses a
/// start with a group it cannot map, and the user's own group would open
/// the devices to the desktop.
pub fn host_gid(map: &[Range], own: u32) -> Option<u32> {
    let id = match CONTAINER_GID.cmp(&own) {
        std::cmp::Ordering::Less => CONTAINER_GID + 1,
        std::cmp::Ordering::Equal => return None,
        std::cmp::Ordering::Greater => CONTAINER_GID,
    };
    map.iter()
        .find_map(|r| {
            let at = id.checked_sub(r.container_id).filter(|at| *at < r.size)?;
            r.host_id.checked_add(at)
        })
        .filter(|gid| *gid != own && *gid != 0)
}

/// Asks podman for [`host_gid`]. An error is podman's silence or an answer
/// that does not decode, never "no range".
pub fn asked(ctx: &Ctx) -> Result<Option<u32>> {
    #[derive(Deserialize)]
    struct Info {
        host: Option<Host>,
    }
    #[derive(Deserialize)]
    struct Host {
        #[serde(rename = "idMappings")]
        id_mappings: Option<Mapping>,
    }
    let cmd = Cmd::new("podman").args(INFO_ARGS).timeout(INFO_TIMEOUT);
    let info: Info = decode(&cmd, &answer(ctx, &cmd)?)?;
    Ok(info
        .host
        .and_then(|h| h.id_mappings)
        .and_then(|m| m.host_gid()))
}
