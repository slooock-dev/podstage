//! The lookups behind a [`RunSpec`]: the one part of the argument builder
//! that reads the host. Every check that can refuse runs before podman is
//! asked for anything (seccomp profile, CDI spec).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_proto::{Code, Sid};

use crate::config::{self, Config, EXPERIMENTAL, SANDBOX_HOME, SandboxConfig, is_system_path};
use crate::error::{Error, Result};
use crate::fsx::absent;
use crate::games::model::Game;
use crate::games::mounts::{self, Cause, HomeLink};
use crate::paths::{self, GPU_VENDOR_VAR};
use crate::podman::gpu::{self, Vendor};
use crate::podman::{cdi, cgroup, nvidia, seccomp};
use crate::run::Ctx;
use crate::sandbox::overlay;

use super::links::{self, Session};
use super::rows::{self, Judge};
use super::{
    Bind, CALLER_ENV, Folder, HOST_ENV, LeftOut, LinkedHome, Mode, Mount, NvidiaFiles, Parts,
    RunSpec, Storage, host,
};
use super::{data, vaults};
pub(super) use crate::games::places::spellable;
use crate::games::places::{self, Guards, HostFolders, Own, SessionReach};

/// What [`gather_at`] takes from the host besides the config and the
/// program's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// The folder the host's `/sys`, `/dev` and `/usr` lie below.
    pub root: PathBuf,
    /// The session's `/home/<user>` link ([`super::home_link`]).
    pub link: Option<HomeLink>,
}

impl Host {
    /// This host: `/`, and the link of the host home as it resolves now.
    pub fn this(ctx: &Ctx) -> Host {
        Host {
            root: PathBuf::from("/"),
            link: places::home_link_here(ctx),
        }
    }
}

/// [`gather_at`] on this host.
pub fn gather(ctx: &Ctx, cfg: &Config, sid: &Sid, mode: Mode, parts: Parts) -> Result<RunSpec> {
    gather_at(ctx, cfg, sid, mode, parts, &Host::this(ctx))
}

/// The [`RunSpec`] of the session `sid` in `mode` on `host`. A folder that
/// cannot be mounted as it stands is left out with its `Cause`
/// (`RunSpec::left_out`); a start that cannot be right is refused:
///
/// - `Code::GpuUnknown`: no override and no card of a known vendor;
/// - `Code::NotFound`: no such sandbox, or a HOME, share dir, mount, bind
///   source, save vault or vault lock that is not on the host (podman
///   would create it empty);
/// - `Code::Invalid`: a HOME, share dir or data folder that `-v` cannot
///   spell, an overlay storage with `,`, a bind over the HOME, its
///   `.cache/podstage`, the share dir or `/home`, a bind from a guarded
///   folder (the program's own, the saves, another sandbox's HOME: `own`),
///   a save vault bind meeting a guarded folder other than the saves, a
///   bind through a link or a part that cannot be resolved, an environment
///   variable the session does not take, [`Sid::RUNTIME`] without
///   [`Parts::runtime`] or a sandbox with it.
///
/// The save vault binds come from [`Parts::syncing`] only, for a sandbox
/// session (`vaults`); the runtime session has none. A sandbox session
/// also binds `DATA_DIR/locks` and the folders of
/// [`Parts::shared_prefixes`] and gets `PS_DATA_DIR`. Creates nothing but
/// the seccomp profile and the CDI spec.
pub fn gather_at(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    mode: Mode,
    parts: Parts,
    on: &Host,
) -> Result<RunSpec> {
    let host = on.root.as_path();
    let vendor = gpu::vendor_at(ctx, &host.join("sys"));
    if vendor == Vendor::Unknown {
        return Err(gpu_unknown());
    }
    let runtime = parts.runtime_home.as_deref();
    let (home, sandbox) = home_of(ctx, cfg, sid, runtime)?;
    let share_dir = ctx.paths.share_dir(sid);
    // A `,` breaks only an overlay option; the overlay storage is the one
    // whole folder that reaches one (upper and work below it).
    let whole = [
        ("the sandbox HOME", home.clone(), false),
        ("the share dir", share_dir.clone(), false),
        ("the data folder", ctx.paths.data_dir.clone(), false),
        ("the overlay storage", overlay::root(ctx, &home), true),
    ];
    for (what, path, comma) in whole {
        if !spellable(&path, comma) {
            let chars = if comma { "':' or ','" } else { "':'" };
            return Err(Error::new(
                Code::Invalid,
                format!(
                    "{what} {} holds {chars} or is not UTF-8, which podman's -v cannot spell",
                    path.display()
                ),
            ));
        }
    }
    must_be_dir(&home, "the sandbox HOME")?;
    must_be_dir(&share_dir, "the share dir")?;
    let home_link = on.link.clone().map(|link| LinkedHome {
        link,
        dir: ctx.paths.data_dir.join("setup").join("home-link"),
    });
    let link = home_link.as_ref().map(|l| &l.link);
    let mut mount = Mounting::new(ctx, cfg, &home, sandbox, link)?;
    let mut left_out = Vec::new();
    let scan = places::KeptLibraries::for_call();
    let (mut libs, folders) = mount.judged(&parts.mounts, &scan, &mut left_out)?;
    if parts.steamapps.is_some() {
        libs.clear();
    }
    let own = mount.own();
    let judge = mount.judge(&own);
    if let Some(games) = &parts.updates {
        libs = judge.updating(libs, games, &mut left_out);
    }
    let mut binds = judge.binds(&parts.binds)?;
    if let Some(s) = sandbox {
        let saves = vaults::binds(ctx, &s.name, &parts.vaults, &own, link, &binds)?;
        binds.extend(saves);
        let data = data::binds(ctx, &parts.shared_prefixes, &own, link, &binds)?;
        binds.extend(data);
    }
    if let Some(steamapps) = parts.steamapps {
        must_be_dir(&steamapps, "the folder for Steam's games")?;
        if !spellable(&steamapps, false) {
            return Err(Error::new(
                Code::Invalid,
                "the folder for Steam's games holds ':' or is not UTF-8, which podman's -v \
                 cannot spell",
            ));
        }
        binds.push(Bind {
            host: steamapps,
            dest: Path::new(SANDBOX_HOME).join(paths::steam_home::STEAMAPPS),
            read_only: false,
        });
    }
    let env = env(cfg, &parts.env, runtime.is_some())?;
    let session = Session {
        libs: &libs,
        folders: &folders,
        binds: &binds,
        home: &home,
        share: &share_dir,
    };
    let (libs, folders) = mount.linked(&session, &parts.others_write, &mut left_out)?;

    let seccomp::Asked {
        profile: seccomp,
        manager,
        gid,
    } = seccomp::asked(ctx, host)?;
    if gid.is_none() {
        log::warn!("{sid}: no group for the input devices, the session gets no gamepad");
    }
    let (cdi_dir, nvidia_files) = match vendor {
        Vendor::Nvidia => {
            let part = nvidia::in_use(ctx, host);
            let files = host::nvidia_files_with(host, part.as_ref());
            (cdi::spec(ctx, part.as_ref())?, files)
        }
        _ => (None, NvidiaFiles::default()),
    };
    for path in [Some(&seccomp), cdi_dir.as_ref()].into_iter().flatten() {
        if !spellable(path, false) {
            return Err(Error::new(
                Code::Invalid,
                format!("{} holds ':' or is not UTF-8", path.display()),
            ));
        }
    }
    let mut ports = Vec::new();
    for p in parts.ports {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    Ok(RunSpec {
        sid: sid.clone(),
        instance: ctx.paths.instance.clone(),
        container: ctx.paths.container_name(sid),
        image: ctx.paths.session_image(),
        mode,
        attach: mode == Mode::Shell,
        vendor,
        cdi_dir,
        seccomp,
        cgroup_parent: manager.as_deref() == Some(cgroup::SYSTEMD),
        device_group: gid.is_some(),
        home,
        share_dir,
        session_bin: ctx.paths.session_binary(),
        lan: None,
        data_dir: sandbox.map(|_| ctx.paths.data_dir.clone()),
        libraries: libs,
        folders,
        binds,
        home_link,
        env,
        ports,
        nvidia: nvidia_files,
        devices: host::devices(host),
        left_out,
    })
}

/// What a session of `sid` reaches of `game`'s files: the libraries and
/// the folders its start mounts for the game alone (`mounts::for_session`,
/// the sandbox's extra mounts), judged and link-checked by the same
/// [`Mounting`] as [`gather_at`], and the game folder `DATA_DIR/games/<id>`
/// the start binds for an owned prefix. A row the start leaves out is not
/// reached; read-only rows are, through their overlay. A game row that is
/// no folder on the host yet counts: the start mounts it once it is there,
/// and a game whose folder is gone does not run. Reads the host library
/// lists through `libs`, which the reads of one call, or of a page between
/// its refresh points, share. An error of the start's own (no such
/// sandbox, a missing extra mount) is [`SessionReach::unknown`]: that
/// start is refused by itself.
pub fn reach(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    game: &Game,
    libs: &places::KeptLibraries,
) -> SessionReach {
    let link = places::home_link_here(ctx);
    let found = || -> Result<Vec<PathBuf>> {
        let (home, sandbox) = home_of(ctx, cfg, sid, None)?;
        let mut mount = Mounting::new(ctx, cfg, &home, sandbox, link.as_ref())?;
        let (rows, missing) = mounts::for_session(std::slice::from_ref(game));
        let absent = missing
            .into_iter()
            .filter(|m| m.cause == Cause::Absent)
            .map(|m| m.path);
        let rows: Vec<Mount> = rows
            .into_iter()
            .map(|r| Mount {
                path: r.path,
                writable: r.writable,
            })
            .collect();
        let mut left_out = Vec::new();
        let (kept_libs, folders) = mount.judged(&rows, libs, &mut left_out)?;
        let session = Session {
            libs: &kept_libs,
            folders: &folders,
            binds: &[],
            home: &home,
            share: &ctx.paths.share_dir(sid),
        };
        let (libs, folders) = mount.linked(&session, &[], &mut left_out)?;
        let owned = mounts::owned_prefix(game).then(|| data::game_folder(ctx, &game.id));
        Ok(libs
            .into_iter()
            .chain(folders)
            .map(|f| f.path)
            .chain(absent)
            .chain(owned)
            .collect())
    };
    match found() {
        Ok(folders) => SessionReach::new(folders, link),
        Err(e) => {
            log::debug!(
                "{sid}: what the session reaches of {} is not known: {e}",
                game.id
            );
            SessionReach::unknown()
        }
    }
}

/// The judgement of a session's mounts, shared by [`gather_at`] and
/// [`reach`]: the guarded folders of its HOME, the libraries, the rows and
/// extra mounts, and the link check. Two copies of it would let a save
/// pair pass on a folder the start leaves out, silently.
struct Mounting<'a> {
    ctx: &'a Ctx,
    cfg: &'a Config,
    home: &'a Path,
    sandbox: Option<&'a SandboxConfig>,
    link: Option<&'a HomeLink>,
    guards: Guards,
    host_folders: Option<Arc<HostFolders>>,
}

impl<'a> Mounting<'a> {
    fn new(
        ctx: &'a Ctx,
        cfg: &'a Config,
        home: &'a Path,
        sandbox: Option<&'a SandboxConfig>,
        link: Option<&'a HomeLink>,
    ) -> Result<Mounting<'a>> {
        Ok(Mounting {
            ctx,
            cfg,
            home,
            sandbox,
            link,
            guards: Guards::of(ctx, cfg)?,
            host_folders: None,
        })
    }

    /// The guarded folders of this session's HOME.
    fn own(&self) -> Own<'_> {
        match self.sandbox {
            Some(s) => self.guards.of_sandbox(&s.name),
            None => self.guards.of_home(self.home),
        }
    }

    fn judge<'j>(&'j self, own: &'j Own<'j>) -> Judge<'j> {
        Judge {
            ctx: self.ctx,
            home: self.home,
            link: self.link,
            own,
        }
    }

    /// The libraries of the scan `scan` holds and the folders (the rows
    /// `mounts`, then the sandbox's extra mounts) the start keeps, before
    /// the link check.
    fn judged(
        &mut self,
        mounts: &[Mount],
        scan: &places::KeptLibraries,
        left_out: &mut Vec<LeftOut>,
    ) -> Result<(Vec<Folder>, Vec<Folder>)> {
        let host_folders = rows::library_paths(self.ctx, scan, left_out)?;
        let library_rw = self.sandbox.is_some_and(|s| s.library_rw);
        let libs = {
            let own = self.own();
            self.judge(&own)
                .libraries(&host_folders, library_rw, left_out)
        };
        let mut wanted = Vec::new();
        for m in mounts {
            if !m.path.is_absolute() {
                return Err(Error::new(
                    Code::Invalid,
                    format!("mount {} is not absolute", m.path.display()),
                ));
            }
            wanted.push(rows::row(m.path.clone(), m.writable));
        }
        if let Some(s) = self.sandbox {
            wanted.extend(rows::extra_mounts(self.ctx, s, left_out)?);
        }
        let folders = {
            let own = self.own();
            self.judge(&own).folders(wanted, left_out)?
        };
        self.host_folders = Some(host_folders);
        Ok((libs, folders))
    }

    /// The libraries and folders of `session` the link check keeps. This
    /// session's own HOME and plain rows count as writable beside the
    /// config's, and what the other sessions' states name (`others`).
    fn linked(
        &self,
        session: &Session,
        others: &[PathBuf],
        left_out: &mut Vec<LeftOut>,
    ) -> Result<(Vec<Folder>, Vec<Folder>)> {
        let this: Vec<PathBuf> = std::iter::once(self.home.to_path_buf())
            .chain(
                session
                    .folders
                    .iter()
                    .filter(|f| matches!(f.storage, Storage::Plain))
                    .map(|f| f.path.clone()),
            )
            .chain(others.iter().cloned())
            .collect();
        let none = HostFolders::default();
        let host_folders = self.host_folders.as_deref().unwrap_or(&none);
        // A library under an unjudged root is left out by `judged`; a row
        // or bind through a link below one is left out or refused here.
        let writable = places::writable(
            self.ctx,
            self.cfg,
            &self.guards,
            host_folders,
            self.link,
            &this,
        )?
        .with_unjudged();
        links::check(session, &writable, self.link, left_out)
    }
}

/// The HOME and the config entry: a sandbox's from its entry, the runtime
/// session's from [`Parts::runtime`].
fn home_of<'c>(
    ctx: &Ctx,
    cfg: &'c Config,
    sid: &Sid,
    runtime: Option<&Path>,
) -> Result<(PathBuf, Option<&'c SandboxConfig>)> {
    if *sid == Sid::RUNTIME {
        let given = runtime.ok_or_else(|| {
            Error::new(
                Code::Invalid,
                "the runtime session is started by the local runtime start only",
            )
        })?;
        let home = paths::normalize(given);
        let problem = if !home.is_absolute() {
            Some("must be absolute")
        } else if is_system_path(&home) {
            Some("must not be a system folder")
        } else {
            config::folders::home_problem(&ctx.paths, &home)
        };
        if let Some(problem) = problem {
            return Err(Error::new(
                Code::Invalid,
                format!("HOME folder {}: {problem}", home.display()),
            ));
        }
        return Ok((home, None));
    }
    if runtime.is_some() {
        return Err(Error::new(
            Code::Invalid,
            format!(
                "the runtime session's parts are not for sandbox {sid}, whose HOME comes from its config entry"
            ),
        ));
    }
    let sandbox = cfg
        .sandboxes
        .iter()
        .find(|s| s.name == *sid)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no sandbox named {sid}")))?;
    let home = cfg.home_dir(&ctx.paths, sandbox)?;
    Ok((paths::normalize(&home), Some(sandbox)))
}

/// The fixed variables, the experimental ones, and the caller's: keys of
/// [`CALLER_ENV`], any key the host does not set with `wide` (the runtime
/// session, [`Parts::runtime`]).
fn env(
    cfg: &Config,
    given: &BTreeMap<String, String>,
    wide: bool,
) -> Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::from([("SDL_JOYSTICK_DISABLE_UDEV".to_owned(), "1".to_owned())]);
    env.extend(cfg.experimental_env());
    for (key, value) in given {
        let why = if !is_name(key) || value.contains('\0') {
            Some("not a variable name, or a value with a NUL byte")
        } else if HOST_ENV.contains(&key.as_str()) || EXPERIMENTAL.iter().any(|e| e.env == key) {
            Some("the host sets it")
        } else if !CALLER_ENV.contains(&key.as_str()) && !wide {
            Some("the session does not take it; only runtime start --env passes others")
        } else {
            None
        };
        if let Some(why) = why {
            return Err(Error::new(
                Code::Invalid,
                format!("environment variable {key}: {why}"),
            ));
        }
        env.insert(key.clone(), value.clone());
    }
    Ok(env)
}

fn is_name(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

pub(super) fn must_be_dir(path: &Path, what: &str) -> Result<()> {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(not_found(what, path)),
        Err(e) if absent(&e) => Err(not_found(what, path)),
        Err(e) => Err(Error::io("look at", path, &e)),
    }
}

pub(super) fn gpu_unknown() -> Error {
    Error::new(
        Code::GpuUnknown,
        format!(
            "no graphics card of a known vendor found; set {GPU_VENDOR_VAR} to nvidia, amd or intel"
        ),
    )
}

/// A bind of `host` at its own path (`/home/<user>` unaliased by `link`).
pub(super) fn bind(host: PathBuf, read_only: bool, link: Option<&HomeLink>) -> Bind {
    Bind {
        dest: rows::unaliased(host.clone(), link),
        host,
        read_only,
    }
}

/// Refuses the first bind of `out` (`Code::Invalid`, "`label` <host>:
/// why") whose paths cannot be spelled, whose host path meets a guarded
/// folder by `hit`, or that lands where a bind of `taken` lands.
pub(super) fn check_binds(
    out: &[Bind],
    label: &str,
    hit: impl Fn(&Path) -> Option<PathBuf>,
    taken: &[Bind],
) -> Result<()> {
    for b in out {
        let why = if !spellable(&b.host, false) || !spellable(&b.dest, false) {
            "a path holds ':' or is not UTF-8".to_owned()
        } else if let Some(folder) = hit(&b.host) {
            Cause::OwnFolder(folder).detail()
        } else if taken.iter().any(|t| t.dest == b.dest) {
            "a second bind of one destination".to_owned()
        } else {
            continue;
        };
        return Err(Error::new(
            Code::Invalid,
            format!("{label} {}: {why}", b.host.display()),
        ));
    }
    Ok(())
}

pub(super) fn not_found(what: &str, path: &Path) -> Error {
    Error::new(
        Code::NotFound,
        format!(
            "{what} {} is not on this host; podman would create it empty, so the session does not start",
            path.display()
        ),
    )
}
