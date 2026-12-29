//! The session files of a sandbox start (F-GAM-09), written before `podman
//! run` and the same for every surface: in the sandbox HOME the games list,
//! one stub per kept game, the staged binary and the art copies; in the
//! share dir `session.json`. Before them, the host files the session's
//! binds and its runner need ([`anchors`]). [`parts`] gives the parts of
//! the start's `podman run` that come from the kept games.
//!
//! Every file below the HOME and the share dir is reached beneath that root
//! with no link followed and written through a temp file and a rename
//! (session-files contract, Opening and Roots): a game in the session can
//! make any folder below the HOME a link, and a write through it would land
//! where the game chose, silently.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::session_files::paths::{BACKUPS_LOCK, GAMES};
use podstage_proto::session_files::{GamesFile, Ordered, TextMap};
use podstage_proto::{Code, GameId, Sid};
use sha2::{Digest, Sha256};

use crate::config::{Config, Language, SANDBOX_HOME, SandboxConfig};
use crate::error::{Error, Result};
use crate::fsx::{Folder, Kind as Entry, Opened};
use crate::games::art::{self, copy::NoPicture};
use crate::games::manifest::{self, Given};
use crate::games::mo2::shlex;
use crate::games::model::{self, Game, Kind, Reason, Roots};
use crate::games::mounts;
use crate::games::own::Fence;
use crate::locks;
use crate::podman::argv::{Bind, Host, Mount, Parts, Vaults};
use crate::podman::ports::{Port, Proto};
use crate::prefix::lock;
use crate::run::Ctx;
use crate::runner::STAGED;
use crate::saves::plan::{SavePlan, make_lock};
use crate::sources::proton::{self, Resolved};
use crate::sys;

mod app;
mod share;

pub use app::{App, FALLBACK_MODE, LAUNCHER, command as app_command};
pub use share::{ANDROID_ORIGIN, stream_ports};

/// Beside the games list (`paths::GAMES`): the stub folder, the art
/// copies.
const LAUNCHERS: &str = "launchers";
const ART: &str = "art";
/// The runner's subcommand a stub runs.
const GAME_RUN: &str = "game-run";

/// The games of one start, as the start decided them: the kept games in
/// their order, the shown games it left out with the first reason of each,
/// the save plan of the kept games (`saves::plan::for_session`, which made
/// the vault folders, their locks, the save locks and `pairs.json`), the
/// autostart when it is kept, and the app the session shows.
pub struct SessionGames {
    pub kept: Vec<Game>,
    pub left_out: Vec<(GameId, Reason)>,
    pub save_plan: SavePlan,
    pub autostart: Option<GameId>,
    pub app: App,
}

/// Writes the session files of sandbox `sid` (its HOME as `cfg` names it)
/// after [`anchors`]: the games list (`games.json`: the kept games in their
/// order, then each shown game `left_out` names, with its reason) when its
/// bytes change; one stub per kept game (mode 0755), every other `*.sh` of
/// the stub folder removed, a stale one would start a game the list no
/// longer names; the running program as the staged binary when its SHA-256
/// differs; the art copies, a copy no game names removed; `session.json`
/// in the share dir, emptied first, with `games.app`. The surface and the
/// resolution are the sandbox's in `cfg`: a start that overrides either
/// passes the config with the override set.
///
/// `started` is the start's one stamp (R-RUN-03): the games list, the share
/// dir and `PS_STARTED` carry it; another value makes the stop request and
/// the `playing.json` check miss, silently.
///
/// Returns one line per game whose Proton the host lacks and per picture
/// not copied, for the start's log: in the launcher a greyed tile is all
/// that shows of either. `Code::NotFound` for an unknown sandbox; a lock
/// in place that is no regular file, a list past the contract's limits and
/// a link below the HOME refuse the start.
pub fn write(
    ctx: &Ctx,
    cfg: &Config,
    sid: &Sid,
    games: &SessionGames,
    started: u64,
) -> Result<Vec<String>> {
    let sandbox = sandbox_of(cfg, sid)?;
    let home = cfg.home_dir(&ctx.paths, sandbox)?;
    anchors(ctx, &games.kept)?;
    let shown = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)?;
    let kept_ids: BTreeSet<&GameId> = games.kept.iter().map(|g| &g.id).collect();
    let mut listed: Vec<(&Game, Option<String>)> = games.kept.iter().map(|g| (g, None)).collect();
    for game in shown.iter().filter(|g| !kept_ids.contains(&g.id)) {
        if let Some((_, why)) = games.left_out.iter().find(|(id, _)| *id == game.id) {
            listed.push((game, Some(why.detail())));
        }
    }

    let (own_rel, games_name) = split(GAMES)?;
    let at = home.join(own_rel);
    let own = open_below(&home, own_rel, &at)?;
    let mut notes = Vec::new();
    let all: Vec<&Game> = listed.iter().map(|(g, _)| *g).collect();
    let fence = art::copy::fence(ctx, cfg);
    let mut copies = copy_art(&own, &at, &fence, &all, &mut notes)?;
    let link = Host::this(ctx).link;
    let mut lines = Vec::new();
    let mut records = Vec::with_capacity(listed.len());
    for (game, why) in listed {
        let proton = resolved(ctx, game, &home);
        if !proton.problem.is_empty() {
            let then = match game.kind {
                Kind::Proton => "only Big Picture starts it on Steam's choice",
                _ => "the game does not start",
            };
            lines.push(format!("{}: {}, {then}", game.name, proton.problem));
        }
        let given = Given {
            sandbox: sid,
            proton: &proton,
            left_out: why,
            vault: games.save_plan.vaults.get(&game.id).map(PathBuf::as_path),
            art: copies.remove(&game.id).unwrap_or_default(),
            link: link.as_ref(),
        };
        records.push(manifest::record(ctx, game, given));
    }
    let file = GamesFile {
        version: manifest::VERSION,
        sandbox: sid.clone(),
        started,
        language: language(cfg.app.language).to_owned(),
        guide_hold_ms: u64::from(cfg.host.guide_hold_ms),
        autostart: games
            .autostart
            .as_ref()
            .filter(|id| kept_ids.contains(id))
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default(),
        games: records,
    };
    replace(&own, &at, games_name, &manifest::bytes(&file)?, 0o644)?;
    write_stubs(&own, &at, &games.kept)?;
    stage_binary(ctx, &home)?;
    share::write(ctx, cfg, sandbox, started, games.app)?;
    lines.extend(notes);
    Ok(lines)
}

/// Makes, each when missing, what the session's binds and its runner need
/// on the host before `gather` runs (session-files contract, Bases and
/// Locks): the lock folder `DATA_DIR/locks`, the prefix lock of each of
/// `kept` with a host prefix, and for each game on a prefix this program
/// owns ([`mounts::owned_prefix`]) its folder `DATA_DIR/games/<game>` with
/// `.backups.lock`. `gather` refuses a missing bind source (podman would
/// make it empty) and the runner never makes a lock: the lock folder is
/// read-only in the session, and a missing lock exits 1 there. A lock in
/// place that is no regular file refuses the start (`Code::Invalid`). The
/// vault folders, their locks and the save locks are the save plan's.
pub fn anchors(ctx: &Ctx, kept: &[Game]) -> Result<()> {
    let locks_dir = ctx.paths.locks_dir();
    let locks = Folder::own(&locks_dir).map_err(|e| Error::io("create", &locks_dir, &e))?;
    let games_dir = ctx.paths.games_dir();
    for game in kept {
        if let Some(host) = game.prefix().host_folder() {
            let name = lock::name(host.path());
            make_lock(&locks, &locks_dir.join(&name), OsStr::new(&name))?;
        }
        if mounts::owned_prefix(game) {
            let dir = games_dir.join(game.id.as_str());
            let folder = Folder::own(&games_dir)
                .and_then(|f| f.open_below(&[OsStr::new(game.id.as_str())], true))
                .map_err(|e| Error::io("create", &dir, &e))?;
            make_lock(&folder, &dir.join(BACKUPS_LOCK), OsStr::new(BACKUPS_LOCK))?;
        }
    }
    Ok(())
}

/// The ports of `session.json` as the session publishes them and the
/// start probes them first: RTSP over TCP; video, control, audio and the
/// browser stream over UDP.
pub fn ports(sandbox: &SandboxConfig) -> Result<Vec<Port>> {
    let ports = stream_ports(sandbox)?;
    let browser = ports.browser.map(|port| Port {
        proto: Proto::Udp,
        port,
    });
    let mut all = vec![
        Port {
            proto: Proto::Tcp,
            port: ports.rtsp,
        },
        Port {
            proto: Proto::Udp,
            port: ports.video,
        },
        Port {
            proto: Proto::Udp,
            port: ports.control,
        },
        Port {
            proto: Proto::Udp,
            port: ports.audio,
        },
    ];
    all.extend(browser);
    Ok(all)
}

/// The parts of the start's `podman run` that come from its games: the
/// vaults of the save plan ([`Parts::syncing`]); the games on a prefix this
/// program owns ([`Parts::shared_prefixes`]), exactly the ones whose folder
/// `mounts::for_session` leaves out, by the one predicate
/// [`mounts::owned_prefix`]; the game folders; the save staging binds; the
/// stream ports of `session.json`; `PS_STARTED` and `PS_SAVES_VAULT` (the
/// vault roots, the spelling of the games list's vaults; unset when no
/// kept game syncs). One log line per folder the session goes without. The
/// start adds the own-file binds.
pub fn parts(
    sandbox: &SandboxConfig,
    games: &SessionGames,
    started: u64,
) -> Result<(Parts, Vec<String>)> {
    let plan = &games.save_plan;
    let owned = games
        .kept
        .iter()
        .filter(|g| mounts::owned_prefix(g))
        .map(|g| g.id.clone())
        .collect();
    let mut parts = Parts::syncing(Vaults {
        sandbox: plan.sandbox_vaults.clone(),
        shared: plan.shared_vaults.clone(),
    })
    .shared_prefixes(owned);
    let (rows, missing) = mounts::for_session(&games.kept);
    parts.mounts = rows
        .into_iter()
        .map(|r| Mount {
            path: r.path,
            writable: r.writable,
        })
        .collect();
    parts.binds = plan
        .binds
        .iter()
        .map(|b| Bind {
            host: b.host.clone(),
            dest: b.dest.clone(),
            read_only: false,
        })
        .collect();
    parts
        .env
        .insert("PS_STARTED".to_owned(), started.to_string());
    let vaults = plan.env();
    if !vaults.is_empty() {
        parts.env.insert("PS_SAVES_VAULT".to_owned(), vaults);
    }
    parts.ports = ports(sandbox)?;
    let lines = missing
        .iter()
        .map(|m| {
            format!(
                "game {}: folder {} not mounted: {}",
                m.game,
                m.path.display(),
                m.cause.detail()
            )
        })
        .collect();
    Ok((parts, lines))
}

fn sandbox_of<'c>(cfg: &'c Config, sid: &Sid) -> Result<&'c SandboxConfig> {
    cfg.sandboxes
        .iter()
        .find(|s| &s.name == sid)
        .ok_or_else(|| {
            Error::new(Code::NotFound, format!("no sandbox {sid}")).with("sandbox", sid.as_str())
        })
}

/// The config's language as the launcher reads it: `auto`, `en`, `de`.
fn language(language: Language) -> &'static str {
    match language {
        Language::Auto => "auto",
        Language::En => "en",
        Language::De => "de",
    }
}

/// `sources::proton::resolve`, a refusal as the game's problem: a Steam
/// file that cannot be read leaves this game without a Proton to name, not
/// the start without its games.
fn resolved(ctx: &Ctx, game: &Game, home: &Path) -> Resolved {
    proton::resolve(ctx, game, home).unwrap_or_else(|e| Resolved {
        path: String::new(),
        name: game.compat_tool.trim().to_owned(),
        problem: format!("Proton could not be looked up: {}", e.detail),
    })
}

/// A path below the HOME as the contract names it: its folder and its
/// file name. Writer and readers take the path from one constant.
fn split(rel: &'static str) -> Result<(&'static str, &'static str)> {
    rel.rsplit_once('/')
        .ok_or_else(|| Error::new(Code::Internal, format!("{rel} names no folder")))
}

/// The folder `rel` below `base` (at `path`), made, no link followed.
fn open_below(base: &Path, rel: &str, path: &Path) -> Result<Folder> {
    let names: Vec<&OsStr> = rel.split('/').map(OsStr::new).collect();
    Folder::open_beneath(base, &names, true).map_err(|e| Error::io("open", path, &e))
}

fn sub(folder: &Folder, at: &Path, name: &str) -> Result<Folder> {
    folder
        .open_below(&[OsStr::new(name)], true)
        .map_err(|e| Error::io("open", &at.join(name), &e))
}

/// Writes `bytes` as `name` of `folder` (at `at`) with exactly `mode`,
/// through a temp file and a rename, unless a regular file with these
/// bytes and this mode is there.
fn replace(folder: &Folder, at: &Path, name: &str, bytes: &[u8], mode: u32) -> Result<()> {
    let file = OsStr::new(name);
    if same(folder, file, bytes, mode) {
        return Ok(());
    }
    folder
        .write_atomic(file, mode, |f| f.write_all(bytes))
        .map_err(|e| Error::io("write", &at.join(name), &e))
}

fn same(folder: &Folder, name: &OsStr, bytes: &[u8], mode: u32) -> bool {
    let Ok(Opened::Regular(file, meta)) = folder.open_regular(name) else {
        return false;
    };
    if meta.len() != bytes.len() as u64 || meta.permissions().mode() & 0o7777 != mode {
        return false;
    }
    let mut old = Vec::with_capacity(bytes.len());
    file.take(bytes.len() as u64 + 1)
        .read_to_end(&mut old)
        .is_ok()
        && old == bytes
}

/// The stub of game `id`: hands every start to the runner, with Steam's
/// launch chain or the launcher's extra arguments.
fn stub_text(id: &GameId) -> String {
    format!(
        "#!/bin/sh\nexec {SANDBOX_HOME}/{STAGED} {GAME_RUN} {} \"$@\"\n",
        shlex::quote(id.as_str())
    )
}

fn write_stubs(own: &Folder, at: &Path, kept: &[Game]) -> Result<()> {
    let dir = sub(own, at, LAUNCHERS)?;
    let path = at.join(LAUNCHERS);
    let mut wanted: BTreeSet<OsString> = BTreeSet::new();
    for game in kept {
        let name = format!("{}.sh", game.id);
        replace(&dir, &path, &name, stub_text(&game.id).as_bytes(), 0o755)?;
        wanted.insert(name.into());
    }
    let names = dir.names().map_err(|e| Error::io("list", &path, &e))?;
    for name in names {
        let bytes = name.as_encoded_bytes();
        let stub = bytes.ends_with(b".sh") && !bytes.starts_with(b".");
        if stub && !wanted.contains(&name) {
            remove_entry(&dir, &path, &name)?;
        }
    }
    Ok(())
}

/// Removes file or link `name` of `folder`; a folder stays.
fn remove_entry(folder: &Folder, at: &Path, name: &OsStr) -> Result<()> {
    let failed = |e: io::Error| Error::io("remove", &at.join(name), &e);
    match folder.lstat(name).map_err(failed)? {
        Some(meta) if meta.kind == Entry::Dir => Ok(()),
        Some(_) => folder.remove(name).map(|_| ()).map_err(failed),
        None => Ok(()),
    }
}

/// Copies each picture of `games` to `art/<id>-<slot>.<png|jpg>` when its
/// bytes differ, and removes the copies no game names; per game the slots
/// copied. The launcher shows the copies: the host files are not mounted
/// into the session. Each picture is read through [`art::copy::read`]: an
/// art value may name a file the session can swap for a link. A value
/// without a picture's name and a picture that is not there are skipped; a
/// picture refused or unreadable is one line in `notes` and no copy: the
/// start goes on.
fn copy_art(
    own: &Folder,
    at: &Path,
    fence: &Fence,
    games: &[&Game],
    notes: &mut Vec<String>,
) -> Result<BTreeMap<GameId, TextMap>> {
    let dir = sub(own, at, ART)?;
    let path = at.join(ART);
    let mut out = BTreeMap::new();
    let mut wanted: BTreeSet<OsString> = BTreeSet::new();
    for game in games {
        let mut slots = Vec::new();
        for slot in art::SLOTS {
            let value = art::slot_value(&game.art, slot).trim();
            if value.is_empty() {
                continue;
            }
            let picture = match art::copy::read(fence, value) {
                Ok(picture) => picture,
                Err(NoPicture::Name | NoPicture::Missing) => continue,
                Err(why) => {
                    notes.push(format!(
                        "{}: picture {value} not copied: {}",
                        game.name,
                        why.text()
                    ));
                    continue;
                }
            };
            let name = format!("{}-{slot}.{}", game.id, picture.ext);
            replace(&dir, &path, &name, &picture.data, 0o644)?;
            slots.push((slot.to_owned(), format!("{ART}/{name}")));
            wanted.insert(name.into());
        }
        out.insert(game.id.clone(), Ordered(slots));
    }
    let names = dir.names().map_err(|e| Error::io("list", &path, &e))?;
    for name in names.iter().filter(|n| !wanted.contains(*n)) {
        remove_entry(&dir, &path, name)?;
    }
    Ok(out)
}

/// The share dir of the runtime session made and emptied. It gets no
/// `session.json`: the runtime session runs no streamer.
pub fn runtime_share(ctx: &Ctx) -> Result<()> {
    share::empty(ctx, &Sid::RUNTIME).map(drop)
}

/// Copies the running program to the staged binary below `home` when its
/// length, mode or SHA-256 differs ([`copy_running`]). The stubs inside
/// the app sandbox run it, which sees the HOME but maybe not
/// `/run/podstage-bin`. A sandbox start stages it in [`write`]; the
/// runtime session's healthcheck runs it too.
pub fn stage_binary(ctx: &Ctx, home: &Path) -> Result<()> {
    let exe = exe_of(ctx)?;
    let (folder, name) = split(STAGED)?;
    let dir = open_below(home, folder, &home.join(folder))?;
    copy_running(exe, &dir, OsStr::new(name), &home.join(STAGED))
}

/// How long a start waits for another start's copy of the session binary.
const BIN_WAIT: Duration = Duration::from_secs(30);

/// Copies the running program to the session binary
/// (`Paths::session_binary`) when its length, mode or SHA-256 differs
/// ([`copy_running`]), under `podstage.lock` beside it: starts of two
/// sandboxes share the temp sibling. Every start calls it before
/// `gather`; each session binds the file read-only, and `podman exec`
/// runs it. A file replaced under a running session leaves that session
/// its own inode.
pub fn stage_session_binary(ctx: &Ctx) -> Result<()> {
    let exe = exe_of(ctx)?;
    let target = ctx.paths.session_binary();
    let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
        return Err(Error::new(
            Code::Internal,
            format!("{} names no file in a folder", target.display()),
        ));
    };
    // 0700 when made here: a folder others may write lets them swap the
    // binary every session runs before the next start copies it.
    crate::podman::argv::private_folder(folder)?;
    let dir = Folder::own(folder).map_err(|e| Error::io("create", folder, &e))?;
    let _guard = locks::file_lock(&folder.join("podstage.lock"), BIN_WAIT)?;
    copy_running(exe, &dir, name, &target)
}

fn exe_of(ctx: &Ctx) -> Result<&Path> {
    ctx.paths.exe.as_deref().ok_or_else(|| {
        Error::new(
            Code::Internal,
            "the running program's file is not known; a session needs its copy",
        )
    })
}

/// Copies the running program to `name` in `dir` (`shown` in messages)
/// when its length, mode 0755 or SHA-256 differs, through the temp
/// sibling `<name>.tmp` (a stale one left by a kill goes first) and a
/// rename with mode 0755: a session still running the old copy keeps its
/// inode. The length comes first, so a file a session grew is never read
/// whole. The digest and the copy read one open file ([`running`]).
fn copy_running(exe: &Path, dir: &Folder, name: &OsStr, shown: &Path) -> Result<()> {
    let read = |e: io::Error| Error::io("read", exe, &e);
    let mut src = File::open(running(exe)).map_err(read)?;
    let len = src.metadata().map_err(read)?.len();
    if let Ok(Opened::Regular(mut file, meta)) = dir.open_regular(name)
        && meta.permissions().mode() & 0o7777 == 0o755
        && meta.len() == len
        && sha256(&mut file).is_ok_and(|d| sha256(&mut src).is_ok_and(|s| s == d))
    {
        return Ok(());
    }
    src.seek(SeekFrom::Start(0)).map_err(read)?;
    dir.write_atomic_sibling(name, 0o755, |f| io::copy(&mut src, f).map(|_| ()))
        .map_err(|e| Error::io("write", shown, &e))
}

/// The file to copy as the running program: `/proc/self/exe`, the inode
/// that runs, when `exe` names this process's program, also once its file
/// was replaced or removed (the link then ends in ` (deleted)`). Read by
/// its path, a file replaced in place would stage the new build into
/// sessions while this build runs the host rules, and a removed one would
/// fail every start until the service restarts. Any other `exe` (a test's
/// stand-in) is read by its path.
fn running(exe: &Path) -> PathBuf {
    let mut deleted = exe.as_os_str().to_os_string();
    deleted.push(" (deleted)");
    match sys::self_exe_target() {
        Ok(link) if link == exe || link.as_os_str() == deleted => PathBuf::from(sys::SELF_EXE),
        _ => exe.to_path_buf(),
    }
}

fn sha256(file: &mut File) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::running;
    use crate::sys;

    #[test]
    fn test_the_running_program_is_read_through_its_proc_link() {
        // The test binary is the running program: read through
        // /proc/self/exe. Any other path is read by its path.
        let exe = sys::self_exe_target().unwrap();
        assert_eq!(running(&exe), PathBuf::from(sys::SELF_EXE));
        let stand_in = Path::new("/srv/elsewhere/podstage");
        assert_eq!(running(stand_in), stand_in);
    }
}
