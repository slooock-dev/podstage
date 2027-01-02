//! The non-Steam games check: what keeps a sandbox's games from starting.
//! Every finding asks the function of the games, saves or prefix layer that
//! owns the rule; a second copy here would drift from what a start does,
//! silently. Read-only. A path inside a sandbox HOME is never shown.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::api::VaultStatus;

use super::{Env, Finding, LOGIN_MARK};
use crate::config::{Config, SandboxConfig, trim_space};
use crate::fsx::{self, Kind, Walked};
use crate::games::model::{self, Facts, Game, GameFacts, Kind as GameKind, Reason, Roots};
use crate::games::mounts::{self, Cause, HomeLink, Origin};
use crate::games::own::{self, Scope};
use crate::games::shortcuts;
use crate::games::{outward, places};
use crate::podman::{argv, image};
use crate::prefix;
use crate::prefix::desktop::{self, SessionRows};
use crate::sandbox::compat;
use crate::saves::{plan, status};
use crate::sources;
use crate::steam::libraries;

mod kept;

/// The label of the session image that says it holds `umu-run`.
const UMU_LABEL: &str = "podstage.umu-version";
/// What stands for a path inside a sandbox HOME.
const SANDBOX_MARK: &str = "<sandbox home>";

/// The findings of one run: what needs action, what only informs, and what
/// could not be looked at, which is never counted as fine.
#[derive(Default)]
struct Lines {
    problems: Vec<String>,
    notes: Vec<String>,
    unknown: Vec<String>,
}

/// What every sandbox's findings share, gathered once per run.
struct Look<'a> {
    env: &'a Env<'a>,
    cfg: &'a Config,
    roots: Roots,
    /// Every configured HOME with its links resolved.
    homes: Vec<PathBuf>,
    homes_root: PathBuf,
    /// The host home's `/home/<user>` link: a session's spelling of a host
    /// prefix ([`places::session_path`]) follows it.
    link: Option<HomeLink>,
    /// The host library scan the save pairs of every game share.
    scan: places::KeptLibraries,
    /// The desktop processes that use a game.
    hits: Vec<desktop::Hit>,
    /// The session listing, shared with the lookup of `hits`.
    rows: &'a SessionRows,
    /// The session image's `umu-run`: `Ok(true)` when it has one; asked
    /// once, only when a umu game is there.
    umu: Option<std::result::Result<bool, ()>>,
    /// Appid to compat tool of the desktop Steam's shortcuts, None when the
    /// desktop side cannot be read (it then says nothing).
    desktop: Option<Option<BTreeMap<u32, String>>>,
}

pub(super) fn non_steam_games(env: &Env) -> Finding {
    let cfg = match env.config() {
        Ok(cfg) => cfg,
        Err(f) => return f,
    };
    // The model resolves `~` and the placeholders and says which targets
    // are host files. A value it cannot resolve (`~` without a home)
    // refuses the list: nothing is then counted as ready.
    let roots = Roots::resolve(&env.ctx.paths);
    let games = match model::all(cfg, &roots) {
        Ok(games) => games,
        Err(e) => {
            return Finding::unknown(format!(
                "the game targets cannot be worked out ({})",
                e.code.as_str()
            ));
        }
    };
    let homes_root = match cfg.sandbox_root(&env.ctx.paths) {
        Ok(root) => fsx::canonicalize_lax(&root),
        Err(e) => {
            return Finding::unknown(format!(
                "the sandbox homes cannot be worked out ({})",
                e.code.as_str()
            ));
        }
    };
    let homes = cfg
        .sandboxes
        .iter()
        .filter_map(|s| cfg.home_dir(&env.ctx.paths, s).ok())
        .map(|h| fsx::canonicalize_lax(&h))
        .collect();
    let all: Vec<&Game> = games.iter().collect();
    let rows = SessionRows::new();
    let mut look = Look {
        env,
        cfg,
        hits: desktop::hits_sharing(env.ctx, &all, &rows),
        rows: &rows,
        roots,
        homes,
        homes_root,
        link: places::home_link_here(env.ctx),
        scan: places::KeptLibraries::for_call(),
        umu: None,
        desktop: None,
    };
    let mut lines = Lines::default();
    let (mut ready, mut not_here) = (0, 0);
    for game in &games {
        let Some(path) = game.host_target() else {
            not_here += 1;
            continue;
        };
        match look.there(path, &[]) {
            Ok(Some(_)) => ready += 1,
            Ok(None) => {}
            Err(_) => lines
                .unknown
                .push(format!("{}: the target cannot be looked at", game.id)),
        }
    }
    for sandbox in &cfg.sandboxes {
        look.sandbox(sandbox, &games, &mut lines);
    }
    look.kept(&mut lines);
    let Lines {
        mut problems,
        notes,
        unknown,
    } = lines;
    if !problems.is_empty() {
        problems.extend(unknown);
        problems.extend(notes);
        return Finding::warn(problems.join("; ")).without_fix();
    }
    if !unknown.is_empty() {
        return Finding::unknown(unknown.join("; "));
    }
    if games.is_empty() && notes.is_empty() {
        return Finding::ok("none configured");
    }
    let mut summary = format!("{ready} ready");
    if not_here > 0 {
        summary.push_str(&format!(", {not_here} not on the host"));
    }
    if notes.is_empty() {
        Finding::ok(summary)
    } else {
        Finding::info(format!("{summary}; {}", notes.join("; ")))
    }
}

impl Look<'_> {
    /// What `path` is, None when nothing is there. A link in or below a
    /// sandbox HOME or a folder of `writable` is not followed: a session
    /// can plant one there, and following it would tell what lies behind.
    fn there(&self, path: &Path, writable: &[PathBuf]) -> io::Result<Option<Kind>> {
        let mut closed = self.homes.clone();
        closed.extend(writable.iter().map(|p| fsx::canonicalize_lax(p)));
        match fsx::walk(path, &|_, _| None::<()>, &closed)? {
            Walked::Found(found) if found.kind != Kind::Link => Ok(Some(found.kind)),
            Walked::Missing(_) => Ok(None),
            Walked::Found(_) | Walked::Refused(_) => {
                Err(io::Error::other("a link is not followed"))
            }
        }
    }

    /// `path` for a detail.
    fn shown(&self, path: &Path) -> String {
        if self.in_sandbox(path) {
            SANDBOX_MARK.to_owned()
        } else {
            self.env.show(path)
        }
    }

    fn in_sandbox(&self, path: &Path) -> bool {
        let real = fsx::canonicalize_lax(path);
        real.starts_with(&self.homes_root) || self.homes.iter().any(|h| real.starts_with(h))
    }

    /// [`Look::shown`] for a path a session can write into a record: it is
    /// judged as written, nothing of it is looked up.
    fn shown_written(&self, path: &Path) -> String {
        let path = fsx::fold(path);
        let written = self.cfg.sandbox_root(&self.env.ctx.paths).ok();
        let homes = self.cfg.sandboxes.iter();
        let inside = homes
            .filter_map(|s| self.cfg.home_dir(&self.env.ctx.paths, s).ok())
            .chain(written)
            .chain(self.homes.iter().cloned())
            .chain([self.homes_root.clone()])
            .any(|h| path.starts_with(h));
        if inside {
            SANDBOX_MARK.to_owned()
        } else {
            self.env.show(&path)
        }
    }

    /// A reason text of another layer for a detail: it is cut where a
    /// sandbox HOME starts, the home folder is `~` and the login
    /// [`LOGIN_MARK`]; without a login, cut at the first path.
    fn scrub(&self, text: &str) -> String {
        let mut line = text.lines().next().unwrap_or_default().to_owned();
        let homes = self.homes.iter().chain([&self.homes_root]);
        if let Some(at) = homes
            .filter_map(|h| line.find(h.to_string_lossy().as_ref()))
            .min()
        {
            line.truncate(at);
            line.push_str(SANDBOX_MARK);
        }
        let home = self.env.ctx.paths.home.as_deref();
        let resolved = home.and_then(|h| std::fs::canonicalize(h).ok());
        for base in home.into_iter().chain(resolved.as_deref()) {
            let base = base.to_string_lossy();
            if base != "/" && !base.is_empty() {
                line = line.replace(base.as_ref(), "~");
            }
        }
        if !line.contains('/') {
            return line;
        }
        match self.env.login() {
            Some(login) => line.replace(login, LOGIN_MARK),
            None => format!("{}...", &line[..line.find('/').unwrap_or_default()]),
        }
    }

    /// The findings of one sandbox, each line led by `<sandbox>/<game>`.
    fn sandbox(&mut self, sandbox: &SandboxConfig, games: &[Game], lines: &mut Lines) {
        let shown: Vec<Game> = games
            .iter()
            .filter(|g| sandbox.shows(&g.id))
            .cloned()
            .collect();
        if shown.is_empty() {
            return;
        }
        let sid = &sandbox.name;
        let Ok(home) = self.cfg.home_dir(&self.env.ctx.paths, sandbox) else {
            lines
                .unknown
                .push(format!("{sid}: the sandbox home cannot be worked out"));
            return;
        };
        let facts = self.facts(sandbox, &home, &shown, lines);
        let left_out = model::left_out(sandbox, &shown, &facts);
        for (id, why) in &left_out {
            let target = shown.iter().find(|g| &g.id == id);
            let line = match (why.first(), target.and_then(Game::host_target)) {
                (Some(Reason::Gone), Some(path)) => {
                    format!("target missing ({})", self.shown(path))
                }
                (why, _) => {
                    let why = why.map(Reason::detail).unwrap_or_default();
                    format!("left out, {}", self.scrub(&why))
                }
            };
            lines.problems.push(format!("{sid}/{id}: {line}"));
        }
        let usable = compat::usable_tools(&home);
        let scope = Scope::new(self.env.ctx, self.cfg, sid);
        for game in shown
            .iter()
            .filter(|g| !left_out.iter().any(|(id, _)| id == &g.id))
        {
            let tag = format!("{sid}/{}", game.id);
            self.folders(game, &tag, lines);
            self.tools(game, &tag, usable.as_ref().ok(), lines);
            self.saves(sandbox, game, &tag, lines);
            self.take_over(&home, game, &tag, lines);
            match &scope {
                Ok(scope) => self.own_files(scope, game, &tag, lines),
                Err(_) if !game.own_files.is_empty() => lines
                    .unknown
                    .push(format!("{tag}: the own files cannot be looked at")),
                Err(_) => {}
            }
        }
        for game in &shown {
            if let Some(hit) = self.hits.iter().find(|h| h.game == game.id) {
                lines.problems.push(format!(
                    "{sid}/{}: running on the desktop (pid {})",
                    game.id, hit.pid
                ));
            }
        }
        self.account(sandbox, &home, &shown, lines);
    }

    /// The facts [`model::left_out`] judges; a desktop process and desktop
    /// Steam's account are findings of their own here, so they are not set.
    fn facts(
        &self,
        sandbox: &SandboxConfig,
        home: &Path,
        shown: &[Game],
        lines: &mut Lines,
    ) -> Facts {
        let mut facts = Facts::new(
            fsx::canonicalize_lax(home),
            self.homes_root.clone(),
            fsx::canonicalize_lax(&self.env.ctx.paths.games_dir()),
        );
        let game_folders = match outward::folders(self.env.ctx, self.cfg) {
            Ok(folders) => Some(folders),
            Err(e) => {
                lines.problems.push(format!(
                    "{}: links out of the game folders not checked: {}",
                    sandbox.name, e.detail
                ));
                None
            }
        };
        for game in shown {
            let host = game.prefix().host_folder();
            let prefix = host
                .filter(|h| !h.owned())
                .map(|h| fsx::canonicalize_lax(h.path()));
            // umu-run links `pfx` to the folder as the session spells it.
            let pfx_missing = game.takes_over()
                && host.is_some_and(|h| {
                    let session = places::session_path(h.path(), self.link.as_ref());
                    match prefix::has_pfx(h.path(), &session) {
                        Ok(there) => !there,
                        Err(_) => {
                            lines.unknown.push(format!(
                                "{}/{}: the prefix cannot be looked at",
                                sandbox.name, game.id
                            ));
                            false
                        }
                    }
                })
                || game.kind == GameKind::Umu
                    && host.is_some_and(|h| !h.owned() && !h.path().is_dir());
            // What the session mounts, read only for a session side
            // outside the sandbox HOME.
            let make = || argv::reach(self.env.ctx, self.cfg, &sandbox.name, game, &self.scan);
            let reach = places::Reach::new(&make);
            let paths = &self.env.ctx.paths;
            let of = GameFacts {
                gone: self.gone(game),
                prefix,
                pfx_missing,
                move_unfinished: prefix::left_out(self.env.ctx, game),
                saves: plan::problems(paths, &self.roots, &reach, Some(sandbox), game)
                    .into_iter()
                    .next(),
                own_files: own::problems(game).into_iter().next(),
                on_desktop: false,
                outward_link: game_folders
                    .as_ref()
                    .and_then(|folders| outward::link_of(game, folders)),
            };
            facts.games.insert(game.id.clone(), of);
        }
        facts
    }

    /// [`Game::gone`], a link a session can plant not followed.
    fn gone(&self, game: &Game) -> bool {
        let writable: Vec<PathBuf> = mounts::rows(game)
            .into_iter()
            .filter(|r| r.writable)
            .map(|r| r.path)
            .collect();
        game.host_target()
            .is_some_and(|p| matches!(self.there(p, &writable), Ok(None)))
    }

    /// The folders of a kept game.
    fn folders(&self, game: &Game, tag: &str, lines: &mut Lines) {
        let rows = mounts::rows(game);
        let (_, missing) = mounts::for_session(std::slice::from_ref(game));
        for m in missing.iter().filter(|m| m.cause == Cause::Absent) {
            // The target's folder is the line of the target.
            let target = rows
                .iter()
                .any(|r| r.path == m.path && r.origin == Origin::Target);
            if !target {
                lines
                    .problems
                    .push(format!("{tag}: folder missing ({})", self.shown(&m.path)));
            }
        }
    }

    /// The compat tool in the sandbox, and `umu-run` in the image.
    fn tools(
        &mut self,
        game: &Game,
        tag: &str,
        usable: Option<&BTreeSet<String>>,
        lines: &mut Lines,
    ) {
        let tool = trim_space(&game.compat_tool);
        // A tool given as a folder is mounted: "folder missing" covers it.
        if game.kind == GameKind::Proton && !tool.is_empty() && !tool.starts_with('/') {
            match usable {
                Some(usable) if !compat::tool_usable(tool, usable) => lines
                    .problems
                    .push(format!("{tag}: compat tool {tool} is not in the sandbox")),
                Some(_) => {}
                None => lines.unknown.push(format!(
                    "{tag}: the sandbox's compat tools cannot be listed"
                )),
            }
        }
        if game.kind != GameKind::Umu {
            return;
        }
        let env = self.env;
        let umu = *self.umu.get_or_insert_with(|| {
            image::label(env.ctx, &env.ctx.paths.session_image(), UMU_LABEL)
                .map(|label| label.is_some_and(|l| !l.is_empty()))
                .map_err(|_| ())
        });
        match umu {
            Ok(true) => {}
            Ok(false) => lines.problems.push(format!(
                "{tag}: the session image has no umu-run (podstage runtime build)"
            )),
            Err(()) => lines
                .unknown
                .push(format!("{tag}: podman gave no answer about umu-run")),
        }
    }

    /// An open conflict and a host save folder that is no folder.
    fn saves(&self, sandbox: &SandboxConfig, game: &Game, tag: &str, lines: &mut Lines) {
        if !plan::syncs(game) {
            return;
        }
        let sid = &sandbox.name;
        let paths = &self.env.ctx.paths;
        let dir = status::vault_of(paths, Some(sid), game);
        if status::vault_view(dir.as_deref()).status == VaultStatus::Conflict {
            lines.problems.push(format!(
                "{tag}: save conflict open (podstage game saves {sid} {} resolve --keep host|sandbox)",
                game.id
            ));
        }
        let vault = plan::vault_dir(paths, sid, game);
        for (i, pair) in game.saves.iter().enumerate() {
            let host = plan::host_path(&pair.host);
            let shown = self.shown(&host);
            match self.there(&host, &[]) {
                Ok(Some(Kind::Dir)) => continue,
                Ok(_) => {}
                Err(_) => {
                    lines
                        .unknown
                        .push(format!("{tag}: save folder {shown} cannot be looked at"));
                    continue;
                }
            }
            let Ok(sandbox_side) =
                plan::sandbox_path(paths, &self.roots, game, &pair.host, &pair.sandbox)
            else {
                continue;
            };
            let identity = [host.to_string_lossy().into_owned(), sandbox_side];
            let verdict = plan::missing_host(&host, plan::pair_synced(&vault, i, &identity));
            let why = self.scrub(verdict.reason());
            match verdict {
                plan::Missing::Create => lines.notes.push(format!(
                    "{tag}: save folder {shown} is missing, created at the next session start"
                )),
                plan::Missing::Pending(_) => lines
                    .notes
                    .push(format!("{tag}: save folder {shown} {why}, pending")),
                plan::Missing::Problem(_) => lines
                    .problems
                    .push(format!("{tag}: save folder {shown} {why}")),
            }
        }
    }

    /// The facts of a game taken over from the desktop, and the sandbox's
    /// own prefix of a game that has a folder outside the HOMEs.
    fn take_over(&mut self, home: &Path, game: &Game, tag: &str, lines: &mut Lines) {
        let ctx = self.env.ctx;
        let what = if game.takes_over() {
            "desktop"
        } else {
            "shared"
        };
        let own = format!("compatdata/{}/pfx", game.appid());
        match shortcuts::own_prefix_used(ctx, home, game) {
            Some(true) => lines.problems.push(format!(
                "{tag}: the sandbox ran its own prefix ({own}) after the takeover, Steam did not use the {what} prefix"
            )),
            Some(false) => lines.notes.push(format!(
                "{tag}: {own} is left from before the takeover and unused; it holds the sandbox's earlier saves"
            )),
            None => {}
        }
        if !(game.takes_over() || !game.own_files.is_empty() || game.desktop_appid != 0) {
            return;
        }
        if game.takes_over() && game.host_lock.is_none() {
            lines.problems.push(format!(
                "{tag}: shared prefix without host_lock, only the prefix check guards it"
            ));
        }
        let tool = trim_space(&game.compat_tool);
        if game.kind == GameKind::Proton
            && !tool.is_empty()
            && !tool.starts_with('/')
            && !compat::official(tool)
            && libraries::host(ctx).is_ok_and(|l| l.steam_root.is_some())
        {
            match sources::host_has(ctx, tool) {
                Ok(true) => {}
                Ok(false) => lines
                    .problems
                    .push(format!("{tag}: compat tool {tool} is not on the host")),
                Err(_) => lines
                    .unknown
                    .push(format!("{tag}: the host's compat tools cannot be read")),
            }
        }
        if game.desktop_appid == 0 {
            return;
        }
        let desktop = self
            .desktop
            .get_or_insert_with(|| sources::desktop_tools_by_appid(ctx).ok().flatten());
        let Some(desktop) = desktop else {
            return;
        };
        match desktop.get(&game.desktop_appid) {
            None => lines.notes.push(format!(
                "{tag}: desktop shortcut {} is gone",
                game.desktop_appid
            )),
            Some(theirs) if !tool.is_empty() && !theirs.is_empty() && theirs != tool => {
                lines.problems.push(format!(
                    "{tag}: the desktop runs it with {theirs}, the entry with {tool}; Proton converts the prefix at every side switch"
                ));
            }
            Some(_) => {}
        }
    }

    /// The own files of a kept game in the sandbox.
    fn own_files(&self, scope: &Scope, game: &Game, tag: &str, lines: &mut Lines) {
        for file in own::state(self.env.ctx, scope, game) {
            let name = file
                .host
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let line = format!("{tag}: own file {name}");
            if let Some(problem) = &file.problem {
                lines
                    .problems
                    .push(format!("{tag}: {}", self.scrub(problem)));
            } else if file.not_regular {
                lines.problems.push(format!(
                    "{line} is a link or a folder on the desktop, the session uses the desktop's"
                ));
            } else if file.desktop_missing {
                lines
                    .problems
                    .push(format!("{line} is missing on the desktop"));
            } else if !file.copied {
                lines.notes.push(format!(
                    "{line}: its copy is made at the next session start"
                ));
            }
        }
    }
}
