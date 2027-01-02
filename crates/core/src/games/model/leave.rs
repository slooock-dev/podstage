//! Which shown games a sandbox's session leaves out, and why; the
//! autostart and the entry status.
//!
//! Only a problem of the file refuses a write (`config`); what depends on
//! one sandbox or on the machine leaves the game out of that sandbox's
//! start with a reason, and everything else starts (R-GAM-03). A game left
//! out has no shortcut, no stub, no mounts and no autostart in that
//! session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use podstage_proto::GameId;
use podstage_proto::api::GameSource;

use crate::config::{PrefixMode, SandboxConfig, is_system_path};
use crate::games::mounts;
use crate::sources::WINE_RUNNER_IN_PLACE;

use super::{Game, Kind};

/// The sentence of [`Reason::LinkOutOfGameFolders`], a catalog key.
const OUT_OF_GAME_FOLDERS: &str = crate::tr_key!(
    "a link in a game folder leads out of the game folders: add its target as a game folder on the host"
);

/// The sentence of [`Reason::WinePrefix`], a catalog key.
const WINE_PREFIX: &str = crate::tr_key!(
    "its Wine prefix was not copied: run Detach from the desktop to finish the copy"
);

/// The sentence of [`Reason::Gone`], a catalog key. The folders of a
/// session are bound at its start.
const GONE: &str = crate::tr_key!(
    "not installed on the host; a drive mounted later counts from the next session start"
);

/// Why a sandbox's session leaves a game out. [`left_out`] lists them in a
/// fixed order: the start file, the entry's folders, the sandbox's view,
/// the other areas, the host and the switches, what two kept games cannot
/// share, then the desktop's state. The first is the one a surface shows;
/// another order shows another reason for the same game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The start file is not on the host ([`Game::gone`]). First: a prefix
    /// on the same drive is missing with it, and that is no cause of its
    /// own.
    Gone,
    /// A folder the game needs resolves into a system path
    /// (`games::mounts::hidden`): an own mount, the host prefix folder or
    /// the lock folder. On a host whose user is named like the session's
    /// (`player`) the default data folder lies below `/home/player`, and
    /// every game with a prefix outside the sandbox or a lock is left out:
    /// without its prefix or its lock the game must not run.
    HidesSystem,
    /// A folder the game mounts is reached through the link named here,
    /// which lies below a game folder and leads out of every game folder
    /// (`games::outward`): a session may have planted it, and podman
    /// would bind wherever it points.
    LinkOutOfGameFolders(PathBuf),
    /// An earlier shown game has the same Steam shortcut: equal name and
    /// target of two proton games (R-GAM-02). One shortcut, one stub:
    /// the later would overwrite the earlier, silently.
    SameShortcut { other: GameId },
    /// A save pair cannot be synced in this sandbox (the saves area says
    /// why).
    Saves(String),
    /// The desktop prefix, resolved, lies inside this sandbox's HOME: the
    /// session would share live a folder of a Steam with a login.
    PrefixInHome,
    /// The desktop prefix, resolved, lies inside the folder of the HOMEs.
    PrefixInHomes,
    /// The caller gave no resolved spelling of the desktop prefix
    /// ([`GameFacts::prefix`]): without it a symlinked spelling of a folder
    /// inside a HOME would pass the two checks above.
    PrefixUnresolved,
    /// An own file cannot get an own copy (the own copies area says why).
    OwnFiles(String),
    /// A take-over on Steam's own Proton in a sandbox without
    /// `library_rw`: the overlay sandbox would upgrade the desktop's
    /// prefix with its own Proton build.
    NeedsLibraryRw,
    /// A Heroic or Lutris game in the prefix its Wine build made (a copy
    /// that did not finish): UMU-Proton would rewrite that prefix for the
    /// desktop's Wine, silently.
    WinePrefix,
    /// The shared prefixes folder, resolved, lies inside the folder of the
    /// HOMEs: every shared game is left out.
    GamesDirInHomes,
    /// A prefix change stopped half way (the prefix journal says why): the
    /// prefix the config names may be gone or half moved.
    MoveUnfinished(String),
    /// Two kept games take over one desktop shortcut.
    DesktopShortcutTwice { appid: u32, other: GameId },
    /// The game lists one own file twice.
    OwnFileTwice,
    /// An own file of an earlier kept game: podman refuses the second
    /// bind of one destination, and the whole start fails.
    OwnFileKeptBy { other: GameId },
    /// The game or its prefix runs on the desktop (a forced start): two
    /// Wine servers on one prefix corrupt it.
    OnDesktop,
    /// Desktop Steam runs with this sandbox's account and the start goes
    /// on without the take-overs.
    SameAccount,
    /// The desktop prefix has no `pfx/`: Proton would make a fresh one
    /// inside the library overlay and the game starts without the
    /// desktop's setup, silently.
    PrefixMissing,
    /// A umu game's desktop prefix is no folder: nothing binds it, so
    /// umu-run would make an empty prefix at the path inside the
    /// container and the game starts without the desktop's setup,
    /// silently.
    PrefixFolderMissing,
    /// A parallel game has no own prefix in this sandbox while its shared
    /// prefix holds one, and the start's seed did not copy it (R-PFX-06):
    /// run now, Steam fills an empty prefix that a later seed never
    /// replaces.
    NotSeeded,
}

impl Reason {
    /// English, for logs and the manifest; surfaces translate by variant.
    pub fn detail(&self) -> String {
        match self {
            Reason::Gone => GONE.into(),
            Reason::HidesSystem => {
                "a folder of the game would hide the session's own system".into()
            }
            Reason::LinkOutOfGameFolders(_) => OUT_OF_GAME_FOLDERS.into(),
            Reason::SameShortcut { other } => format!("same Steam shortcut as {other}"),
            Reason::Saves(why) | Reason::OwnFiles(why) | Reason::MoveUnfinished(why) => why.clone(),
            Reason::PrefixInHome => "the desktop prefix lies inside the sandbox home".into(),
            Reason::PrefixInHomes => {
                "the desktop prefix lies inside the sandbox homes folder".into()
            }
            Reason::PrefixUnresolved => "the desktop prefix was not resolved".into(),
            Reason::NeedsLibraryRw => "needs library_rw in this sandbox".into(),
            Reason::WinePrefix => WINE_PREFIX.into(),
            Reason::GamesDirInHomes => {
                "the shared prefixes folder lies inside the homes folder".into()
            }
            Reason::DesktopShortcutTwice { appid, other } => {
                format!("desktop shortcut {appid} taken over twice (also {other})")
            }
            Reason::OwnFileTwice => "an own file is listed twice".into(),
            Reason::OwnFileKeptBy { other } => format!("an own file is also kept by {other}"),
            Reason::OnDesktop => "runs on the desktop".into(),
            Reason::SameAccount => "desktop Steam runs with the same account".into(),
            Reason::PrefixMissing => "prefix missing: the desktop prefix has no pfx/".into(),
            Reason::PrefixFolderMissing => {
                "prefix missing: the desktop prefix folder is not there".into()
            }
            Reason::NotSeeded => "its own prefix is not seeded from the shared one yet".into(),
        }
    }
}

/// What one start knows of the machine and of the other areas, gathered
/// by the caller; [`left_out`] reads nothing itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The sandbox's HOME, symlinks resolved.
    pub home: PathBuf,
    /// The folder of the sandbox HOMEs, symlinks resolved.
    pub homes_root: PathBuf,
    /// `data_dir/games`, symlinks resolved.
    pub games_dir: PathBuf,
    /// Desktop Steam runs with this sandbox's account and the start was
    /// told to go on without the take-overs.
    pub same_account: bool,
    /// Per game; a game not listed has [`GameFacts::default`].
    pub games: BTreeMap<GameId, GameFacts>,
}

impl Facts {
    /// The folders, nothing else known.
    pub fn new(home: PathBuf, homes_root: PathBuf, games_dir: PathBuf) -> Facts {
        Facts {
            home,
            homes_root,
            games_dir,
            same_account: false,
            games: BTreeMap::new(),
        }
    }
}

/// What a start knows about one game. The default is "nothing wrong",
/// except for a desktop game, which needs [`GameFacts::prefix`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameFacts {
    /// The start file is certainly not on the host ([`Game::gone`]).
    pub gone: bool,
    /// The desktop prefix with its symlinks resolved (as far as it
    /// exists). Required for a desktop game: None leaves it out
    /// ([`Reason::PrefixUnresolved`]).
    pub prefix: Option<PathBuf>,
    /// A take-over's prefix folder has no `pfx/`, or a umu game's desktop
    /// prefix is no folder.
    pub pfx_missing: bool,
    /// `host_lock` matched, or a host process uses the prefix (a forced
    /// start).
    pub on_desktop: bool,
    /// The first problem of the prefix journal.
    pub move_unfinished: Option<String>,
    /// The first problem of the save pairs in this sandbox.
    pub saves: Option<String>,
    /// The first problem of the own files.
    pub own_files: Option<String>,
    /// The first link below a game folder that leads out of every game
    /// folder on the way to a folder the game mounts
    /// (`games::outward::link_of`).
    pub outward_link: Option<PathBuf>,
}

/// Per game of `shown` (a sandbox's [`super::shown`] list) that the
/// sandbox's session leaves out: its id and every reason, in `shown`
/// order. A game without a reason is kept. A desktop shortcut and an own
/// file count as taken by the first game that has no reason of the file,
/// the sandbox or the other areas; one left out only for running on the
/// desktop, desktop Steam's account or a missing `pfx/` still holds them:
/// those states change while the session runs, and a holder that comes
/// back must find its shortcut and files free.
pub fn left_out(
    sandbox: &SandboxConfig,
    shown: &[Game],
    facts: &Facts,
) -> Vec<(GameId, Vec<Reason>)> {
    let none = GameFacts::default();
    let mut shortcuts: BTreeMap<u32, &GameId> = BTreeMap::new();
    let mut desktop: BTreeMap<u32, &GameId> = BTreeMap::new();
    let mut kept_files: BTreeMap<&Path, &GameId> = BTreeMap::new();
    let mut out = Vec::new();
    for game in shown {
        let f = facts.games.get(&game.id).unwrap_or(&none);
        let mut why = Vec::new();
        if f.gone {
            why.push(Reason::Gone);
        }
        if !mounts::hidden(game).is_empty() {
            why.push(Reason::HidesSystem);
        }
        if let Some(link) = &f.outward_link {
            why.push(Reason::LinkOutOfGameFolders(link.clone()));
        }
        let appid = game.appid();
        if let Some(other) = shortcuts.get(&appid) {
            why.push(Reason::SameShortcut {
                other: (*other).clone(),
            });
        }
        shortcuts.entry(appid).or_insert(&game.id);
        if let Some(problem) = &f.saves {
            why.push(Reason::Saves(problem.clone()));
        }
        why.extend(placement(game, f, facts));
        if let Some(problem) = &f.own_files {
            why.push(Reason::OwnFiles(problem.clone()));
        }
        if needs_library_rw(sandbox, game) {
            why.push(Reason::NeedsLibraryRw);
        }
        if wine_prefix_in_place(game) {
            why.push(Reason::WinePrefix);
        }
        if game.prefix().mode() == PrefixMode::Shared
            && facts.games_dir.starts_with(&facts.homes_root)
        {
            why.push(Reason::GamesDirInHomes);
        }
        if let Some(problem) = &f.move_unfinished {
            why.push(Reason::MoveUnfinished(problem.clone()));
        }
        if game.desktop_appid != 0
            && let Some(other) = desktop.get(&game.desktop_appid)
        {
            why.push(Reason::DesktopShortcutTwice {
                appid: game.desktop_appid,
                other: (*other).clone(),
            });
        }
        let mut mine: Vec<&Path> = Vec::new();
        for file in &game.own_files {
            if mine.contains(&file.as_path()) {
                why.push(Reason::OwnFileTwice);
                break;
            }
            if let Some(other) = kept_files.get(file.as_path()) {
                why.push(Reason::OwnFileKeptBy {
                    other: (*other).clone(),
                });
                break;
            }
            mine.push(file);
        }
        if why.is_empty() {
            if game.desktop_appid != 0 {
                desktop.insert(game.desktop_appid, &game.id);
            }
            kept_files.extend(mine.into_iter().map(|file| (file, &game.id)));
        }
        if game.prefix().host_folder().is_some() {
            if f.on_desktop {
                why.push(Reason::OnDesktop);
            }
            if facts.same_account && game.takes_over() {
                why.push(Reason::SameAccount);
            }
            if game.takes_over() && f.pfx_missing {
                why.push(Reason::PrefixMissing);
            }
            let umu_desktop = game.kind == Kind::Umu && game.prefix().mode() == PrefixMode::Desktop;
            if umu_desktop && f.pfx_missing {
                why.push(Reason::PrefixFolderMissing);
            }
        }
        if !why.is_empty() {
            out.push((game.id.clone(), why));
        }
    }
    out
}

/// The user's prefix folder (desktop) in a place the session must not
/// share: this sandbox's HOME or the folder of the HOMEs once symlinks are
/// resolved. Without the resolved spelling the game is left out: closed,
/// not open. One that is a system path once placeholders are resolved is
/// [`Reason::HidesSystem`] already.
fn placement(game: &Game, f: &GameFacts, facts: &Facts) -> Option<Reason> {
    let host = game.prefix().host_folder().filter(|h| !h.owned())?;
    if is_system_path(host.path()) {
        return None;
    }
    let Some(real) = f.prefix.as_ref() else {
        return Some(Reason::PrefixUnresolved);
    };
    if real.starts_with(&facts.home) {
        Some(Reason::PrefixInHome)
    } else if real.starts_with(&facts.homes_root) {
        Some(Reason::PrefixInHomes)
    } else {
        None
    }
}

/// Sandbox `sandbox` must switch to `library_rw` before it runs take-over
/// `game` on one of Steam's own Proton builds: in an overlay sandbox that
/// build is the sandbox's, and it would upgrade the desktop's prefix. The
/// one test of the start's leave-out and the save's `library_rw` question:
/// two tests would let a save switch no sandbox that the start then leaves
/// the game out of, silently.
pub fn needs_library_rw(sandbox: &SandboxConfig, game: &Game) -> bool {
    game.takes_over() && !sandbox.library_rw && steams_own_tool(&game.compat_tool)
}

/// `game` would run in place on a prefix a Wine build made: a Heroic or
/// Lutris record without a Proton of its own. Without this guard a session
/// start rewrites that prefix with UMU-Proton, silently. It yields to
/// [`WINE_RUNNER_IN_PLACE`].
fn wine_prefix_in_place(game: &Game) -> bool {
    !WINE_RUNNER_IN_PLACE
        && game.kind == Kind::Umu
        && game.prefix().mode() == PrefixMode::Desktop
        && game.compat_tool.trim().is_empty()
        && [GameSource::Heroic, GameSource::Lutris]
            .iter()
            .any(|s| s.as_str() == game.source)
}

/// One of Steam's own compat tools: `proton_[a-z0-9_]+` or
/// `steamlinuxruntime(_[a-z0-9]+)?`. An empty tool (the sandbox's
/// default) is none.
fn steams_own_tool(tool: &str) -> bool {
    let word = |s: &str, underscore: bool| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || (underscore && c == '_'))
    };
    if let Some(rest) = tool.strip_prefix("proton_") {
        return word(rest, true);
    }
    match tool.strip_prefix("steamlinuxruntime") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('_').is_some_and(|r| word(r, false)),
        None => false,
    }
}

/// `PS_APP` of a start: the rungameid id of the sandbox's
/// `autostart_game` when it is among `kept`, else None (a game left out
/// never autostarts).
pub fn autostart(sandbox: &SandboxConfig, kept: &[Game]) -> Option<u64> {
    let id = sandbox.autostart_game.as_ref()?;
    kept.iter().find(|g| &g.id == id).map(Game::id64)
}

/// A shown game's state in a sandbox, as the lists show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The start file is not on the host ([`Game::gone`]).
    PathMissing,
    /// The sandbox's Steam has no login.
    NeedsLogin,
    /// The sandbox's `autostart_game`.
    Autostart,
    Ready,
}

/// The status from what the caller found: the start file gone, a
/// Steam login, the game being the autostart; in that order.
pub fn status(gone: bool, logged_in: bool, autostart: bool) -> Status {
    if gone {
        Status::PathMissing
    } else if !logged_in {
        Status::NeedsLogin
    } else if autostart {
        Status::Autostart
    } else {
        Status::Ready
    }
}
