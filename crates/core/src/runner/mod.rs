//! The roles of the binary inside a session: the game runner
//! (`podstage game-run`), the save engine's runs (`podstage saves ...`),
//! the image's checks (`podstage healthcheck`), and the helpers beside the
//! app ([`perf`], [`launch`]). The host writes its own static
//! binary into the sandbox HOME at every start ([`STAGED`]) and binds it
//! read-only at `/run/podstage-bin/podstage`, so the rules inside a
//! session are the host's.
//!
//! [`run`] is the one start path of every non-Steam game (F-GRN-01). One
//! run, in this order (R-SAV-29): refusals, the start folder, the command,
//! the prefix lock, the save lock, the build record, `playing.json`, the
//! engine's `pre`, stop signals deferred, the game, `post`, `played.json`,
//! `playing.json` removed, the locks closed. A game that cannot be spawned
//! (126, 127) still gets its `post` and `played.json`.
//!
//! What each step guards, each silent when broken:
//!
//! - The prefix lock is the one descriptor the game inherits and is closed,
//!   never unlocked: a game that outlives the runner keeps the prefix
//!   locked, else a second Wine server corrupts it (R-PLK-03).
//! - Engine runs never carry the save marker `PODSTAGE_SAVES_GAME`: a
//!   process carrying it counts as the game, and an engine run would keep
//!   an ended game running for every liveness check.
//! - After `pre`, SIGHUP, SIGINT and SIGTERM run a handler that does
//!   nothing (not `SIG_IGN`, which the game would inherit across exec and
//!   could no longer be stopped): a stopped runner would free the lock
//!   while Wine writes the prefix and skip `post`.
//! - The save lock `save-<game>.lock` is held from `pre` to `post`. Held by
//!   another session, the game runs without `pre` and `post`: two vaults
//!   would mirror one host folder at once.

pub mod chain;
pub mod claims;
pub mod launch;
pub mod perf;
pub mod umu;

mod engine;
mod files;
mod health;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use podstage_proto::api::GameKind;
use podstage_proto::session_files::ManifestGame;
use podstage_proto::session_files::limits::LOCK_FILE_WAIT;
use podstage_proto::session_files::paths::{GAMES, GAMES_DIR, LOCKS_DIR, SHARE_LOCKS};
use podstage_proto::{Code, GameId, Sid};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::prefix::lock::{self, Held, Holder};
use crate::run::{Attached, Cmd, Ctx};
use crate::saves::liveness::GAME_ENV;
use crate::sys::ProcRead;

pub use engine::{SavesRun, interim, saves};
pub(crate) use health::offline;
pub use health::{Check, PROBE, Status, checks, encoder_row, healthcheck};

/// A refused start: the game list does not read, the game is unknown or
/// cannot start here, its command cannot be built. The launcher matches
/// the literal; changed here, it shows no refusal line, silently.
pub const NOT_STARTABLE: i32 = 2;
/// The game's prefix lock is held: another session runs a game on it, a
/// host operation works on it, or a game on it runs in this session
/// (`EX_TEMPFAIL`). The launcher matches the literal, as for
/// [`NOT_STARTABLE`]. The engine's `saves` roles answer it for a vault
/// lock that stayed held.
pub const LOCK_BUSY: i32 = 75;
/// SIGINT reached the runner during `pre`: the game did not start.
pub const INTERRUPTED: i32 = 128 + SIGINT;
/// The start folder or a lock file cannot be opened.
pub const FAILED: i32 = 1;

/// The staged binary below the sandbox HOME. The stubs and the image's
/// entrypoint run it, the runner starts the engine with it.
pub const STAGED: &str = ".local/share/podstage/bin/podstage";

/// What a role inside a session takes from its process environment; the
/// CLI's `main` reads it, the core reads no environment.
#[derive(Debug, Clone)]
pub struct Inside {
    /// The share dir's app folder as the session sees it
    /// (`/run/podstage/app`, the one the app sandbox may write): the holder
    /// records of the locks the runner takes go to its `locks` folder.
    pub share: PathBuf,
    /// `PRESSURE_VESSEL_FILESYSTEMS_RW` and `_RO` as the runner got them
    /// (from Steam's launch chain). The game's own lists are appended.
    pub pv_rw: Option<OsString>,
    pub pv_ro: Option<OsString>,
    /// `STEAM_COMPAT_MOUNTS`: the libraries the host bound, for the
    /// healthcheck.
    pub libraries: Vec<PathBuf>,
    /// Where the system's files are: `/` in a session, a temp tree in a
    /// test. The healthcheck looks up `/dev` and the save binds below it.
    pub root: PathBuf,
    /// The session's sandbox (`PS_SESSION`, set by the host at the
    /// container's start). The games list and its claims must name it;
    /// None refuses every start.
    pub session: Option<Sid>,
    /// The vaults the host bound (`PS_SAVES_VAULT`): the session's vault
    /// root `<data>/saves/<sandbox>` and each shared vault
    /// `<data>/saves/_shared/<game>`. A vault of the games list syncs only
    /// as one of them.
    pub vaults: Vec<PathBuf>,
    /// The data folder (`PS_DATA_DIR`, set by the host at the container's
    /// start). Its `locks` and the game folders `games/<game>` are bound
    /// at their own path: the runner takes a lock only as a file of
    /// `<data>/locks` and writes a build record only into
    /// `<data>/games/<game>`. `<data>/locks` and `<data>/games` are opened
    /// as given, the lock file and the game folder with no link followed.
    /// None or a relative path refuses every start.
    pub data: Option<PathBuf>,
}

/// Starts game `id` of the session's games list in the sandbox HOME
/// (`ctx.paths.home`) and returns the runner's exit status: the game's
/// (`128 + n` when signal `n` ended it), [`NOT_STARTABLE`] for a refused
/// start, [`LOCK_BUSY`] when the prefix lock is held, [`FAILED`] when the
/// start folder or a lock file cannot be opened, 126 or 127 as a shell
/// gives them when the game cannot be spawned, [`INTERRUPTED`] for SIGINT
/// during `pre` (R-GRN-04).
///
/// `argv_tail` after a leading `--` is Steam's launch chain, run as given
/// (F-GRN-03); else extra arguments after the game's own (F-GRN-04).
///
/// Installs signal handlers for the rest of the process: call it as the
/// process's one role.
pub fn run(ctx: &Ctx, inside: &Inside, id: &GameId, argv_tail: &[String]) -> i32 {
    let (chain, extra) = split_args(argv_tail);
    let Some(home) = ctx.paths.home.clone() else {
        say("no HOME: the game list cannot be found");
        return NOT_STARTABLE;
    };
    let manifest = match files::manifest(&home) {
        Ok(m) => m,
        Err(line) => {
            say(&line);
            return NOT_STARTABLE;
        }
    };
    // The host's sid is the anchor of every claim: a list naming another
    // sandbox, its vault and record rewritten to match, reads as ours.
    let Some(session) = &inside.session else {
        say("no session sandbox is set (PS_SESSION); the game list cannot be checked");
        return NOT_STARTABLE;
    };
    if manifest.sandbox != *session {
        say(&format!(
            "the game list {} is of sandbox {}, this session is {session}",
            home.join(GAMES).display(),
            manifest.sandbox
        ));
        return NOT_STARTABLE;
    }
    let Some(data) = inside.data.as_deref().filter(|d| d.is_absolute()) else {
        say("no data folder is set (PS_DATA_DIR); the game's locks cannot be found");
        return NOT_STARTABLE;
    };
    let locks = data.join(LOCKS_DIR);
    let Some(game) = manifest.games.iter().find(|g| g.id == id.as_str()) else {
        say(&format!("no such game: {id}"));
        return NOT_STARTABLE;
    };
    let name = if game.name.is_empty() {
        id.as_str()
    } else {
        game.name.as_str()
    };
    // Before the folder: a game left out for its missing folder prints its
    // reason, not the failed change of folder.
    if !game.startable {
        say(&or(&game.reason, &format!("{name} cannot start here")));
        return NOT_STARTABLE;
    }
    if !game.cwd.is_empty()
        && let Err(e) = enterable(Path::new(&game.cwd))
    {
        say(&format!("{name}: cannot enter {}: {e}", game.cwd));
        return FAILED;
    }
    let env = environment(game, inside);
    let (cmd, tool, other) = if chain.is_empty() {
        let cmd = match direct(game, &extra, env) {
            Ok(cmd) => cmd,
            Err(line) => {
                say(&line);
                return NOT_STARTABLE;
            }
        };
        let tool = match game.kind {
            GameKind::Native => String::new(),
            _ => env_value(&cmd, "PROTONPATH"),
        };
        (cmd, tool, String::new())
    } else {
        let tool = chain::tool(&chain).to_owned();
        if let Some(line) = chain::note(game, &tool) {
            say(&line);
        }
        let other = if chain::differs(game, &tool) {
            chain::folder_name(&tool)
        } else {
            String::new()
        };
        (chain::command(game, &chain, env), tool, other)
    };
    let cmd = match game.cwd.as_str() {
        "" => cmd,
        dir => cmd.cwd(dir),
    };
    let since = files::local_now(ctx);
    let holder = |records: &Path| Holder {
        game: game.id.clone(),
        session: session.to_string(),
        records: records.to_path_buf(),
        since: since.clone(),
    };
    let records = inside.share.join(SHARE_LOCKS);
    let save_lock_path = (!game.vault.is_empty() && claims::vault(game, session, &inside.vaults))
        .then(|| locks.join(claims::save_lock_name(game)));
    let prefix_lock = match prefix_lock(ctx, game, name, &holder(&records), inside, &locks) {
        Ok(held) => held,
        Err(status) => {
            if status == LOCK_BUSY {
                files::refused(ctx, &home, id);
            }
            return status;
        }
    };
    let mut save_lock = None;
    let mut sync = !game.vault.is_empty();
    if sync {
        match &save_lock_path {
            None => {
                say(&format!(
                    "{name}: the save vault {} is no vault of this game; saves are not synced",
                    game.vault
                ));
                sync = false;
            }
            Some(path) => match lock::hold(ctx, path, &holder(&records), lock_wait()) {
                Ok(held) => save_lock = Some(held),
                Err(e) if e.code == Code::LockBusy => {
                    say(&format!(
                        "{name}: its saves sync in another session; this run starts without save sync"
                    ));
                    sync = false;
                }
                Err(e) => {
                    // Without it a second session's vault could mirror the
                    // same host folder at once.
                    say(&format!(
                        "{name}: save lock {} cannot be opened: {}",
                        path.display(),
                        e.detail
                    ));
                    return FAILED;
                }
            },
        }
    }
    files::build_record(ctx, game, session, &data.join(GAMES_DIR), &tool, &other);
    files::playing(ctx, &home, &manifest, id, name);
    let pid = std::process::id().to_string();
    if sync {
        let interrupt = Arc::new(AtomicBool::new(false));
        hook(SIGINT, &interrupt);
        let pre = engine::run(
            ctx,
            &home,
            &["pre", &game.vault, "--pid", &pid, "--game", &game.id],
        );
        if interrupt.load(Ordering::SeqCst) {
            // SIGINT during pre stops the start once the engine is done, as
            // SIGTERM and SIGHUP end the runner there.
            files::clear_playing(&home, &game.id);
            return INTERRUPTED;
        }
        if pre == Some(LOCK_BUSY) {
            say(&format!(
                "{name}: its save vault is busy elsewhere; this run starts without save sync"
            ));
            sync = false;
            save_lock = None;
        }
    }
    // Set after pre: a stop during pre still ends the runner before the
    // game starts. Kept through post, for the rest of the process.
    let deferred = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        hook(signal, &deferred);
    }
    // Only for a vault of this game: a refused claim is no sync elsewhere.
    if save_lock_path.is_some() {
        files::saves_elsewhere(ctx, &home, &manifest, id, !sync);
    }
    let status = match ctx
        .run
        .run_attached(&cmd, prefix_lock.as_ref().map(Held::as_fd))
    {
        Attached::Exited(code) => code,
        Attached::NotStarted(e) => {
            say(&format!(
                "{name}: cannot start {}: {e}",
                cmd.program.to_string_lossy()
            ));
            // The shell's codes: found but not executable 126, else 127.
            match e.raw_os_error().map(rustix::io::Errno::from_raw_os_error) {
                Some(rustix::io::Errno::ACCESS | rustix::io::Errno::NOEXEC) => 126,
                _ => 127,
            }
        }
        Attached::Unwaited(e) => {
            say(&format!("{name}: cannot wait for the game: {e}"));
            FAILED
        }
    };
    if sync {
        engine::run(ctx, &home, &["post", &game.vault]);
    }
    drop(save_lock);
    files::played(ctx, &home, &game.id);
    files::clear_playing(&home, &game.id);
    drop(prefix_lock);
    status
}

/// `(chain, extra)`: everything after a leading `--` is Steam's launch
/// chain, anything else extra arguments of a direct start.
pub fn split_args(args: &[String]) -> (Vec<String>, Vec<String>) {
    match args.split_first() {
        Some((first, rest)) if first == "--" => (rest.to_vec(), Vec::new()),
        _ => (Vec::new(), args.to_vec()),
    }
}

/// The variables the runner adds to the environment it got (R-GRN-02):
/// the game's `env` in its order, then the pressure-vessel folder lists
/// appended to what the inherited environment and the game's `env` hold,
/// then the save marker. Replacing a pressure-vessel list hides the
/// inherited folders from the game, which then fails with a bare exit
/// code.
pub fn environment(game: &ManifestGame, inside: &Inside) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = game
        .env
        .0
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    for (key, inherited, own) in [
        ("PRESSURE_VESSEL_FILESYSTEMS_RW", &inside.pv_rw, &game.pv_rw),
        ("PRESSURE_VESSEL_FILESYSTEMS_RO", &inside.pv_ro, &game.pv_ro),
    ] {
        let mut parts: Vec<OsString> = Vec::new();
        parts.extend(inherited.clone());
        parts.extend(
            game.env
                .0
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, v)| v.into()),
        );
        parts.extend(own.iter().map(OsString::from));
        let parts: Vec<OsString> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        if !parts.is_empty() {
            env.push((key.into(), parts.join(std::ffi::OsStr::new(":"))));
        }
    }
    env.push((GAME_ENV.into(), game.id.as_str().into()));
    env
}

/// The command of a start without Steam's chain: a native game's own
/// command line plus `extra`, a proton or umu game through umu-run. Err:
/// the refusal line.
fn direct(
    game: &ManifestGame,
    extra: &[String],
    env: Vec<(OsString, OsString)>,
) -> Result<Cmd, String> {
    if !game.startable_nosteam {
        return Err(or(
            &game.reason,
            &format!("{} needs Big Picture", game.name),
        ));
    }
    if game.kind != GameKind::Native {
        return umu::command(game, extra, env);
    }
    let mut argv = game.argv.iter().chain(extra);
    let Some(program) = argv.next() else {
        return Err(format!("{} has no command", game.name));
    };
    let mut cmd = Cmd::new(program).args(argv);
    cmd.env = env;
    Ok(cmd)
}

/// The last value `cmd` sets for `key`, empty for none.
fn env_value(cmd: &Cmd, key: &str) -> String {
    cmd.env
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Takes the game's prefix lock when the games list names one (R-PLK-02):
/// the lock of the claimed name in the lock folder `locks`, `<data>/locks`
/// ([`claims::prefix_lock_name`]). Err: the exit status, after its line:
/// [`LOCK_BUSY`] while held, [`FAILED`] for a lock of no folder of this
/// session or a file that cannot be opened. Running unlocked is the
/// corruption the lock exists for, so a missing lock mount never starts
/// the game and nothing is created.
fn prefix_lock(
    ctx: &Ctx,
    game: &ManifestGame,
    name: &str,
    holder: &Holder,
    inside: &Inside,
    locks: &Path,
) -> Result<Option<Held>, i32> {
    if game.lock.is_empty() {
        return Ok(None);
    }
    let Some(path) = claims::prefix_lock_name(game).map(|n| locks.join(n)) else {
        say(&format!(
            "{name}: prefix lock {} is no lock of this session; the game does not run unlocked",
            game.lock
        ));
        return Err(FAILED);
    };
    let path = path.as_path();
    match lock::hold(ctx, path, holder, lock_wait()) {
        Ok(held) => Ok(Some(held)),
        Err(e) if e.code == Code::LockBusy => {
            say(&holder_line(ctx, inside, path, name));
            Err(LOCK_BUSY)
        }
        Err(e) => {
            say(&format!(
                "{name}: prefix lock {} cannot be opened: {}",
                path.display(),
                e.detail
            ));
            Err(FAILED)
        }
    }
}

/// The busy line of a start of `name` on lock `path`: the holder when this
/// session's share folder holds a record of the lock whose runner still
/// lives, else "runs elsewhere". A runner sees only its own session's
/// records; one of another session is never named here.
fn holder_line(ctx: &Ctx, inside: &Inside, path: &Path, name: &str) -> String {
    let named = path
        .file_name()
        .and_then(|n| files::holder_record(&inside.share, n))
        .filter(|r| !r.session.is_empty() && !r.since.is_empty())
        .filter(|r| r.pid != std::process::id())
        .filter(|r| matches!(ctx.procs.stat(r.pid), ProcRead::Found(_)));
    match named {
        Some(r) => format!("{name} runs in {} since {}", r.session, r.since),
        None => format!("{name} runs elsewhere"),
    }
}

/// The wait for a lock the runner takes: a host probe holds it for
/// microseconds, and a start in that instant must not be refused.
fn lock_wait() -> Duration {
    Duration::from_millis(LOCK_FILE_WAIT)
}

/// Whether the process can change into `dir`: a folder it may search.
fn enterable(dir: &Path) -> std::io::Result<()> {
    let meta = std::fs::metadata(dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::from_raw_os_error(
            rustix::io::Errno::NOTDIR.raw_os_error(),
        ));
    }
    rustix::fs::access(dir, rustix::fs::Access::EXEC_OK).map_err(std::io::Error::from)
}

/// Runs a handler for `signal` that only sets `flag`, for the rest of the
/// process. A handler, not `SIG_IGN`: exec resets it in the game.
fn hook(signal: i32, flag: &Arc<AtomicBool>) {
    if let Err(e) = signal_hook::flag::register(signal, Arc::clone(flag)) {
        log::warn!("signal {signal} keeps its default action: {e}");
    }
}

/// `text`, or `fallback` when it is empty.
fn or(text: &str, fallback: &str) -> String {
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text.to_owned()
    }
}

/// One line of the runner on stderr, where Steam's log and the launcher
/// read it: `podstage: <message>`.
fn say(message: &str) {
    eprintln!("podstage: {message}");
}
