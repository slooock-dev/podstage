//! The table of checks: id, label, group and fix of each.

use podstage_proto::api::CheckGroup;

use super::*;

const fn check(
    id: &'static str,
    name: &'static str,
    group: CheckGroup,
    run: fn(&Env) -> Finding,
    fix: Option<Fix>,
) -> Check {
    Check {
        id,
        name,
        group,
        run,
        fix,
        only: None,
    }
}

use CheckGroup::{Host as H, Streaming as S, Web as W};

/// Every check, in the order the Setup page works through them: the host
/// first, then what streams, then the web service.
pub const CHECKS: &[Check] = &[
    check("podman", crate::tr_key!("podman"), H, host::podman, None),
    check("pasta", crate::tr_key!("pasta"), H, host::pasta, None),
    check(
        "session-lan",
        crate::tr_key!("session LAN"),
        H,
        host::session_lan,
        None,
    ),
    check(
        "nvidia-cdi",
        crate::tr_key!("nvidia cdi"),
        H,
        host::nvidia_cdi,
        None,
    ),
    Check {
        only: Some(nvidia::lacks),
        ..check(
            "nvidia-graphics",
            crate::tr_key!("nvidia graphics"),
            H,
            nvidia::graphics,
            Some(NVIDIA_FETCH),
        )
    },
    check(
        "gpu-vendor",
        crate::tr_key!("gpu vendor"),
        H,
        host::gpu_vendor,
        None,
    ),
    check(
        "gpu-encoder",
        crate::tr_key!("gpu/encoder"),
        H,
        host::gpu_encoder,
        None,
    ),
    check(
        "session-capacity",
        crate::tr_key!("session capacity"),
        H,
        host::session_capacity,
        None,
    ),
    check(
        "cpu-weight",
        crate::tr_key!("cpu weight"),
        H,
        host::cpu_weight,
        None,
    ),
    check(
        "ntsync",
        crate::tr_key!("ntsync"),
        H,
        host::ntsync,
        Some(NTSYNC_LOAD),
    ),
    check("steam", crate::tr_key!("steam"), H, host::steam, None),
    Check {
        only: Some(library::present),
        ..check(
            "steam-library",
            crate::tr_key!("steam library"),
            H,
            library::folder,
            None,
        )
    },
    check(
        "setfacl",
        crate::tr_key!("setfacl"),
        H,
        input::setfacl,
        None,
    ),
    check(
        "udev-rules",
        crate::tr_key!("udev rules"),
        H,
        input::udev_rules,
        Some(UDEV_INSTALL),
    ),
    check(
        "uinput",
        crate::tr_key!("uinput"),
        H,
        input::uinput,
        Some(UDEV_INSTALL),
    ),
    check(
        "uhid",
        crate::tr_key!("uhid"),
        H,
        input::uhid,
        Some(UDEV_INSTALL),
    ),
    check(
        "cuse",
        crate::tr_key!("cuse"),
        H,
        input::cuse,
        Some(UDEV_INSTALL),
    ),
    check(
        "image",
        crate::tr_key!("image"),
        H,
        image::image,
        Some(IMAGE_BUILD),
    ),
    check(
        "stream-encoder",
        crate::tr_key!("stream encoder"),
        H,
        image::stream_encoder,
        None,
    ),
    check(
        "stale-images",
        crate::tr_key!("stale images"),
        H,
        image::stale_images,
        Some(IMAGE_PRUNE),
    ),
    check(
        "old-images",
        crate::tr_key!("old images"),
        H,
        old::old_images,
        Some(OLD_IMAGES_REMOVE),
    ),
    check(
        "non-steam-games",
        crate::tr_key!("non-Steam games"),
        H,
        games::non_steam_games,
        None,
    ),
    check(
        "desktop-entries",
        crate::tr_key!("desktop entries"),
        H,
        host::desktop_entries,
        Some(DESKTOP_REFRESH),
    ),
    check(
        "head-ports",
        crate::tr_key!("head ports"),
        S,
        head::head_ports,
        None,
    ),
    check(
        "host-identity",
        crate::tr_key!("host identity"),
        S,
        head::host_identity,
        None,
    ),
    check(
        "mdns-firewall",
        crate::tr_key!("mdns firewall"),
        S,
        firewall::mdns,
        Some(FIREWALL_OPEN),
    ),
    check(
        "stream-firewall",
        crate::tr_key!("stream firewall"),
        S,
        firewall::stream,
        Some(FIREWALL_OPEN),
    ),
    check(
        "discovery",
        crate::tr_key!("discovery"),
        S,
        web::discovery,
        Some(AVAHI_ENABLE),
    ),
    check(
        "web-port",
        crate::tr_key!("web port"),
        W,
        web::web_port,
        None,
    ),
    check(
        "web-firewall",
        crate::tr_key!("web firewall"),
        W,
        firewall::web,
        Some(FIREWALL_OPEN),
    ),
    check(
        "unit",
        crate::tr_key!("unit"),
        W,
        web::unit,
        Some(UNIT_INSTALL),
    ),
    check(
        "linger",
        crate::tr_key!("linger"),
        W,
        web::linger,
        Some(LINGER_ENABLE),
    ),
    check(
        "old-unit",
        crate::tr_key!("old unit"),
        W,
        old::old_unit,
        Some(OLD_UNIT_DISABLE),
    ),
];
