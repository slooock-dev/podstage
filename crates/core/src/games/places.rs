//! The places a session writes: one list for every check that must not
//! follow a link a session planted. The start's link check
//! (`podman::argv`) walks every row, bind and HOME against it, and a host
//! write (a save pair's missing host folder, an own file) walks its path
//! with no link followed below it. A folder missing here is a link they
//! follow, silently.
//!
//! A host library a `library_rw` session writes that cannot be read is no
//! folder of the list but an unjudged root ([`Writable::unjudged`]): the
//! start leaves it out and goes on, a row or bind through a link below it
//! is left out or refused ([`Writable::with_unjudged`]), a host write
//! below it is refused by where it lies, every other one goes on. A
//! session that owns the `steamapps` it writes can take its read bit and
//! keep search: the scan fails, every walk still passes. A library list
//! that cannot be read names no library, so its root is `/`: host writes
//! are refused, the start check does not take it.
//!
//! What a folder counts by: a session mounts it writable. The configured
//! sandboxes' HOMEs, the save vaults, every sandbox's writable extra
//! mounts, the host libraries' `steamapps` and the tools folder when a
//! sandbox has `library_rw`, the `steamapps` of this host's own Steam
//! library always (the run that installs games writes it), every game's
//! writable rows (prefix, lock, `:rw` mounts), and at a start that
//! session's own HOME and plain rows.
//! A row counts only where a sandbox's own row checks let it be mounted
//! ([`plain_cause`]): a folder no session mounts holds no planted link,
//! and counting one (a `/:rw` row) would refuse every link of the user
//! below it (`/home` to `/var/home`). Not counted: the folder of the
//! sandbox HOMEs, which no session mounts (each HOME in it counts), and a
//! folder no config entry and no running session names any more (a
//! removed sandbox's kept HOME, an entry since removed or set read-only).
//!
//! Also here, since the list needs them: the guarded folders no row may
//! be ([`Guards`]), the row checks every session applies, the host
//! libraries as the desktop Steam spells them, and the `/home/<user>`
//! link of the host home.

use std::cell::OnceCell;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use podstage_proto::Code;

use crate::config::folders::spellings;
use crate::config::{Config, SANDBOX_HOME, is_system_path};
use crate::error::{Error, Result};
use crate::paths::{self, Paths};
use crate::run::Ctx;
use crate::steam::{libraries, shared};

use super::model::{self, Roots};
use super::mounts::{self, Cause, HomeLink};

mod guards;
mod kept;

pub(crate) use guards::{Guards, Own};
pub use kept::KeptLibraries;

#[cfg(test)]
mod tests;

/// The answer when the host Steam's folders cannot be read in full: a
/// state of the host, named without a path.
const HOST_STEAM_UNREADABLE: &str = "the host Steam's folders cannot be read in full";

/// The answer when [`writable`] cannot be computed for a host write.
pub(crate) const WRITES_UNREAD: &str = "the folders a session writes cannot be read";

/// What [`writable`] found: the folders a session writes, and the roots
/// below which nothing can be judged.
#[derive(Debug, Clone, Default)]
pub struct Writable {
    /// Each folder as written and as it resolves.
    pub folders: Vec<PathBuf>,
    /// A host library a `library_rw` sandbox writes that could not be
    /// read: a session may have planted a link below it that no walk can
    /// see.
    pub unjudged: Vec<Unjudged>,
}

/// A root below which no host write is judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unjudged {
    /// The library's `steamapps` or the tools folder; `/` when the
    /// library list cannot be read (a library may lie anywhere).
    pub root: PathBuf,
    /// As the library scan words it.
    pub why: String,
    /// The root's [`spellings`], resolved once.
    spelled: [PathBuf; 2],
}

impl Unjudged {
    /// The reason as a fixed text, no path: for a log line.
    pub fn word(&self) -> &'static str {
        if self.root == Path::new("/") {
            "the host library list cannot be read"
        } else {
            "below a host library that cannot be read"
        }
    }

    /// Why a host write below it is refused, as a pending line words it.
    pub fn reason(&self) -> String {
        if self.root == Path::new("/") {
            format!(
                "the host library list cannot be read, no folder can be judged: {}",
                self.why
            )
        } else {
            format!(
                "below {}, a host library that cannot be read: {}",
                self.root.display(),
                self.why
            )
        }
    }
}

impl Writable {
    /// [`Writable::folders`] and every unjudged root but `/`, in both
    /// spellings: the folders the start's link check takes. A row or bind
    /// through a link below an unjudged root is left out or refused, never
    /// mounted where the link points. `/` would take every link of the
    /// user (`/home` to `/var/home`); a host write refuses it.
    pub fn with_unjudged(&self) -> Vec<PathBuf> {
        let roots = self.unjudged.iter().filter(|u| u.root != Path::new("/"));
        let mut out = self.folders.clone();
        out.extend(roots.flat_map(|u| u.spelled.iter().cloned()));
        out
    }

    /// The unjudged root that holds `path` (as given, compared with both
    /// spellings of the root), None when `path` lies below none. A host
    /// write asks with the path as written and as it walked it.
    pub fn unjudged_at(&self, path: &Path) -> Option<&Unjudged> {
        self.unjudged
            .iter()
            .find(|u| u.spelled.iter().any(|r| path.starts_with(r)))
    }
}

/// The host folders a session container of this instance can write, each
/// as written and as it resolves ([`paths::with_canonical`], once per
/// folder): the module doc's list. `this` holds the starting session's
/// own HOME and plain rows (empty for a host write before a start),
/// `libraries` the host libraries as [`host_folders`] found them, `link`
/// the host home's `/home/<user>` link. Each sandbox's entries pass its
/// own row checks ([`plain_cause`]), a game's and a library's those of one
/// sandbox at least, each path resolved once for all of them. podman
/// follows a source's links on the host: a link a container plants in one
/// of them redirects a later mount of any sandbox to wherever it points.
///
/// A host library that cannot be read while a sandbox has `library_rw` is
/// [`Writable::unjudged`]: the start leaves it out with its reason and
/// goes on; a host write below it is refused, every other one goes on.
pub(crate) fn writable(
    ctx: &Ctx,
    cfg: &Config,
    guards: &Guards,
    libraries: &HostFolders,
    link: Option<&HomeLink>,
    this: &[PathBuf],
) -> Result<Writable> {
    let spelled = |p: &Path| unaliased(paths::normalize(p), link);
    let mut found: Vec<PathBuf> = this.to_vec();
    found.push(ctx.paths.saves_dir());
    found.extend(guards.homes().map(Path::to_path_buf));
    let views: Vec<(Own, bool)> = cfg
        .sandboxes
        .iter()
        .map(|s| (guards.of_sandbox(&s.name), s.library_rw))
        .collect();
    for (s, (own, _)) in cfg.sandboxes.iter().zip(&views) {
        for entry in &s.extra_mounts {
            // An entry the sandbox's own start refuses or leaves out is
            // never mounted, so it cannot plant a link either.
            if let Ok(Some((path, true))) = extra_entry(&ctx.paths, entry) {
                let path = spelled(&path);
                if plain_cause(&path, &spellings(&path), own, link).is_none() {
                    found.push(path);
                }
            }
        }
    }
    let unjudged = if views.iter().any(|(_, rw)| *rw) {
        libraries
            .unreadable
            .iter()
            .map(|u| Unjudged {
                spelled: spellings(&u.root),
                root: u.root.clone(),
                why: u.why.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };
    // Resolved only when a sandbox may mount it: no library without a
    // `library_rw` sandbox costs a walk.
    let mounted = |path: &Path, rw_only: bool| {
        let mut views = views.iter().filter(|(_, rw)| *rw || !rw_only).peekable();
        views.peek().is_some() && {
            let p = spellings(path);
            views.any(|(own, _)| plain_cause(path, &p, own, link).is_none())
        }
    };
    if let Some(folder) = shared::folder(ctx, cfg) {
        found.push(spelled(&folder.join("steamapps")));
    }
    for lib in &libraries.paths {
        let lib = spelled(lib);
        if mounted(&lib, true) {
            found.push(lib);
        }
    }
    for game in model::all(cfg, &Roots::resolve(&ctx.paths))? {
        for row in mounts::rows(&game).into_iter().filter(|r| r.writable) {
            let path = spelled(&row.path);
            if mounted(&path, false) {
                found.push(path);
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(Writable {
        folders: paths::with_canonical(found),
        unjudged,
    })
}

/// [`writable`] for a host write: the guarded folders of `cfg`, this
/// host's `/home` link, no session of its own. A host Steam that cannot
/// be found then is `Code::Internal` ([`HOST_STEAM_UNREADABLE`]); a
/// library of it that cannot be read is [`Writable::unjudged`].
pub fn writable_here(ctx: &Ctx, cfg: &Config) -> Result<Writable> {
    writable_with(ctx, cfg, &libraries_of(ctx, cfg)?)
}

/// [`writable_here`] with the host libraries `libraries` already read
/// ([`libraries_of`]).
pub(crate) fn writable_with(ctx: &Ctx, cfg: &Config, libraries: &HostFolders) -> Result<Writable> {
    writable(
        ctx,
        cfg,
        &Guards::of(ctx, cfg)?,
        libraries,
        home_link_here(ctx).as_ref(),
        &[],
    )
}

/// The host libraries [`writable`] needs for `cfg`: read only when a
/// sandbox has `library_rw`, none otherwise. A host Steam that cannot be
/// found (no home, a root candidate that cannot be looked at) is
/// `Code::Internal` ([`HOST_STEAM_UNREADABLE`]).
pub(crate) fn libraries_of(ctx: &Ctx, cfg: &Config) -> Result<HostFolders> {
    if cfg.sandboxes.iter().any(|s| s.library_rw) {
        host_folders(ctx).map_err(|_| Error::new(Code::Internal, HOST_STEAM_UNREADABLE))
    } else {
        Ok(HostFolders::default())
    }
}

/// The host libraries a session may mount, and those that could not be
/// read.
#[derive(Debug, Default)]
pub(crate) struct HostFolders {
    pub paths: Vec<PathBuf>,
    /// The one of `paths` that is this host's own library: no session
    /// mounts it writable by `library_rw`.
    pub shared: Option<PathBuf>,
    pub unreadable: Vec<Unreadable>,
}

/// A host library or tools folder that could not be read.
#[derive(Debug)]
pub(crate) struct Unreadable {
    /// As the library scan reports it (a library, its `steamapps`, its
    /// marker, the library list).
    pub path: PathBuf,
    pub why: String,
    /// The folder a session writes below it ([`Unjudged::root`]).
    pub root: PathBuf,
}

/// Every host library's `steamapps` and the Steam root's
/// `compatibilitytools.d`, as the desktop Steam spells them. A library
/// that is gone is skipped; one that cannot be read (the listing file, a
/// library or its `steamapps`), and a compat tools folder that cannot be
/// read, is `unreadable`: never emptied, never read as gone. A manifest
/// the library scan cannot read leaves the library in the list; its game
/// is the game list's to report.
pub(crate) fn host_folders(ctx: &Ctx) -> Result<HostFolders> {
    let libs = libraries::host(ctx)?;
    let list = libs.steam_root.as_ref().map(|r| r.join(libraries::LIST));
    // The folder a session writes below what could not be read.
    let root_of = |path: &Path| {
        if list.as_deref() == Some(path) {
            PathBuf::from("/")
        } else if path.file_name() == Some(OsStr::new("steamapps")) {
            path.to_path_buf()
        } else if [libraries::MARKER, shared::MARKER]
            .iter()
            .any(|m| path.file_name() == Some(OsStr::new(m)))
        {
            path.with_file_name("steamapps")
        } else {
            path.join("steamapps")
        }
    };
    let mut out = HostFolders {
        paths: libs.folders.iter().map(|l| l.steamapps()).collect(),
        shared: libs.shared.as_ref().map(|s| s.join("steamapps")),
        unreadable: libs
            .unreadable
            .iter()
            .filter(|u| u.library)
            .map(|u| Unreadable {
                path: u.path.clone(),
                why: u.detail.clone(),
                root: root_of(&u.path),
            })
            .collect(),
    };
    if let Some(root) = &libs.steam_root {
        let tools = root.join("compatibilitytools.d");
        match fs::metadata(&tools) {
            Ok(m) if m.is_dir() => out.paths.push(tools),
            Ok(_) => {}
            Err(e) if crate::fsx::absent(&e) => {}
            Err(e) => out.unreadable.push(Unreadable {
                path: tools.clone(),
                why: e.to_string(),
                root: tools,
            }),
        }
    }
    Ok(out)
}

/// Why the folder `path` (folded, `/home/<user>` unaliased; `spelled` its
/// [`spellings`]) is no plain row of a session with the guarded folders
/// `own`; None when it is one. The checks every row passes, whoever
/// mounts it: [`writable`] counts another sandbox's writable folder only
/// when it passes them too.
pub(crate) fn plain_cause(
    path: &Path,
    spelled: &[PathBuf; 2],
    own: &Own,
    link: Option<&HomeLink>,
) -> Option<Cause> {
    if !spellable(path, false) {
        Some(Cause::Unspellable)
    } else if is_system_path(path) {
        Some(Cause::HidesSystem)
    } else if let Some(folder) = own.hit_spelled(spelled) {
        Some(Cause::OwnFolder(folder))
    } else if other_home(path, link) {
        Some(Cause::OtherHome)
    } else {
        None
    }
}

/// Below `/home/<name>` of another name than the user's while `/home` is
/// the read-only link folder: the mount point cannot be made there, and
/// podman fails the whole start. `/home/<user>` spellings are unaliased
/// before ([`unaliased`]); `/home/player` is a system path.
pub(crate) fn other_home(path: &Path, link: Option<&HomeLink>) -> bool {
    let Some(link) = link else {
        return false;
    };
    match path
        .strip_prefix("/home")
        .ok()
        .and_then(|rest| rest.components().next())
    {
        Some(Component::Normal(name)) => name != OsStr::new(&link.user),
        _ => false,
    }
}

/// A path below `/home/<user>` in its resolved spelling while `/home` is
/// the link folder. Through the link the mount would count as one through
/// a link and be left out, though it lands on the same folder.
pub(crate) fn unaliased(path: PathBuf, link: Option<&HomeLink>) -> PathBuf {
    link.and_then(|l| mounts::unalias(&path, l)).unwrap_or(path)
}

/// Where a session mounts the host folder `path`: folded, `/home/<user>`
/// unaliased, as every row and bind destination is spelled. A program in
/// the session that resolves the folder's path (umu-run linking a
/// prefix's `pfx` to it) gets this spelling.
pub fn session_path(path: &Path, link: Option<&HomeLink>) -> PathBuf {
    unaliased(paths::normalize(path), link)
}

/// UTF-8 and no `:`; with `comma`, no `,` either (an overlay option).
pub(crate) fn spellable(path: &Path, comma: bool) -> bool {
    path.to_str()
        .is_some_and(|s| !s.contains(':') && !(comma && s.contains(',')))
}

/// What a session of a sandbox reaches of one game's files beside its
/// HOME: the folders its start mounts for the game, at their host paths,
/// as `podman::argv::reach` reads them from the start's own judgement
/// (the one source). Unknown when that could not be read: the start
/// refuses on its own then, and this claims nothing.
#[derive(Debug, Clone)]
pub struct SessionReach {
    /// None: unknown.
    folders: Option<Vec<PathBuf>>,
    link: Option<HomeLink>,
}

impl SessionReach {
    pub fn new(folders: Vec<PathBuf>, link: Option<HomeLink>) -> SessionReach {
        SessionReach {
            folders: Some(folders),
            link,
        }
    }

    /// Nothing known: every path counts as reached.
    pub fn unknown() -> SessionReach {
        SessionReach {
            folders: None,
            link: None,
        }
    }

    /// Whether the session has the session path `path`: below the sandbox
    /// HOME or below a folder it mounts, each at its session spelling
    /// ([`session_path`]). Lexical. A read-only mount counts: the session
    /// writes it through its overlay. A path outside them lands in the
    /// container's own files, which end with it: a save there is lost
    /// silently.
    pub fn has(&self, path: &Path) -> bool {
        let Some(folders) = &self.folders else {
            return true;
        };
        let link = self.link.as_ref();
        let path = session_path(path, link);
        path.starts_with(SANDBOX_HOME)
            || folders
                .iter()
                .any(|folder| path.starts_with(session_path(folder, link)))
    }

    /// The folder the session mounts that holds the session path `path`,
    /// with the rest of the path below it; None outside them, below the
    /// sandbox HOME, and when the reach is unknown.
    pub(crate) fn mounted(&self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        let link = self.link.as_ref();
        let path = session_path(path, link);
        self.folders.as_ref()?.iter().find_map(|folder| {
            let folder = session_path(folder, link);
            let rest = path.strip_prefix(&folder).ok()?.to_path_buf();
            Some((folder, rest))
        })
    }
}

/// A [`SessionReach`] made on first need. Below the sandbox HOME the
/// answer needs none, so a pair there costs no host library scan (the
/// saves status reads it on every poll).
pub struct Reach<'a> {
    make: &'a dyn Fn() -> SessionReach,
    made: OnceCell<SessionReach>,
}

impl<'a> Reach<'a> {
    pub fn new(make: &'a dyn Fn() -> SessionReach) -> Reach<'a> {
        Reach {
            make,
            made: OnceCell::new(),
        }
    }

    /// [`SessionReach::has`], made only for a path outside the sandbox
    /// HOME.
    pub fn has(&self, path: &Path) -> bool {
        path.starts_with(SANDBOX_HOME) || self.made.get_or_init(|| (self.make)()).has(path)
    }
}

/// One `extra_mounts` entry: its path, `~` expanded, and whether it mounts
/// writable (`:rw`). None for an entry of no valid form; `Code::Invalid`
/// for a `~` form without a home or with `..`.
pub(crate) fn extra_entry(paths: &Paths, entry: &str) -> Result<Option<(PathBuf, bool)>> {
    let (path, writable) = match entry.strip_suffix(":rw") {
        Some(path) => (path, true),
        None => (entry, false),
    };
    let form = path.starts_with('/') || path == "~" || path.starts_with("~/");
    if !form || path.chars().any(char::is_control) {
        return Ok(None);
    }
    Ok(Some((paths.expand_home(path)?, writable)))
}

/// The `/home/<user>` link of this host's home as it resolves now.
pub fn home_link_here(ctx: &Ctx) -> Option<HomeLink> {
    let home = ctx.paths.home.as_deref()?;
    home_link(home, &paths::resolve(home))
}

/// The session's `/home/<user>` link (F-GAM-06): `home` (as the
/// environment names it) is `/home/<user>` and `resolved` (its links
/// followed) lies outside `/home`. None otherwise, and for a user named
/// like the sandbox user: `/home/player` is the sandbox HOME, and that
/// host's `/home` spellings are not served. A home that resolves to
/// another folder below `/home` gets none: the read-only link folder holds
/// no mount point for a row there, and podman would fail the start; the
/// rows then mount in the image's own `/home` at their written spelling.
pub fn home_link(home: &Path, resolved: &Path) -> Option<HomeLink> {
    let user = linked_user(home, resolved)?;
    if Path::new(SANDBOX_HOME).file_name() == Some(user) {
        return None;
    }
    Some(HomeLink {
        user: user.to_str()?.to_owned(),
        home: resolved.to_path_buf(),
    })
}

/// Why `home` gets no link although it needs one, None when it gets one or
/// needs none: the user is named like the sandbox user, whose
/// `/home/<name>` is the sandbox HOME.
pub fn home_link_problem(home: &Path, resolved: &Path) -> Option<&'static str> {
    let user = linked_user(home, resolved)?;
    (Path::new(SANDBOX_HOME).file_name() == Some(user)).then_some(
        "host user 'player' shares the sandbox home path, /home spellings are not served",
    )
}

/// The user of a home `/home/<user>` that resolves outside `/home`.
fn linked_user<'a>(home: &'a Path, resolved: &Path) -> Option<&'a OsStr> {
    if home.parent() != Some(Path::new("/home")) || resolved.starts_with("/home") {
        return None;
    }
    home.file_name()
}
