//! The folders a sandbox root, a sandbox HOME and this host's own Steam
//! library must never be: one rule each, used by the config's validation (load and write) and by every
//! operation that takes a folder in. A path counts as written (`..`
//! folded, [`paths::normalize`]) and resolved ([`paths::resolve`]), the
//! guarded folders too, so neither a `..` nor a link reaches one.
//!
//! Delete with data removes a HOME, and a HOME is `<root>/<name>` unless
//! set: a root at a folder that holds anything else turns a sandbox named
//! like an entry there into that entry (a root at the data folder and a
//! sandbox `saves` deletes every vault). Messages never name the folder:
//! they reach devices.

use std::path::{Path, PathBuf};

use crate::paths::{self, Paths};

/// Host folders that hold the system, with everything below them.
/// `/run/media` is the exception (removable drives mount there).
pub const SYSTEM_TREES: [&str; 18] = [
    "/usr",
    "/etc",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/boot",
    "/root",
    "/var/run",
    "/var/lock",
    "/var/lib",
    "/sysroot",
    "/ostree",
];

/// Host folders that hold user data below them (homes below `/var` on
/// image-based systems, drives below `/mnt`): only the folder itself is a
/// system folder.
pub const SYSTEM_ROOTS: [&str; 8] = [
    "/", "/home", "/var", "/opt", "/mnt", "/media", "/srv", "/tmp",
];

/// Below `/run`, where removable drives mount.
pub const REMOVABLE: &str = "/run/media";

/// Folders whose entries are mounted drives, and each user's folder in
/// [`REMOVABLE`]: a root there turns a sandbox named like a drive into
/// that drive, which a delete with data empties.
const MOUNT_BASES: [&str; 4] = [REMOVABLE, "/var/mnt", "/mnt", "/media"];

/// Folders the system empties at boot or on a timer, with everything
/// below them (`/run/media` aside): sandboxes there are lost.
const VOLATILE: [&str; 4] = ["/tmp", "/var/tmp", "/dev/shm", "/run"];

/// A HOME at or above the host home holds the desktop Steam's own
/// folders: the sandbox's Steam would run on them.
pub const OVER_HOME: &str = "must not be the home directory or a folder above it: \
                             the sandbox would run on the desktop Steam's own folders";

/// `path` as written (`..` folded) and resolved.
pub fn spellings(path: &Path) -> [PathBuf; 2] {
    [paths::normalize(path), paths::resolve(path)]
}

/// True when a spelling of `a` is a spelling of `b` or a folder above it.
pub fn holds(a: &[PathBuf; 2], b: &Path) -> bool {
    let b = spellings(b);
    a.iter().any(|x| b.iter().any(|y| y.starts_with(x)))
}

/// True when a spelling of `a` is a spelling of `b` or lies in it.
pub fn within(a: &[PathBuf; 2], b: &Path) -> bool {
    let b = spellings(b);
    a.iter().any(|x| b.iter().any(|y| x.starts_with(y)))
}

/// True when a spelling of `path` is a system root or lies in a system
/// tree outside `/run/media`.
pub fn is_system(path: &Path) -> bool {
    spellings(path).iter().any(|p| system_spelling(p))
}

fn system_spelling(p: &Path) -> bool {
    SYSTEM_ROOTS.iter().any(|r| p == Path::new(r))
        || (SYSTEM_TREES.iter().any(|t| p.starts_with(t)) && !p.starts_with(REMOVABLE))
}

fn mount_base(p: &Path) -> bool {
    MOUNT_BASES.iter().any(|b| p == Path::new(b)) || p.parent() == Some(Path::new(REMOVABLE))
}

fn volatile_spelling(p: &Path) -> bool {
    VOLATILE.iter().any(|v| p.starts_with(v)) && !p.starts_with(REMOVABLE)
}

/// Where a spelling lies against the data folder: in its homes, in the
/// rest of it (the stores), or outside.
#[derive(PartialEq)]
enum InData {
    Homes,
    Stores,
    Outside,
}

fn in_data(paths: &Paths, p: &Path) -> InData {
    let at = |dir: &Path| spellings(dir).iter().any(|d| p.starts_with(d));
    if at(&paths.data_dir.join("homes")) {
        InData::Homes
    } else if at(&paths.data_dir) {
        InData::Stores
    } else {
        InData::Outside
    }
}

const STORES: &str = "must not lie in podstage's data folder outside its homes folder: \
                      the other folders there are podstage's own stores";

/// Why `root` cannot be the sandbox root; None when it can. Refused: `/`,
/// the host home or a folder above it, the config or data folder or a
/// folder above either, a folder in the config folder, a folder in the
/// data folder other than `<data>/homes` and below, a folder drives mount
/// in (`/mnt`, `/media`, `/var/mnt`, `/run/media` and a user's folder in
/// it; a folder on a drive passes), a folder the system empties, and a
/// system folder or one in it. Each spelling is judged on
/// its own, so a link does not carry a folder past a rule. A spelling at
/// or below `<data>/homes` passes the last two: the data folder's place
/// is the XDG setting's, which this rule does not judge.
pub fn root_problem(paths: &Paths, root: &Path) -> Option<&'static str> {
    let r = spellings(root);
    if r.iter().any(|p| p.parent().is_none()) {
        return Some("must not be the root folder");
    }
    if paths.home.as_deref().is_some_and(|h| holds(&r, h)) {
        return Some(
            "must not be the home directory or a folder above it: a sandbox named like \
             a folder there would be that folder",
        );
    }
    if holds(&r, &paths.config_dir) || within(&r, &paths.config_dir) {
        return Some("must not be, lie in or hold podstage's config folder");
    }
    if holds(&r, &paths.data_dir) {
        return Some("must not be podstage's data folder or a folder above it");
    }
    for p in &r {
        if mount_base(p) {
            return Some(
                "must not be a folder drives mount in (/mnt, /media, /var/mnt, /run/media and \
                 a user's folder there): a sandbox named like a drive would be that drive",
            );
        }
        match in_data(paths, p) {
            InData::Homes => continue,
            InData::Stores => return Some(STORES),
            InData::Outside => {}
        }
        if volatile_spelling(p) {
            return Some(
                "must not be or lie in a folder the system empties \
                 (/tmp, /var/tmp, /dev/shm, /run)",
            );
        }
        if system_spelling(p) {
            return Some("must not be or lie in a system folder");
        }
    }
    None
}

/// Why `folder` cannot be this host's own Steam library
/// (`host.steam_library`); None when it can. Refused: `/`, the host home or
/// a folder above it, a folder that is, lies in or holds the config folder,
/// the data folder or a folder above it, a folder in the data folder other
/// than the default one and below, a folder drives mount in, a folder the
/// system empties, and a system folder or one in it. Each spelling is judged
/// on its own. A spelling at or below the default folder passes the last
/// three: the data folder's place is the XDG setting's.
pub fn library_problem(paths: &Paths, folder: &Path) -> Option<&'static str> {
    let f = spellings(folder);
    if f.iter().any(|p| p.parent().is_none()) {
        return Some("must not be the root folder");
    }
    if paths.home.as_deref().is_some_and(|h| holds(&f, h)) {
        return Some("must not be the home directory or a folder above it");
    }
    if holds(&f, &paths.config_dir) || within(&f, &paths.config_dir) {
        return Some("must not be, lie in or hold podstage's config folder");
    }
    if holds(&f, &paths.data_dir) {
        return Some("must not be podstage's data folder or a folder above it");
    }
    let default = spellings(&paths.default_steam_library());
    for p in &f {
        if default.iter().any(|d| p.starts_with(d)) {
            continue;
        }
        if in_data(paths, p) != InData::Outside {
            return Some(
                "must not lie in podstage's data folder outside its steam-library folder: \
                 the other folders there are podstage's own stores",
            );
        }
        if mount_base(p) {
            return Some(
                "must not be a folder drives mount in (/mnt, /media, /var/mnt, /run/media and \
                 a user's folder there); a folder on a drive can be one",
            );
        }
        if volatile_spelling(p) {
            return Some(
                "must not be or lie in a folder the system empties \
                 (/tmp, /var/tmp, /dev/shm, /run)",
            );
        }
        if system_spelling(p) {
            return Some("must not be or lie in a system folder");
        }
    }
    None
}

/// Why `folder` cannot be this host's own Steam library beside the sandbox
/// root or HOME `homes`: games and a sandbox's files in one folder, where a
/// delete of the sandbox or a move of the root takes the games with it.
pub fn library_over(folder: &Path, homes: &Path) -> Option<&'static str> {
    let f = spellings(folder);
    (holds(&f, homes) || within(&f, homes))
        .then_some("must not be, lie in or hold the folder of the sandboxes or a sandbox's HOME")
}

/// Why `home` cannot be a sandbox HOME; None when it can. Refused: `/`,
/// the host home or a folder above it, a folder that is, lies in or holds
/// the config folder, the data folder or a folder above it, a folder
/// whose spelling, written or resolved, lies in the data folder outside
/// `<data>/homes` (the stores: vaults, overlay storage, runtime state),
/// and, as for the root ([`root_problem`]), a folder drives mount in and
/// a system folder or one in it; a spelling at or below `<data>/homes`
/// passes the last. A hand-written HOME that is such a folder would
/// otherwise load, and a delete with data would stand before it with only
/// its own checks. A folder the system empties is not refused here: it
/// loses the sandbox at the next boot, nothing beside it.
pub fn home_problem(paths: &Paths, home: &Path) -> Option<&'static str> {
    let h = spellings(home);
    if paths.home.as_deref().is_some_and(|host| holds(&h, host)) {
        return Some(OVER_HOME);
    }
    if h.iter().any(|p| p.parent().is_none()) {
        return Some("must not be the root folder");
    }
    if holds(&h, &paths.config_dir) || within(&h, &paths.config_dir) {
        return Some("must not be, lie in or hold podstage's config folder");
    }
    if holds(&h, &paths.data_dir) {
        return Some("must not be podstage's data folder or a folder above it");
    }
    if h.iter().any(|p| in_data(paths, p) == InData::Stores) {
        return Some(STORES);
    }
    for p in &h {
        if mount_base(p) {
            return Some(
                "must not be a folder drives mount in (/mnt, /media, /var/mnt, /run/media and \
                 a user's folder there)",
            );
        }
        if in_data(paths, p) == InData::Homes {
            continue;
        }
        if system_spelling(p) {
            return Some("must not be or lie in a system folder");
        }
    }
    None
}
