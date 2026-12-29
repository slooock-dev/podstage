//! Provisioning: what a sandbox HOME gets of the desktop Steam before its
//! own Steam runs, one path for the container start and the host login
//! (design 6.16). The games stay in the desktop's libraries: each one is
//! a link `steamapps/common/<installdir>` into its library and a copy of
//! its manifest, the prefix `compatdata/<appid>` is the sandbox's own.
//!
//! [`run`] takes these steps in this order (R-PRV-07): share the games
//! (all, or the sandbox's `apps`), share Steam's tools, retract the shared
//! apps the desktop uninstalled, purge orphan downloads, link the custom
//! compat tools, mirror the compat mapping, add the global default.
//!
//! Every step rewrites files the sandbox's Steam rewrites on exit, or an
//! overlay upper a running session writes, so each runs under the
//! sandbox's session lock while no session uses the HOME and no Steam of
//! it runs or is about to (`require_stopped`, `steam_closed`); otherwise
//! the change is lost or mixed with Steam's own, silently.
//!
//! A manifest is copied only when the sandbox has none or the desktop's
//! is ahead (R-PRV-02): the sandbox's Steam updates a shared game itself,
//! into the overlay upper, and a copy that reverted its manifest would
//! make it apply the same update at every start. Once the desktop is
//! ahead, the app's upper is stale and would shadow the newer files
//! forever: it is purged with the copy.
//!
//! Nothing is removed by a path a file of the sandbox names: an overlay
//! upper is purged only below the overlay storage of this HOME and a
//! library the desktop lists, and only when no folder on the way is a
//! link (a start refuses then, the host login skips that purge). An app
//! counts as uninstalled only when the library its link points into was
//! read in this run, no library is missing or unreadable as a whole, and
//! no manifest that could be the app's failed to read.
//!
//! The HOME, a host library's `steamapps` and the host's tools folder are
//! session places (the last two under `library_rw`): every file and folder
//! below them is reached with [`fsx::beneath`] or a [`Folder`], no link
//! followed, a manifest read only as a regular file. A link a session
//! planted there is an error or left alone, never followed: through it the
//! host would copy, link or remove outside the HOME.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::{Code, Sid};

use crate::config;
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Kind, Opened};
use crate::locks::{self, SandboxGuard};
use crate::paths;
use crate::podman::calls::Running;
use crate::run::{Ctx, Progress};
use crate::steam::acf::Manifest;
use crate::steam::libraries::{self, InstalledApp, Libraries, Library};
use crate::steam::vdf::Doc;

use super::upper::{self, Purge};
use super::{compat, find, require_stopped, require_stopped_in, retract, steam_closed};

pub use super::retract::{Kept, Retracted};
use tools::link_custom_tools;

mod tools;

/// `StateFlags`: the app is installed and up to date.
pub(super) const FULLY_INSTALLED: u32 = 4;
/// `StateFlags`: an update is required, running, paused or started.
pub(super) const UPDATE_PENDING: u32 = 2 | 256 | 512 | 1024;
/// The sandbox Steam's `steamapps`, below the HOME.
const STEAMAPPS: &str = ".local/share/Steam/steamapps";
/// The most an app manifest is read to.
pub(super) const MANIFEST_BYTES_MAX: u64 = 16 << 20;

/// What [`run`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// A library of the desktop Steam was read. False when no desktop Steam
    /// was found or none of its libraries could be read: nothing was
    /// shared, the sandbox's shares were kept.
    pub desktop_read: bool,
    /// The games shared, by install folder, sorted.
    pub games: Vec<String>,
    /// How many of Steam's own tools (Proton, the Linux runtimes) were
    /// shared.
    pub steam_tools: usize,
    /// The custom compat tools linked, by folder name, sorted.
    pub custom_tools: Vec<String>,
    /// The mirror wrote the mapping or the global default was added.
    pub compat_default_set: bool,
    pub stale_uppers_purged: usize,
    pub orphan_downloads_purged: usize,
    /// Tools named by mapping entries the sandbox cannot run, dropped.
    pub dropped_compat_tools: Vec<String>,
    /// Mapping entries in which the sandbox's own choice was kept.
    pub kept_compat_mappings: usize,
    /// Shared apps the desktop uninstalled, removed, by install folder.
    pub retracted: Vec<String>,
    /// Shared apps the desktop does not list now, kept: the read does not
    /// prove them gone (see `retract::uninstalled`).
    pub retract_skipped: Vec<String>,
    /// Libraries whose overlay upper is reached through a link: the purges
    /// due there were skipped, with the manifest copies and retractions
    /// that wait on them.
    pub overlay_links: Vec<PathBuf>,
}

/// What [`app`] shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    pub appid: u32,
    pub installdir: String,
    /// The game folder in the desktop's library the link points at.
    pub source: PathBuf,
    /// The sandbox's own prefix folder of the app.
    pub compatdata: PathBuf,
    /// Steam's own tools shared with it, by install folder.
    pub steam_tools: Vec<String>,
    pub stale_upper_purged: bool,
}

/// Provisions sandbox `sid` for a start: [`run_steps`], refused
/// (`Code::Invalid` with the library in `upper::OVERLAY_LINK`) after every
/// step ran when an overlay upper is reached through a link; the session
/// would mount that upper with the stale files over the newer ones.
pub fn run(ctx: &Ctx, sid: &Sid, progress: &dyn Progress) -> Result<Report> {
    run_with(ctx, sid, progress, None)
}

/// [`run`] with the podman listing of the caller's gates (`listed`), taken
/// under the session lock this thread holds: judged instead of a listing
/// of its own ([`super::require_stopped_in`]). None lists.
pub fn run_with(
    ctx: &Ctx,
    sid: &Sid,
    progress: &dyn Progress,
    listed: Option<&Running>,
) -> Result<Report> {
    let report = run_steps_with(ctx, sid, progress, listed)?;
    match report.overlay_links.first() {
        Some(library) => Err(upper::refusal(library)),
        None => Ok(report),
    }
}

/// The module's steps for sandbox `sid`. Takes the sandbox's session lock
/// unless this thread holds it (a start, the host login), and refuses
/// while a session may use the HOME (`require_stopped`) or a Steam of the
/// HOME runs, may run, or a host login lease waits for one
/// (`Code::SandboxSteamOpen`). `Code::NotSetUp` before the sandbox's Steam
/// ran once (no `steamapps`). Without a desktop Steam root nothing is
/// shared, retracted (every candidate is skipped) or purged. An overlay
/// upper reached through a link skips that app's purge and manifest copy
/// (or retraction) and is named in [`Report::overlay_links`] and a line;
/// every other step runs.
pub(super) fn run_steps(ctx: &Ctx, sid: &Sid, progress: &dyn Progress) -> Result<Report> {
    run_steps_with(ctx, sid, progress, None)
}

fn run_steps_with(
    ctx: &Ctx,
    sid: &Sid,
    progress: &dyn Progress,
    listed: Option<&Running>,
) -> Result<Report> {
    let (_lock, home, apps) = guarded(ctx, sid, listed)?;
    let target = Target::new(&home)?;
    let libs = libraries::host(ctx)?;
    let mut report = Report {
        desktop_read: !libs.folders.is_empty(),
        ..Report::default()
    };
    if libs.steam_root.is_none() {
        progress.step("no desktop Steam found: nothing is shared, retracted or purged");
    } else if libs.folders.is_empty() {
        progress
            .step("no library of the desktop Steam could be read: nothing is shared or retracted");
    }

    let mut games: Vec<(&Library, &InstalledApp)> = host_apps(&libs)
        .filter(|(_, a)| !a.is_tool && (apps.is_empty() || apps.contains(&a.appid)))
        .collect();
    games.sort_by(|a, b| a.1.installdir.cmp(&b.1.installdir));
    for (lib, app) in &games {
        let purged = share(ctx, &target, lib, app, &mut report.overlay_links)?;
        report.stale_uppers_purged += usize::from(purged);
        target.compatdata(app.appid)?;
        report.games.push(app.installdir.clone());
    }
    progress.step(&format!("games shared: {}", list(&report.games)));

    let mut tools = Vec::new();
    for (lib, app) in host_apps(&libs).filter(|(_, a)| a.is_tool) {
        let purged = share(ctx, &target, lib, app, &mut report.overlay_links)?;
        report.stale_uppers_purged += usize::from(purged);
        tools.push(app.installdir.clone());
    }
    report.steam_tools = tools.len();
    progress.step(&format!("Steam tools shared: {}", list(&tools)));
    progress.step(&format!(
        "stale overlay uppers purged: {}",
        report.stale_uppers_purged
    ));

    // Before the orphan sweep: a retracted app's staging has no manifest
    // left and goes with it.
    let out = retract::uninstalled(ctx, &target, &libs, None)?;
    progress.step(&format!(
        "retracted, uninstalled on the desktop: {}",
        list(&out.retracted)
    ));
    for kept in &out.kept {
        progress.step(&format!("kept, {}: {}", kept.why, list(&kept.apps)));
    }
    for library in &out.overlay_links {
        upper::note(&mut report.overlay_links, library);
    }
    for library in &report.overlay_links {
        progress.step(&upper::line(library));
    }
    (report.retracted, report.retract_skipped) = (out.retracted, out.skipped);

    // Without a desktop Steam the run changes nothing it could not undo:
    // that is the state of a root on a drive that is not mounted.
    report.orphan_downloads_purged = match libs.steam_root {
        Some(_) => retract::orphan_downloads(&target)?,
        None => 0,
    };
    progress.step(&format!(
        "orphan downloads purged: {}",
        report.orphan_downloads_purged
    ));

    report.custom_tools = link_custom_tools(&target, libs.steam_root.as_deref())?;
    progress.step(&format!(
        "custom compat tools linked: {}",
        list(&report.custom_tools)
    ));

    // After the tool links: the mapping keeps only tools the sandbox has.
    let mirror = compat::mirror_from(&home, libs.steam_root.as_deref())?;
    report.dropped_compat_tools = mirror.dropped;
    report.kept_compat_mappings = mirror.kept;
    progress.step(&format!(
        "compat mapping mirrored: {}, {} kept from the sandbox, dropped: {}",
        if mirror.written {
            "written"
        } else {
            "unchanged"
        },
        mirror.kept,
        list(&report.dropped_compat_tools)
    ));
    report.compat_default_set = mirror.written || compat::ensure_default(&home)?;
    progress.step(&format!(
        "compat default: {}",
        if report.compat_default_set {
            "set"
        } else {
            "unchanged"
        }
    ));
    Ok(report)
}

/// Shares app `appid` of the desktop Steam into sandbox `sid` with
/// Steam's own tools, as [`run`] does, under the same guards and with its
/// refusal of an overlay upper reached through a link. Retracts nothing.
/// `Code::NotFound` when no library of the desktop Steam holds it.
pub fn app(ctx: &Ctx, sid: &Sid, appid: u32) -> Result<Shared> {
    let (_lock, home, _) = guarded(ctx, sid, None)?;
    let target = Target::new(&home)?;
    let libs = libraries::host(ctx)?;
    let Some((lib, app)) = host_apps(&libs).find(|(_, a)| a.appid == appid) else {
        return Err(Error::new(
            Code::NotFound,
            format!("app {appid} is not installed in a library of the desktop Steam"),
        ));
    };
    let mut links = Vec::new();
    let stale_upper_purged = share(ctx, &target, lib, app, &mut links)?;
    let mut steam_tools = Vec::new();
    for (lib, tool) in host_apps(&libs).filter(|(_, a)| a.is_tool && a.appid != appid) {
        share(ctx, &target, lib, tool, &mut links)?;
        steam_tools.push(tool.installdir.clone());
    }
    if let Some(library) = links.first() {
        return Err(upper::refusal(library));
    }
    Ok(Shared {
        appid,
        installdir: app.installdir.clone(),
        source: lib.common().join(&app.installdir),
        compatdata: target.compatdata(appid)?,
        steam_tools,
        stale_upper_purged,
    })
}

/// Retracts app `appid` from sandbox `sid` when the desktop uninstalled
/// it, by the rule and under the guards of [`run`], with its refusal of an
/// overlay upper reached through a link: its link, its manifest and its
/// overlay upper go, its prefix stays. Nothing for an app the desktop
/// has, one the sandbox installed itself (a real folder) or one it does
/// not have.
pub fn retract(ctx: &Ctx, sid: &Sid, appid: u32) -> Result<Retracted> {
    let (_lock, home, _) = guarded(ctx, sid, None)?;
    let target = Target::new(&home)?;
    let libs = libraries::host(ctx)?;
    let out = retract::uninstalled(ctx, &target, &libs, Some(appid))?;
    match out.overlay_links.first() {
        Some(library) => Err(upper::refusal(library)),
        None => Ok(out),
    }
}

/// The session lock (None when this thread held it already), the HOME
/// and the listed apps of `sid`, once the guards of [`run`] passed.
/// `require_stopped` is asked also of a caller that holds the lock: a
/// session of another version or of unknown owner does not take it. A
/// caller's `listed` is judged instead of a new listing.
fn guarded(
    ctx: &Ctx,
    sid: &Sid,
    listed: Option<&Running>,
) -> Result<(Option<SandboxGuard>, PathBuf, Vec<u32>)> {
    let lock = if locks::held_here(Some(sid)) {
        None
    } else {
        Some(locks::sandbox(ctx, sid, locks::SESSION_WAIT)?)
    };
    let cfg = config::load(ctx)?;
    let sandbox = find(&cfg, sid)?;
    let home = cfg.home_dir(&ctx.paths, sandbox)?;
    match listed {
        Some(now) => require_stopped_in(ctx, sid, now)?,
        None => require_stopped(ctx, sid)?,
    }
    steam_closed(ctx, sid, &home)?;
    Ok((lock, home, sandbox.apps.clone()))
}

/// Every app of the desktop's libraries with its library; an app in two
/// libraries counts in the first.
pub(super) fn host_apps(libs: &Libraries) -> impl Iterator<Item = (&Library, &InstalledApp)> {
    let mut seen = std::collections::BTreeSet::new();
    libs.folders
        .iter()
        .flat_map(|lib| lib.apps.iter().map(move |app| (lib, app)))
        .filter(move |(_, app)| seen.insert(app.appid))
}

/// The sandbox's Steam folders, each checked to lie in the HOME.
pub(super) struct Target {
    pub(super) home: PathBuf,
    pub(super) steamapps: PathBuf,
}

impl Target {
    /// `Code::NotSetUp` before the sandbox's Steam ran once;
    /// `Code::Invalid` when a folder provisioning writes leads out of the
    /// HOME through a link: the write would land in another Steam.
    fn new(home: &Path) -> Result<Target> {
        let steamapps = home.join(STEAMAPPS);
        let present = match fs::symlink_metadata(&steamapps) {
            Ok(_) => true,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                false
            }
            Err(e) => return Err(Error::io("look at", &steamapps, &e)),
        };
        if !present {
            return Err(Error::new(
                Code::NotSetUp,
                format!(
                    "Streaming Steam not bootstrapped yet: {} missing. Launch the isolated \
                     Steam once (and log in) before provisioning.",
                    steamapps.display()
                ),
            ));
        }
        let resolved = paths::resolve(home);
        for path in [
            steamapps.join("common"),
            steamapps.join("compatdata"),
            steamapps.join("downloading"),
            home.join(compat::TOOLS),
            home.join(compat::CONFIG),
            home.join(compat::BASELINE),
        ] {
            if !paths::resolve(&path).starts_with(&resolved) {
                return Err(Error::new(
                    Code::Invalid,
                    format!(
                        "{} leads out of the sandbox HOME through a link; nothing is provisioned",
                        path.display()
                    ),
                ));
            }
        }
        Ok(Target {
            home: home.to_path_buf(),
            steamapps,
        })
    }

    /// The file name of the manifest of `appid`.
    pub(super) fn manifest(&self, appid: impl std::fmt::Display) -> String {
        format!("appmanifest_{appid}.acf")
    }

    /// The folder `rel` below `steamapps` ("" for `steamapps` itself),
    /// opened without following a link ([`fsx::beneath`]); `create` makes
    /// what is missing.
    pub(super) fn dir(&self, rel: &str, create: bool) -> Result<Folder> {
        let path = Path::new(STEAMAPPS).join(rel);
        fsx::beneath::open_dir(&self.home, &path, create)
            .map_err(|e| Error::io("open", &self.steamapps.join(rel), &e))
    }

    /// `compatdata/<appid>`, created.
    fn compatdata(&self, appid: u32) -> Result<PathBuf> {
        self.dir(&format!("compatdata/{appid}"), true)?;
        Ok(self.steamapps.join("compatdata").join(appid.to_string()))
    }
}

/// Links `app` of `lib` into the sandbox and copies its manifest when
/// the sandbox has none or the desktop's is ahead; true when that purged
/// a stale upper. A correct link stays, a wrong link is replaced, a real
/// folder (an install of the sandbox's own) is left alone (R-PRV-03). An
/// upper reached through a link keeps the sandbox's manifest (copied over
/// the stale upper, the stale files would shadow the newer ones for good)
/// and adds the library to `links`.
fn share(
    ctx: &Ctx,
    target: &Target,
    lib: &Library,
    app: &InstalledApp,
    links: &mut Vec<PathBuf>,
) -> Result<bool> {
    let common = target.dir("common", true)?;
    let name = OsStr::new(&app.installdir);
    let link = target.steamapps.join("common").join(name);
    let source = lib.common().join(name);
    match common
        .lstat(name)
        .map_err(|e| Error::io("look at", &link, &e))?
    {
        Some(meta) if meta.kind == Kind::Link => {
            if paths::resolve(&link) != paths::resolve(&source) {
                common
                    .remove(name)
                    .map_err(|e| Error::io("remove", &link, &e))?;
                common
                    .symlink(source.as_os_str(), name)
                    .map_err(|e| Error::io("link", &link, &e))?;
            }
        }
        Some(_) => {}
        None => common
            .symlink(source.as_os_str(), name)
            .map_err(|e| Error::io("link", &link, &e))?,
    }
    let steamapps = target.dir("", false)?;
    let dst = target.manifest(app.appid);
    let dst_path = target.steamapps.join(&dst);
    let host_dir = Folder::open_beneath(&lib.steamapps(), &[], false)
        .map_err(|e| Error::io("open", &lib.steamapps(), &e))?;
    let host_name = app.manifest.file_name().unwrap_or_default();
    let copy = || {
        steamapps
            .copy_in(OsStr::new(&dst), &host_dir, host_name)
            .map_err(|e| Error::io("copy", &app.manifest, &e))
    };
    // A link, fifo or folder at the sandbox's manifest is no manifest of
    // its own: the copy replaces a link or a fifo, a folder fails it.
    let own = match steamapps
        .open_regular(OsStr::new(&dst))
        .map_err(|e| Error::io("read", &dst_path, &e))?
    {
        Opened::Regular(file, _) => bounded(file, &dst_path)?,
        Opened::Missing | Opened::NotRegular => {
            copy()?;
            return Ok(false);
        }
    };
    let host = host_dir
        .read_regular(host_name, MANIFEST_BYTES_MAX)
        .map_err(|e| Error::io("read", &app.manifest, &e))?
        .ok_or_else(|| {
            Error::io(
                "read",
                &app.manifest,
                &io::Error::from(io::ErrorKind::NotFound),
            )
        })?;
    if !host_ahead(app, &host, &own) {
        return Ok(false);
    }
    let purged = match upper::purge(ctx, &target.home, &lib.path, &app.installdir)? {
        Purge::ThroughLink => {
            upper::note(links, &lib.path);
            return Ok(false);
        }
        purge => purge == Purge::Purged,
    };
    copy()?;
    Ok(purged)
}

/// The bytes of the open manifest `file` at `path`, at most
/// [`MANIFEST_BYTES_MAX`].
fn bounded(file: fs::File, path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io::Read::read_to_end(
        &mut io::Read::take(file, MANIFEST_BYTES_MAX + 1),
        &mut bytes,
    )
    .map_err(|e| Error::io("read", path, &e))?;
    if bytes.len() as u64 > MANIFEST_BYTES_MAX {
        let e = io::Error::new(
            io::ErrorKind::InvalidData,
            format!("larger than {MANIFEST_BYTES_MAX} bytes"),
        );
        return Err(Error::io("read", path, &e));
    }
    Ok(bytes)
}

/// The desktop's manifest of `app` (`host`) is ahead of the sandbox's
/// (`own`): a higher buildid, or the same buildid with other depot
/// manifests while the desktop is fully installed and the sandbox has an
/// update pending (a depot of another app updates without the buildid
/// moving; depot ids carry no order, the pending flag is the verdict). A
/// sandbox manifest that does not parse counts as buildid 0.
fn host_ahead(app: &InstalledApp, host: &[u8], own: &[u8]) -> bool {
    let mine = Manifest::parse(own).ok();
    let (buildid, flags) = mine.as_ref().map_or((0, 0), |m| (m.buildid, m.state_flags));
    if app.buildid != buildid {
        return app.buildid > buildid;
    }
    app.state_flags == FULLY_INSTALLED && flags & UPDATE_PENDING != 0 && depots(host) != depots(own)
}

/// `InstalledDepots` as (depot, manifest gid), in file order.
fn depots(bytes: &[u8]) -> Vec<(String, String)> {
    let Ok(doc) = Doc::parse(bytes) else {
        return Vec::new();
    };
    let block = ["AppState", "InstalledDepots"];
    doc.keys(&block)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|depot| {
            let gid = doc.get(&["AppState", "InstalledDepots", depot, "manifest"])?;
            Some((depot.to_owned(), gid.to_owned()))
        })
        .collect()
}

/// `names` joined for a progress line.
fn list(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}
