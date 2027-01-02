//! The fixes the checks name: ids and flags. What each does is the setup
//! module's; the table pins what the doctor promises.

/// A fix a check names: its id, whether it runs as root (one staged shell
/// line through `pkexec`), whether "fix all" runs it, and whether a person
/// may mark it done by hand (`setup.applied` with the check id). What each
/// must do is the contract of the setup module; the ids and flags are
/// pinned here.
///
/// `by_hand` is for a fix whose effect the doctor cannot read back (ufw's
/// rule list is root-only): its commands may run outside podstage, and the
/// mark is what the check reads then. The row's `fix_by_hand` and the
/// setup's acceptance of a mark both come from this flag; a surface keeps
/// no list of such checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fix {
    pub id: &'static str,
    pub root: bool,
    pub all: bool,
    pub by_hand: bool,
}

/// Stages the udev rule and the modules file, installs both, removes the
/// rule of podstage 0.11 and older when podstage wrote all of it, reloads
/// udev, loads the modules and triggers the static nodes `uinput`, `uhid`
/// and `cuse`.
pub const UDEV_INSTALL: Fix = Fix {
    id: "udev.install",
    root: true,
    all: true,
    by_hand: false,
};
/// Opens the ports (or the mDNS service) the check found closed, in
/// firewalld or ufw; see [`super::firewall::gaps_on`]. A ufw fix is recorded in
/// `data_dir/ufw-fix.json` once it ran, which the checks read; run by hand,
/// it is marked done the same way (`by_hand`).
pub const FIREWALL_OPEN: Fix = Fix {
    id: "firewall.open",
    root: true,
    all: true,
    by_hand: true,
};
/// Loads the `ntsync` module now and at boot. Optional: not in fix all.
pub const NTSYNC_LOAD: Fix = Fix {
    id: "ntsync.load",
    root: true,
    all: false,
    by_hand: false,
};
/// Enables and starts `avahi-daemon.service`. Not in fix all.
pub const AVAHI_ENABLE: Fix = Fix {
    id: "avahi.enable",
    root: true,
    all: false,
    by_hand: false,
};
/// Builds the session image in process, with progress. Long: not in fix
/// all.
pub const IMAGE_BUILD: Fix = Fix {
    id: "image.build",
    root: false,
    all: false,
    by_hand: false,
};
/// Fetches NVIDIA's graphics libraries for a driver that came without them
/// (`setup::nvidia`). A download of someone else's software under their
/// licence: only the press on this one fix is the owner's agreement, so
/// never in fix all.
pub const NVIDIA_FETCH: Fix = Fix {
    id: "nvidia.fetch",
    root: false,
    all: false,
    by_hand: false,
};
/// Removes the superseded builds of the session image
/// (`podman::image::prune`; refused while a session runs). Not in fix all.
pub const IMAGE_PRUNE: Fix = Fix {
    id: "image.prune",
    root: false,
    all: false,
    by_hand: false,
};
/// Writes the user unit, reloads the user manager and enables it as the
/// LAN setting asks; an autostart entry of this install becomes its tray
/// mark.
pub const UNIT_INSTALL: Fix = Fix {
    id: "unit.install",
    root: false,
    all: true,
    by_hand: false,
};
/// `loginctl enable-linger` for the user.
pub const LINGER_ENABLE: Fix = Fix {
    id: "linger.enable",
    root: false,
    all: true,
    by_hand: false,
};
/// Rewrites the menu entry to the launcher that runs now (`open`) and turns
/// an autostart entry of this install into the unit's tray mark.
pub const DESKTOP_REFRESH: Fix = Fix {
    id: "desktop.refresh",
    root: false,
    all: true,
    by_hand: false,
};
/// Disables and stops `podstage-web.service` of the older version
/// (`systemctl --user disable --now`). Removes no file; never in fix all.
pub const OLD_UNIT_DISABLE: Fix = Fix {
    id: "old-unit.disable",
    root: false,
    all: false,
    by_hand: false,
};

/// Removes the images of an older version that `old-images` lists:
/// `podman image rm` without force for each. A refusal for an image a
/// container still uses is reported, never overridden. Not in fix all.
pub const OLD_IMAGES_REMOVE: Fix = Fix {
    id: "old-images.remove",
    root: false,
    all: false,
    by_hand: false,
};
