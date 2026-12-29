//! The folders the host computes for a game (the journal rule's
//! "Computed"), from the config as it is when a step runs: P(n), U(n), S,
//! V(n), SV, O(n), the session roots and the aside names. Nothing read
//! from a game's shared folder is an input here.

use std::path::{Path, PathBuf};

use podstage_proto::session_files::is_stamp;
use podstage_proto::session_files::paths::{GAMES_DIR, SAVES_DIR, SHARED_VAULT};
use podstage_proto::{Code, GameId, Sid};

use crate::config::{self, Config, PrefixMode, RawGame, SANDBOX_HOME, trim_space};
use crate::error::{Error, Result};
use crate::fsx::{self, Folder, Stop, Walked};
use crate::games::model::{self, Game, Kind, Roots, UMU_DIR};
use crate::games::own::Fence;
use crate::paths::Paths;
use crate::run::Ctx;

/// Why a walk stopped that no judge refused: no folder of
/// `no_links_below` is given, so only the bound on links ends one.
const LINKS: &str = "passes more links than a walk follows";

/// umu-run's folder for a game without `GAMEID`.
pub(crate) const UMU_DEFAULT: &str = "umu-default";
/// The shared prefix's name in the game folder.
pub(crate) const PREFIX: &str = "prefix";

/// A sandbox of the config and its HOME as the config gives it.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub sid: Sid,
    pub home: PathBuf,
}

/// The config, every game parsed, every sandbox with its HOME.
pub(crate) struct World {
    pub cfg: Config,
    pub games: Vec<Game>,
    /// Each game's parallel form, the one P(n) is asked of.
    parallel: Vec<Game>,
    pub places: Vec<Place>,
    pub data: PathBuf,
    pub paths: Paths,
}

impl World {
    pub fn load(ctx: &Ctx) -> Result<World> {
        World::of(ctx, config::load(ctx)?)
    }

    /// The world with `raw` as one more game of the config (in place of a
    /// listed one with its id): the checks of a change asked for an entry
    /// not written yet.
    pub fn load_with(ctx: &Ctx, raw: &RawGame) -> Result<World> {
        let mut cfg = config::load(ctx)?;
        cfg.games.retain(|g| g.id != raw.id);
        cfg.games.push(raw.clone());
        World::of(ctx, cfg)
    }

    fn of(ctx: &Ctx, cfg: Config) -> Result<World> {
        let roots = Roots::resolve(&ctx.paths);
        let games = model::all(&cfg, &roots)?;
        // The entry with `prefix_mode = parallel` and no desktop folder,
        // as `parallel_dir` asks: a parsed game's mode cannot be set. A
        // form that does not parse gives its game no P(n).
        let parallel = cfg
            .games
            .iter()
            .filter_map(|raw| {
                let mut form = raw.clone();
                form.prefix_mode = PrefixMode::Parallel;
                form.prefix_path = String::new();
                Game::parse(&form, &roots).ok()
            })
            .collect();
        let mut places = Vec::new();
        for sc in &cfg.sandboxes {
            places.push(Place {
                sid: sc.name.clone(),
                home: cfg.home_dir(&ctx.paths, sc)?,
            });
        }
        Ok(World {
            cfg,
            games,
            parallel,
            places,
            data: ctx.paths.data_dir.clone(),
            paths: ctx.paths.clone(),
        })
    }

    /// P(n): the game's own prefix folder in the sandbox whose HOME is
    /// `home`, computed whether or not the game runs per sandbox now:
    /// [`model::parallel_dir`] of its parallel form, the one rule of the
    /// folder the runner uses. None for native and while the entry's env
    /// names the prefix. A second spelling of the rule here would move or
    /// seed another folder than the one the game runs in, silently.
    pub fn p(&self, home: &Path, game: &Game) -> Option<PathBuf> {
        let form = self.parallel.iter().find(|g| g.id == game.id)?;
        model::parallel_dir(home, form)
    }

    /// `path`, a folder or file a config row of `game` names (the desktop
    /// folder D, an `own_files` line), walked from `/` with each component
    /// judged before it is touched ([`fsx::walk`] through [`Fence`]: the
    /// sandbox HOMEs and this program's folders, the game's S left open,
    /// the folder a detach copies to). Its real path, or for a missing one
    /// its existing part resolved and the rest as written. Err says why it
    /// may not be used. Resolved first and judged after, the resolution
    /// would read links inside a HOME, and a detach would copy a folder no
    /// judge saw into the prefix every session of the game binds.
    pub fn walk(&self, game: &GameId, path: &Path) -> std::result::Result<PathBuf, String> {
        match self.walked(game, path)? {
            Walked::Found(found) => Ok(found.real),
            Walked::Missing(at) => Ok(at),
            Walked::Refused(_) => Err(LINKS.into()),
        }
    }

    /// The folder `path` names, walked as [`World::walk`] and opened from
    /// the walk's own descriptor: nothing is looked up by path again. None
    /// for a missing path.
    pub fn open_walked(
        &self,
        game: &GameId,
        path: &Path,
    ) -> std::result::Result<Option<Folder>, String> {
        match self.walked(game, path)? {
            Walked::Found(found) if found.kind == fsx::Kind::Dir => found
                .folder()
                .map(Some)
                .map_err(|e| format!("cannot be read ({})", fsx::errno_name(&e))),
            Walked::Found(_) => Err("is no folder".into()),
            Walked::Missing(_) => Ok(None),
            Walked::Refused(_) => Err(LINKS.into()),
        }
    }

    fn walked(
        &self,
        game: &GameId,
        path: &Path,
    ) -> std::result::Result<Walked<&'static str>, String> {
        let fence = Fence::new(&self.paths, &self.cfg, &self.s(game));
        match fsx::walk(path, &|p, place| fence.judge(p, place), &[]) {
            Ok(Walked::Refused(Stop::Judged(why))) => Err(format!("lies in a {why}")),
            Ok(walked) => Ok(walked),
            Err(e) => Err(format!("cannot be read ({})", fsx::errno_name(&e))),
        }
    }

    /// Game `id`, `NotFound` when the config has none.
    pub fn game(&self, id: &GameId) -> Result<&Game> {
        self.games
            .iter()
            .find(|g| &g.id == id)
            .ok_or_else(|| Error::new(Code::NotFound, format!("no game {id}")))
    }

    /// The sandbox named `name` (text, as a journal holds it).
    pub fn place(&self, name: &str) -> Option<&Place> {
        self.places.iter().find(|p| p.sid.as_str() == name)
    }

    /// S: `DATA_DIR/games/<game>/prefix`.
    pub fn s(&self, game: &GameId) -> PathBuf {
        self.game_dir(game).join(PREFIX)
    }

    pub fn game_dir(&self, game: &GameId) -> PathBuf {
        self.data.join(GAMES_DIR).join(game.as_str())
    }

    /// SV: `DATA_DIR/saves/_shared/<game>`.
    pub fn sv(&self, game: &GameId) -> PathBuf {
        self.data
            .join(SAVES_DIR)
            .join(SHARED_VAULT)
            .join(game.as_str())
    }

    /// V(n): `DATA_DIR/saves/<n>/<game>`.
    pub fn v(&self, sandbox: &str, game: &GameId) -> PathBuf {
        self.data.join(SAVES_DIR).join(sandbox).join(game.as_str())
    }

    /// `prefix.replaced-T` beside S.
    pub fn replaced(&self, game: &GameId, stamp: &str) -> PathBuf {
        self.game_dir(game).join(format!("prefix.replaced-{stamp}"))
    }

    /// `<game>.replaced-T` beside SV.
    pub fn vault_replaced(&self, game: &GameId, stamp: &str) -> PathBuf {
        self.data
            .join(SAVES_DIR)
            .join(SHARED_VAULT)
            .join(format!("{game}.replaced-{stamp}"))
    }

    /// R: the session path of the shared prefix's root, `S/pfx`.
    pub fn new_root(&self, game: &GameId) -> String {
        format!("{}/pfx", self.s(game).display())
    }

    /// Every folder another game than `game` computes in a sandbox HOME:
    /// its P(n), its U(n) and their aside names (`.backup-` of P(n)).
    /// The alone rule of U(n) asks this (journal rule, Reach).
    pub fn others_claim(&self, game: &GameId, folder: &Path) -> bool {
        self.games.iter().filter(|g| &g.id != game).any(|g| {
            self.places.iter().any(|p| {
                let own = self.p(&p.home, g);
                let umu = u_of(&p.home, g);
                own.as_deref() == Some(folder)
                    || umu.as_deref() == Some(folder)
                    || own.is_some_and(|o| is_aside_of(&o, folder))
            })
        })
    }
}

/// U(n): umu-run's default folder of a umu game, `Games/umu/<GAMEID>`
/// (`umu-default` without one); None for another kind and for a GAMEID
/// that holds `/` or is `.` or `..`.
pub(crate) fn u_of(home: &Path, game: &Game) -> Option<PathBuf> {
    if game.kind != Kind::Umu {
        return None;
    }
    let id = game.env.get("GAMEID").map_or("", |v| trim_space(v));
    let id = if id.is_empty() { UMU_DEFAULT } else { id };
    if id.contains('/') || id == "." || id == ".." {
        return None;
    }
    Some(home.join(UMU_DIR).join(id))
}

/// The session spelling of `folder` below `home`: `/home/player/...`.
pub(crate) fn in_session(home: &Path, folder: &Path) -> Option<String> {
    folder
        .strip_prefix(home)
        .ok()
        .map(|rest| format!("{SANDBOX_HOME}/{}", rest.display()))
}

/// R(n): the session roots a prefix of `game` in the sandbox at `home` can
/// have had: `<P(n)>/pfx` for proton, P(n) itself and U(n) for umu.
pub(crate) fn roots_of(world: &World, home: &Path, game: &Game) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = world.p(home, game).and_then(|p| in_session(home, &p)) {
        out.push(if game.kind == Kind::Proton {
            format!("{p}/pfx")
        } else {
            p
        });
    }
    if let Some(u) = u_of(home, game).and_then(|u| in_session(home, &u)) {
        out.push(u);
    }
    out
}

/// `<P>.backup-T`.
pub(crate) fn aside_of(folder: &Path, stamp: &str) -> PathBuf {
    let mut name = folder.as_os_str().to_owned();
    name.push(format!(".backup-{stamp}"));
    PathBuf::from(name)
}

/// `candidate` is `<folder>.backup-T` for some stamp T.
pub(crate) fn is_aside_of(folder: &Path, candidate: &Path) -> bool {
    let (f, c) = (
        folder.as_os_str().as_encoded_bytes(),
        candidate.as_os_str().as_encoded_bytes(),
    );
    c.strip_prefix(f)
        .and_then(|rest| rest.strip_prefix(b".backup-"))
        .and_then(|t| std::str::from_utf8(t).ok())
        .is_some_and(is_stamp)
}

/// A path read from a file: absolute, and no part empty, `.` or `..`
/// (journal rule: refused before any comparison).
pub(crate) fn clean_path(text: &str) -> bool {
    match text.strip_prefix('/') {
        Some(rest) => rest
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".."),
        None => false,
    }
}
