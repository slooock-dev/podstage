//! Host folders the surfaces may browse and name: the roots, the check of
//! a path against them, and folder listings.
//!
//! The roots of the local caller are the host home, the configured
//! `game_dirs` that are no system path and no dot folder, and the host
//! Steam's library folders; a device's are those `game_dirs` alone (only a local caller sets them, and a device never widens what a session
//! mounts from the host). A caller that is a device reaches nothing else,
//! never through a dot component, and nobody reaches the fence: the folder
//! of the sandbox HOMEs and every sandbox's HOME (a HOME holds Steam's
//! login and its own programs). A trusted caller ([`Caller::Local`]) may
//! name any absolute path outside the fence ([`check_path`]); a listing is
//! bounded to the caller's roots. Names leave this module, never file
//! contents, and no refusal text carries a path: a device is told what is
//! wrong, not where.
//!
//! A path a caller names, a `game_dirs` entry and a link in a listing are
//! walked one component at a time ([`fsx::walk`]) with [`Reach::allows_at`]
//! as the judge: nothing in the fence is opened, `lstat`ed or read through,
//! so no answer depends on what is there.

use std::collections::BinaryHeap;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::Code;
use podstage_proto::api::limits::FS_ENTRIES_MAX;
use podstage_proto::api::{FsEntry, FsKind, FsListing, FsQuery};
use rustix::io::Errno;

use crate::config::{self, Config, has_category_c, is_system_path, trim_space};
use crate::error::{Error, Result};
use crate::fsx::{self, Kind, Place, Reached, Stop, Walked, canonicalize_lax};
use crate::games::model::Roots;
use crate::games::own;
use crate::run::{Caller, Ctx};
use crate::steam::libraries;

/// A listing stops looking after this many directory entries, however many
/// of them it keeps: a folder of a million dot files must not hold the
/// caller. `truncated` says the listing was cut.
const SCAN_MAX: u64 = FS_ENTRIES_MAX * 10;

/// A listing walks at most this many of its links ([`fsx::walk`] from `/`,
/// up to [`fsx::LINKS_MAX`] links each); a link past it is listed as one
/// that cannot be entered. A writable root can hold thousands of planted
/// links; a real folder holds a handful.
pub const LINK_WALKS_MAX: usize = 256;

/// The component opens all link walks of one listing spend together
/// ([`fsx::walk_within`]); the links past it are listed as ones that cannot
/// be entered. One link's target can name some two thousand components,
/// so [`LINK_WALKS_MAX`] alone lets a planted folder cost millions of opens.
/// 8192 is [`LINK_WALKS_MAX`] walks of 32 components each, deeper than a
/// real library path; an open is an `openat`, an `fstat` and a judgement,
/// so a listing spends some tens of milliseconds on its links at most.
pub const LINK_OPENS_MAX: u32 = 8192;

/// What one caller may reach: the roots, the fence, and whether the caller
/// is trusted. Judges resolved paths ([`Reach::allows`]).
pub struct Reach {
    roots: Vec<PathBuf>,
    /// The sandbox HOMEs and their folder: nobody reaches them.
    fence: Vec<PathBuf>,
    /// This program's folders ([`private_folders`]): a device never reaches
    /// them, whatever the dot rule says about their spelling.
    private: Vec<PathBuf>,
    /// A trusted caller reaches any absolute path outside the fence.
    trusted: bool,
    /// The refusal says which rule applied (the local caller); otherwise
    /// one text for all of them (a device).
    plain: bool,
}

/// Which folders are roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Span {
    /// The host home, the game folders, the host Steam's libraries.
    Host,
    /// The game folders alone: a device's.
    Games,
}

impl Span {
    fn of(caller: &Caller) -> Span {
        match caller {
            Caller::Local => Span::Host,
            Caller::Device(_) => Span::Games,
        }
    }
}

/// What `caller` may reach by [`check_path`]'s rules.
pub fn reach(ctx: &Ctx, caller: &Caller) -> Result<Reach> {
    Ok(reach_with(ctx, &config::load(ctx)?, caller))
}

/// [`reach`] with the config the operation loaded.
pub fn reach_with(ctx: &Ctx, cfg: &Config, caller: &Caller) -> Reach {
    let local = matches!(caller, Caller::Local);
    view(ctx, cfg, local, local, Span::of(caller))
}

/// The rule of a picture an entry names, whoever asks for it: inside the
/// local caller's roots, never through a dot component, one refusal text.
/// A picture is read and served, never mounted: the one the local caller
/// set below the home shows on a device too.
pub fn listing_reach(ctx: &Ctx, cfg: &Config) -> Reach {
    view(ctx, cfg, false, false, Span::Host)
}

fn view(ctx: &Ctx, cfg: &Config, trusted: bool, plain: bool, span: Span) -> Reach {
    let fence = own::fence(&ctx.paths, cfg);
    let private = private_folders(ctx);
    Reach {
        roots: compute_roots(ctx, cfg, &fence, &private, span),
        fence,
        private,
        trusted,
        plain,
    }
}

/// This program's folders ([`Paths::program_folders`]), resolved: own
/// copies, saves, artwork, state, credentials, the API socket, and the
/// sessions' share folders. A share folder is written by the session's
/// app: a link it plants there into a root would otherwise answer that
/// root's listing under the share folder's name.
///
/// [`Paths::program_folders`]: crate::paths::Paths::program_folders
fn private_folders(ctx: &Ctx) -> Vec<PathBuf> {
    ctx.paths
        .program_folders()
        .iter()
        .map(|dir| canonicalize_lax(dir))
        .collect()
}

/// The folders `caller` may browse, resolved, in this order: the host
/// home, the `game_dirs`, the host Steam's libraries; for a device the
/// `game_dirs` alone. A root inside the fence or one of this program's
/// folders is left out. A Steam or a `game_dirs` entry that cannot be read
/// adds nothing (logged).
pub fn roots(ctx: &Ctx, caller: &Caller) -> Result<Vec<PathBuf>> {
    let cfg = config::load(ctx)?;
    let fence = own::fence(&ctx.paths, &cfg);
    let private = private_folders(ctx);
    Ok(compute_roots(ctx, &cfg, &fence, &private, Span::of(caller)))
}

fn compute_roots(
    ctx: &Ctx,
    cfg: &Config,
    fence: &[PathBuf],
    private: &[PathBuf],
    span: Span,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    // Nothing in the fence or this program's folders is walked into.
    let judge = |p: &Path, _: Place| {
        fence
            .iter()
            .chain(private)
            .any(|f| p.starts_with(f))
            .then_some(())
    };
    let mut add = |path: &Path, hidden_ok: bool| {
        let real = match fsx::walk(path, &judge, &[]) {
            Ok(Walked::Found(found)) => found.real,
            Ok(Walked::Missing(path)) => path,
            Ok(Walked::Refused(_)) | Err(_) => return,
        };
        let hidden = real
            .iter()
            .skip(1)
            .any(|c| c.as_encoded_bytes().starts_with(b"."));
        if !is_system_path(&real) && !out.contains(&real) && (hidden_ok || !hidden) {
            out.push(real);
        }
    };
    let host = span == Span::Host;
    if let Some(home) = Roots::resolve(&ctx.paths).host_home.filter(|_| host) {
        add(&home, true);
    }
    match cfg.game_dirs(&ctx.paths) {
        Ok(dirs) => {
            for dir in dirs {
                add(&dir, false);
            }
        }
        Err(e) => log::warn!("no game folders among the browse roots: {}", e.detail),
    }
    if !host {
        return out;
    }
    match libraries::host(ctx) {
        Ok(libs) => {
            // The host's own library is podstage's folder, no place a user
            // keeps files.
            for lib in libs.folders.iter().filter(|l| !libs.is_shared(&l.path)) {
                add(&lib.path, true);
            }
        }
        Err(e) => log::warn!("no Steam libraries among the browse roots: {}", e.detail),
    }
    out
}

impl Reach {
    /// `real`, a resolved path, is reachable: outside the fence, and for an
    /// untrusted caller inside a root and below it through no dot
    /// component.
    pub fn allows(&self, real: &Path) -> Result<()> {
        self.allows_at(real, Place::End)
    }

    /// The judge of a walk ([`fsx::walk`]). On the way (`Place::Way`) only
    /// the fence and, for an untrusted caller, this program's folders are
    /// refused: a path passes through folders outside the roots to reach
    /// one. At the end, [`Reach::allows`].
    pub fn allows_at(&self, path: &Path, place: Place) -> Result<()> {
        match self.rule(path, place) {
            Some(why) => Err(self.refusal(why)),
            None => Ok(()),
        }
    }

    /// The rule that refuses `path`, in the local caller's words.
    fn rule(&self, path: &Path, place: Place) -> Option<&'static str> {
        if self.fence.iter().any(|f| path.starts_with(f)) {
            return Some("the path lies in a sandbox HOME");
        }
        if self.trusted {
            return None;
        }
        if self.private.iter().any(|p| path.starts_with(p)) {
            return Some("the path lies in podstage's own folders");
        }
        if place == Place::Way {
            return None;
        }
        let Some(root) = self
            .roots
            .iter()
            .filter(|r| path.starts_with(r))
            .max_by_key(|r| r.components().count())
        else {
            return Some("the path lies outside the folders that may be listed");
        };
        let rel = path.strip_prefix(root).unwrap_or(path);
        if rel.iter().any(|c| c.as_encoded_bytes().starts_with(b".")) {
            return Some("the path lies in a hidden folder");
        }
        None
    }

    /// A device gets one text for every refusal: three would tell it
    /// where the HOMEs are. The local caller is told which rule applied,
    /// `local`.
    pub fn refusal(&self, local: &str) -> Error {
        forbidden(if self.plain {
            local
        } else {
            "the path may not be listed"
        })
    }

    /// [`check_path`] with this reach.
    pub fn check(&self, ctx: &Ctx, raw: &str, what: &str) -> Result<PathBuf> {
        match resolve(ctx, self, raw, what)? {
            Ok(Seen::Found(found)) => Ok(found.real),
            Ok(Seen::Missing(path)) => Ok(path),
            Err(e) => Err(self.refusal(&format!(
                "the path cannot be walked ({})",
                fsx::errno_name(&e)
            ))),
        }
    }

    /// `path` walked with this reach as the judge: what it names, or the
    /// missing path; the walk's error as it came. A refusal is `Forbidden`.
    fn walk(&self, path: &Path) -> Result<io::Result<Seen>> {
        let mut unbounded = u32::MAX;
        self.walk_within(path, &mut unbounded)
    }

    /// [`Reach::walk`] within a budget of `opens` ([`fsx::walk_within`]).
    fn walk_within(&self, path: &Path, opens: &mut u32) -> Result<io::Result<Seen>> {
        let judge = |p: &Path, place: Place| self.rule(p, place);
        Ok(match fsx::walk_within(path, &judge, &[], opens) {
            Ok(Walked::Found(found)) => Ok(Seen::Found(found)),
            Ok(Walked::Missing(path)) => Ok(Seen::Missing(path)),
            Ok(Walked::Refused(Stop::Judged(why))) => return Err(self.refusal(why)),
            Ok(Walked::Refused(_)) => {
                return Err(self.refusal("the path runs through too many links"));
            }
            Err(e) => Err(e),
        })
    }
}

/// What a walk of a caller's path reached.
enum Seen {
    Found(Reached),
    Missing(PathBuf),
}

/// `raw` resolved, when `caller` may name it: an untrusted caller a path
/// inside the roots, a trusted one any absolute path, both outside the
/// fence. `what` is the field the refusal names. `Invalid` for a blank
/// value, one with a character of Unicode category C or one that is not
/// absolute; `Forbidden` otherwise, a path that cannot be walked (a folder
/// that cannot be searched, a file on the way) included.
pub fn check_path(ctx: &Ctx, caller: &Caller, raw: &str, what: &str) -> Result<PathBuf> {
    reach(ctx, caller)?.check(ctx, raw, what)
}

fn resolve(ctx: &Ctx, view: &Reach, raw: &str, what: &str) -> Result<io::Result<Seen>> {
    let raw = trim_space(raw);
    if raw.is_empty() || has_category_c(raw) {
        return Err(field(what, "must be a path"));
    }
    let expanded = Roots::resolve(&ctx.paths)
        .expand(raw)
        .map_err(|_| field(what, "must be a path"))?;
    if !expanded.starts_with('/') {
        return Err(field(what, "must be an absolute path"));
    }
    view.walk(Path::new(&expanded))
}

/// The names in a host folder: folders first, then by name without regard
/// to case. Without `path` the roots. `kind` `dir` (the default) lists
/// folders only, `file` files too. Entries starting with `.` are left out.
/// The first [`FS_ENTRIES_MAX`] names in that order are kept, selected while
/// reading with a heap of that size (memory is bounded by it, not by the
/// folder); `truncated` says more qualifying names exist, or that the read
/// stopped at [`SCAN_MAX`] directory entries. A name that is not UTF-8 is
/// skipped: it cannot be sent or named back. `parent` is
/// empty at a root and where the parent is not reachable.
///
/// Each caller lists its roots and below them (a trusted caller's wider
/// reach is [`check_path`]): the local caller the host home, the game
/// folders and the Steam libraries, a device the game folders alone; the
/// local caller is told which rule refused, a device one text.
/// `Forbidden` for a path outside them or in the fence, `NotFound` for no
/// folder. The folder is reached by [`fsx::walk`], which judges the path
/// read back from the open descriptor, so a link swapped in after a check
/// leaks no listing. A link in the folder is shown as a folder when its
/// walk, judged by the same rules, ends at a folder; otherwise as a file,
/// whatever it points to. Past [`LINK_WALKS_MAX`] links or
/// [`LINK_OPENS_MAX`] opens a link is not walked (or not to its end) and
/// shows as a file; a listing of folders only is then `truncated`.
pub fn list(ctx: &Ctx, caller: Caller, req: FsQuery) -> Result<FsListing> {
    let kind = req.kind.unwrap_or(FsKind::Dir);
    let view = view(
        ctx,
        &config::load(ctx)?,
        false,
        matches!(caller, Caller::Local),
        Span::of(&caller),
    );
    let raw = req.path.as_deref().map_or("", trim_space);
    if raw.is_empty() {
        return Ok(FsListing {
            path: String::new(),
            parent: String::new(),
            truncated: false,
            entries: view
                .roots
                .iter()
                .map(|r| FsEntry {
                    name: r.to_string_lossy().into_owned(),
                    dir: true,
                })
                .collect(),
        });
    }
    let not_a_folder = || Error::new(Code::NotFound, "not a folder");
    let found = match resolve(ctx, &view, raw, "path")? {
        Ok(Seen::Found(found)) if found.kind == Kind::Dir => found,
        Ok(_) => return Err(not_a_folder()),
        Err(e) if e.raw_os_error() == Some(Errno::NOTDIR.raw_os_error()) => {
            return Err(not_a_folder());
        }
        Err(e) => return Err(forbidden(&format!("the folder cannot be read: {e}"))),
    };
    let folder = found
        .folder()
        .map_err(|_| forbidden("the folder cannot be read"))?;
    let opened = found.real;
    let cap = FS_ENTRIES_MAX as usize;
    let mut kept: BinaryHeap<Item> = BinaryHeap::new();
    let mut truncated = false;
    let mut seen = 0u64;
    let mut walks = 0usize;
    let mut opens = LINK_OPENS_MAX;
    let entries = folder
        .entries()
        .map_err(|_| forbidden("the folder cannot be read"))?;
    for entry in entries {
        seen += 1;
        if seen > SCAN_MAX {
            truncated = true;
            break;
        }
        let Ok((name, is)) = entry else { continue };
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let is_dir = match is {
            Kind::Dir => true,
            Kind::Link if walks < LINK_WALKS_MAX && opens > 0 => {
                walks += 1;
                let dir = matches!(
                    view.walk_within(&opened.join(name), &mut opens),
                    Ok(Ok(Seen::Found(f))) if f.kind == Kind::Dir
                );
                // A walk the budget cut short may lead to a folder.
                truncated |= !dir && opens == 0 && kind != FsKind::File;
                dir
            }
            Kind::Link => {
                // Not judged: it may be a folder the list leaves out.
                truncated |= kind != FsKind::File;
                false
            }
            _ => false,
        };
        if !is_dir && kind != FsKind::File {
            continue;
        }
        kept.push(Item {
            file: !is_dir,
            lower: name.to_lowercase(),
            name: name.to_owned(),
        });
        if kept.len() > cap {
            kept.pop();
            truncated = true;
        }
    }
    let entries = kept
        .into_sorted_vec()
        .into_iter()
        .map(|i| FsEntry {
            name: i.name,
            dir: !i.file,
        })
        .collect();
    let parent = opened
        .parent()
        .filter(|p| view.allows(p).is_ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(FsListing {
        path: opened.to_string_lossy().into_owned(),
        parent,
        truncated,
        entries,
    })
}

/// A listing entry in sort order: folders first, then by name without
/// regard to case, then by name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Item {
    file: bool,
    lower: String,
    name: String,
}

fn forbidden(what: &str) -> Error {
    Error::new(Code::Forbidden, what)
}

fn field(key: &str, why: &str) -> Error {
    let mut fields = serde_json::Map::new();
    fields.insert(key.to_owned(), why.into());
    Error::new(Code::Invalid, format!("{key}: {why}")).with("fields", fields)
}
