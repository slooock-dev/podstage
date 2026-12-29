//! The folders no row and no bind source a caller names may be, lie in or
//! hold: the program's config folder, the data folder's `setup`, `state`,
//! overlay storage, saves, host files and session binary folder, the head
//! socket's folder, the shares folder, and the HOME of every other sandbox
//! of the config. A record in `setup` or `state` decides which file a unit
//! starts: seen by a session it leaks, written by one the next unit start
//! runs what the session chose. The host files hold the identity's private
//! key; the session binary is what `podman exec` runs in every session; the
//! head socket pairs devices. The shares folder holds every session's share
//! dir, which its app sees read-only but for `app`: mounted, a path into it
//! would be writable around that view, and reach the other sessions'. The
//! overlay storage and the saves hold every sandbox's library writes and
//! save games, a HOME its Steam sign-in: a session that sees them reads or
//! changes another sandbox's.
//!
//! No path is let in by where it lies: the one way into the saves is the
//! vault binds `podman::argv` builds itself. They meet every guarded
//! folder but the saves ([`Own::hit_vault`]), so a config folder a vault
//! is, holds or lies in refuses the start, also where it is the saves: a
//! sandbox would see it. Only the HOMEs of configured sandboxes
//! are guarded; a removed sandbox's kept HOME is a folder like any other
//! here. A whole-disk extra mount that holds another sandbox's HOME is
//! left out with it; the cause names the HOME, so a folder beside it can
//! be mounted instead.

use std::path::{Path, PathBuf};

use podstage_proto::Sid;

use crate::config::Config;
use crate::config::folders::spellings;
use crate::error::Result;
use crate::run::Ctx;

/// One guarded folder: as the cause names it, and its two spellings.
struct Guarded {
    name: PathBuf,
    spelled: [PathBuf; 2],
}

impl Guarded {
    fn new(name: PathBuf) -> Guarded {
        Guarded {
            spelled: spellings(&name),
            name,
        }
    }
}

/// The guarded folders of one start, each resolved once: every view
/// ([`Own`]) of the start reads them.
pub(crate) struct Guards {
    /// Guarded for every session: config, setup, state, overlay storage,
    /// host files, the session binary's folder, the head socket's folder,
    /// the shares folder.
    fixed: Vec<Guarded>,
    /// The saves: guarded for every row and bind source but the vault
    /// binds. Kept apart so that only this guard is skipped for them,
    /// whatever the other guards' paths are.
    saves: Guarded,
    /// Each configured sandbox's HOME.
    homes: Vec<(Sid, Guarded)>,
}

impl Guards {
    pub fn of(ctx: &Ctx, cfg: &Config) -> Result<Guards> {
        let data = &ctx.paths.data_dir;
        let mut fixed = vec![
            ctx.paths.config_dir.clone(),
            data.join("setup"),
            data.join("state"),
            ctx.paths.overlays_dir(),
            ctx.paths.host_dir(),
            ctx.paths.shares_dir(),
        ];
        fixed.extend(ctx.paths.session_binary().parent().map(Path::to_path_buf));
        fixed.extend(ctx.paths.head_socket().parent().map(Path::to_path_buf));
        let mut homes = Vec::new();
        for s in &cfg.sandboxes {
            let home = cfg.home_dir(&ctx.paths, s)?;
            homes.push((s.name.clone(), Guarded::new(home)));
        }
        Ok(Guards {
            fixed: fixed.into_iter().map(Guarded::new).collect(),
            saves: Guarded::new(ctx.paths.saves_dir()),
            homes,
        })
    }

    /// Each configured sandbox's HOME as the config gives it.
    pub fn homes(&self) -> impl Iterator<Item = &Path> {
        self.homes.iter().map(|(_, g)| g.name.as_path())
    }

    /// The guarded folders as the sessions of the configured sandbox `sid`
    /// see them.
    pub fn of_sandbox(&self, sid: &Sid) -> Own<'_> {
        let mine = self
            .homes
            .iter()
            .find(|(s, _)| s == sid)
            .map(|(_, g)| g.spelled.clone());
        Own { guards: self, mine }
    }

    /// The guarded folders as the session with the HOME `home` sees them
    /// (the runtime session's, which its start gives).
    pub fn of_home(&self, home: &Path) -> Own<'_> {
        Own {
            guards: self,
            mine: Some(spellings(home)),
        }
    }
}

/// The guarded folders as one session sees them: every one but the HOMEs
/// that share a spelling with the session's own.
pub(crate) struct Own<'a> {
    guards: &'a Guards,
    mine: Option<[PathBuf; 2]>,
}

impl Own<'_> {
    /// The guarded folder `path`, written or resolved, is, lies in or
    /// holds; None when it is free.
    pub fn hit(&self, path: &Path) -> Option<PathBuf> {
        self.hit_spelled(&spellings(path))
    }

    /// [`Own::hit`] for a path whose [`spellings`] are `p`.
    pub fn hit_spelled(&self, p: &[PathBuf; 2]) -> Option<PathBuf> {
        self.find(p, true)
    }

    /// [`Own::hit`] for a vault bind source: every guarded folder but the
    /// saves. The saves guard is skipped by which guard it is, never by
    /// path: a config folder that is the saves, in either spelling, still
    /// hits.
    pub fn hit_vault(&self, path: &Path) -> Option<PathBuf> {
        self.find(&spellings(path), false)
    }

    /// The first guarded folder `p` meets, the saves only with `saves`.
    fn find(&self, p: &[PathBuf; 2], saves: bool) -> Option<PathBuf> {
        let mine = |g: &&Guarded| {
            self.mine
                .as_ref()
                .is_some_and(|m| g.spelled.iter().any(|x| m.contains(x)))
        };
        let homes = self.guards.homes.iter().map(|(_, g)| g);
        self.guards
            .fixed
            .iter()
            .chain(saves.then_some(&self.guards.saves))
            .chain(homes.filter(|g| !mine(g)))
            .find(|g| meets(p, &g.spelled))
            .map(|g| g.name.clone())
    }
}

/// A spelling of `a` is a spelling of `b`, lies in it or holds it.
fn meets(a: &[PathBuf; 2], b: &[PathBuf; 2]) -> bool {
    a.iter()
        .any(|x| b.iter().any(|y| x.starts_with(y) || y.starts_with(x)))
}
