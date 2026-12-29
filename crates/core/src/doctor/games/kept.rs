//! What the games keep that no session runs, and the facts of a sandbox's
//! account and `/home` link for its taken-over games.

use std::collections::BTreeSet;
use std::path::Path;

use podstage_proto::GameId;

use super::{Lines, Look};
use crate::config::SandboxConfig;
use crate::games::model::Game;
use crate::podman::argv;
use crate::prefix::desktop;
use crate::prefix::{self, Leftover, backups};
use crate::session::gates;
use crate::steam::login;

impl Look<'_> {
    /// What the games keep that no session runs: the listed backups with
    /// their stored size and the leftover prefixes.
    pub(super) fn kept(&self, lines: &mut Lines) {
        let ctx = self.env.ctx;
        let ids = prefix::stored_ids(ctx).map(|stored| {
            let mut ids: BTreeSet<GameId> = stored.into_iter().collect();
            ids.extend(self.cfg.games.iter().map(|g| g.id.clone()));
            ids
        });
        let Ok(ids) = ids else {
            lines
                .unknown
                .push("the games folder cannot be listed".to_owned());
            return;
        };
        for id in &ids {
            let Ok(listed) = backups::list(ctx, id) else {
                lines
                    .unknown
                    .push(format!("{id}: the backup list cannot be read"));
                continue;
            };
            for entry in listed.into_iter().map(|l| l.entry) {
                let size = match &entry.measured {
                    Some(at) => format!(
                        "{}, measured {}",
                        human_size(entry.size.unwrap_or_default()),
                        at.chars().take(10).collect::<String>()
                    ),
                    None => "size not measured".to_owned(),
                };
                let mut what = self.scrub(&entry.why);
                if !entry.sandbox.is_empty() {
                    what = format!("{what}, {}", self.scrub(&entry.sandbox));
                }
                let path = self.shown_written(Path::new(&entry.path));
                lines
                    .notes
                    .push(format!("{id}: backup {path} ({size}, {what})"));
            }
        }
        let Ok(leftovers) = prefix::leftovers(ctx) else {
            lines
                .unknown
                .push("the leftover prefixes cannot be looked for".to_owned());
            return;
        };
        for leftover in leftovers {
            lines.notes.push(match leftover {
                Leftover::Orphan { game, path } => format!(
                    "orphan prefix {} (no game {game})",
                    self.shown_written(&path)
                ),
                Leftover::Parallel {
                    sandbox,
                    game,
                    path,
                    hidden: true,
                } => format!(
                    "{sandbox}/{game}: prefix {} kept while the game is hidden",
                    self.shown_written(&path)
                ),
                Leftover::Parallel {
                    sandbox,
                    game,
                    path,
                    hidden: false,
                } => format!(
                    "{sandbox}/{game}: unused parallel prefix {}",
                    self.shown_written(&path)
                ),
            });
        }
    }

    /// Why the host home gets no `/home` link in a session that needs one,
    /// resolved below the host root.
    fn home_link_problem(&self) -> Option<&'static str> {
        let user = self.env.ctx.paths.home.as_deref()?;
        let root = std::fs::canonicalize(self.env.host.path("/")).ok()?;
        let real = std::fs::canonicalize(self.env.host.path(&user.to_string_lossy())).ok()?;
        argv::home_link_problem(user, &Path::new("/").join(real.strip_prefix(root).ok()?))
    }

    /// The account facts of a sandbox with taken-over games: with
    /// `close_desktop_steam` off a shared login refuses them at a start;
    /// with it on, a desktop Steam that runs beside the session breaks
    /// their desktop starts.
    pub(super) fn account(
        &mut self,
        sandbox: &SandboxConfig,
        home: &Path,
        shown: &[Game],
        lines: &mut Lines,
    ) {
        if !shown.iter().any(Game::takes_over) {
            return;
        }
        let ctx = self.env.ctx;
        let sid = &sandbox.name;
        if let Some(why) = self.home_link_problem() {
            lines.problems.push(format!("{sid}: {why}"));
        }
        let mine = login::accounts(home).ok().map(|a| login::candidates(&a));
        if !self.cfg.host.close_desktop_steam {
            if gates::desktop_login_matches(ctx, mine.as_deref()) {
                lines.problems.push(format!(
                    "{sid}: close_desktop_steam is off and host and sandbox use the same Steam account; taken-over games are refused at session start"
                ));
            }
            return;
        }
        if !gates::desktop_on_account(ctx, &self.homes, mine.as_deref()) {
            return;
        }
        match desktop::session_rows(ctx, self.rows) {
            Some(rows) if rows.iter().any(|r| r.live() && &r.sid == sid) => {
                lines.problems.push(format!(
                    "{sid}: desktop Steam runs with the sandbox's account; desktop game starts die until it restarts"
                ));
            }
            Some(_) => {}
            None => lines.unknown.push(format!(
                "{sid}: podman gave no answer about the running session"
            )),
        }
    }
}

/// A stored size in 1024 steps.
fn human_size(size: u64) -> String {
    let mut value = size as f64;
    for unit in ["B", "KB", "MB"] {
        if value < 1024.0 {
            return if unit == "B" {
                format!("{size} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.1} GB")
}
