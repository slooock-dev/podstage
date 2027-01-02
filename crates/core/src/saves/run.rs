//! One engine run under the vault lock: the state as read, the pairs and
//! their identities, the log lines, and the snapshots it takes.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use podstage_proto::api::Side;
use podstage_proto::session_files::paths::{VAULT_SNAPSHOTS, VAULT_STATE};
use podstage_proto::session_files::{
    Identity, Loose, PairState, SnapshotIdentityFile, VaultPair, VaultStateFile, limits,
};

use crate::error::{Error, Result};
use crate::fsx::{Folder, failpoint};
use crate::run::Ctx;

use super::text;
use super::tree;
use super::vault::{VaultGuard, refused, snapshot_seconds};

/// Snapshots kept besides the held and the moved-in ones (R-SAV-09).
pub const KEEP_SNAPSHOTS: usize = 10;
/// Reason prefix of a snapshot moved in from another vault: the only copy
/// of another sandbox's saves, never pruned and not counted.
pub const FROM_SANDBOX: &str = "from-";
/// Reason of a snapshot of a host side that an interim sync of the same run
/// of the game wrote: a state between two of its syncs. Only the newest
/// one is kept: a game that saves for hours would push the snapshots of
/// every earlier run out, silently.
pub const INTERIM: &str = "interim";

pub(crate) struct Run<'a> {
    pub ctx: &'a Ctx,
    pub guard: &'a VaultGuard<'a>,
    phase: &'static str,
    pub state: VaultStateFile,
    pub pairs: Vec<VaultPair>,
    /// `[host_real, sandbox]` per pair (R-SAV-08).
    pub idents: Vec<[String; 2]>,
    pub lines: Vec<String>,
    /// Pairs left out: a side could not be read (R-SAV-01).
    pub left_out: Vec<usize>,
    /// A pair reached a decision, or a restore found a pair's host side.
    pub compared: bool,
    /// Snapshot names this run took, per side and reason.
    names: Vec<(Side, &'static str, String)>,
}

impl<'a> Run<'a> {
    /// Reads state and pairs; an index whose recorded identity differs from
    /// its pair's loses its agreed state (R-SAV-08), an entry without one
    /// adopts it. A state that cannot be read refuses the run.
    pub fn new(ctx: &'a Ctx, guard: &'a VaultGuard<'a>, phase: &'static str) -> Result<Run<'a>> {
        let state = guard.vault().state()?;
        let pairs = guard.vault().pairs();
        let idents = pairs
            .iter()
            .map(|p| {
                [
                    p.host_real.clone().unwrap_or_else(|| p.host.clone()),
                    p.sandbox.clone(),
                ]
            })
            .collect();
        let mut run = Run {
            ctx,
            guard,
            phase,
            state,
            pairs,
            idents,
            lines: Vec::new(),
            left_out: Vec::new(),
            compared: false,
            names: Vec::new(),
        };
        let entries = run.state.pairs.len()
            + (0..run.pairs.len())
                .filter(|i| !run.state.pairs.contains_key(&i.to_string()))
                .count();
        if entries as u64 > limits::VAULT_STATE_FILE_PAIRS_ITEMS {
            return Err(refused(format!(
                "{} would hold {entries} pairs, more than the {} it may; nothing written",
                guard.vault().path().join(VAULT_STATE).display(),
                limits::VAULT_STATE_FILE_PAIRS_ITEMS
            )));
        }
        for idx in 0..run.idents.len() {
            let ident = run.idents[idx].clone();
            let entry = run.entry(idx);
            let changed = entry
                .identity
                .as_ref()
                .is_some_and(|recorded| *recorded != Loose::Typed(ident.clone()));
            if changed {
                *entry = new_entry();
            }
            entry.identity = Some(Identity::Typed(ident));
            if changed {
                run.log(format!("pair {idx}: folders changed, synced as a new pair"));
            }
        }
        Ok(run)
    }

    /// Leaves pair `idx` out of the run: logged with the reason, the other
    /// pairs go on. Its state entry is not decided on; the caller has only
    /// dropped the agreed entries at or below a name outside the sync.
    pub fn leave_out(&mut self, idx: usize, e: &Error) {
        self.left_out.push(idx);
        self.log(format!("pair {idx}: left out, {}", e.detail));
    }

    pub fn now_f64(&self) -> f64 {
        text::unix_f64(self.ctx.clock.now())
    }

    pub fn log(&mut self, msg: String) {
        let stamp = text::log_stamp(text::unix_secs_i64(self.ctx.clock.now()));
        self.lines.push(format!("{stamp} {} {msg}", self.phase));
    }

    /// The state entry of pair `idx`, made when missing.
    pub fn entry(&mut self, idx: usize) -> &mut PairState {
        self.state
            .pairs
            .entry(idx.to_string())
            .or_insert_with(new_entry)
    }

    pub fn paths(&self, idx: usize) -> (&Path, &Path) {
        let p = &self.pairs[idx];
        (Path::new(&p.host), Path::new(&p.sandbox))
    }

    /// Whether pair `idx` was synced since the running game started: an
    /// interim sync wrote its host side in this run.
    pub fn synced_since_start(&self, idx: usize) -> bool {
        let synced = self.state.pairs.get(&idx.to_string());
        match (synced.and_then(|e| e.synced_at), &self.state.running) {
            (Some(at), Some(marker)) => at > marker.since,
            _ => false,
        }
    }

    /// Copies side folder `from` (at `src`, named in errors) into
    /// `snapshots/<name>/<idx>` and records the pair identity in
    /// `<idx>.json` (R-SAV-05). None when `from` holds no regular file:
    /// nothing to keep. One name per side and reason in a run. The copy and
    /// the folders it made are synced before the caller writes the side:
    /// a power loss never keeps a mirror's deletes without their snapshot.
    pub fn snapshot(
        &mut self,
        idx: usize,
        side: Side,
        reason: &'static str,
        from: &Folder,
        src: &Path,
    ) -> Result<Option<String>> {
        let walked = tree::walk(from).map_err(|e| Error::io("read", src, &e))?;
        if !walked.any_regular {
            return Ok(None);
        }
        let name = match self
            .names
            .iter()
            .find(|(s, r, _)| *s == side && *r == reason)
        {
            Some((_, _, name)) => name.clone(),
            None => {
                let name = self.new_name(side, reason);
                self.names.push((side, reason, name.clone()));
                name
            }
        };
        let vault = self.guard.vault();
        let at = vault.path().join(VAULT_SNAPSHOTS).join(&name);
        let index = OsString::from(idx.to_string());
        let made = failpoint::step("snapshot folder").and_then(|()| {
            let snaps = vault
                .folder()
                .open_below(&[OsStr::new(VAULT_SNAPSHOTS)], true)?;
            let snap = snaps.open_below(&[OsStr::new(&name)], true)?;
            let to = snap.open_below(&[index.as_os_str()], true)?;
            vault.folder().sync()?;
            snaps.sync()?;
            Ok((snap, to))
        });
        let (snap, to) = made.map_err(|e| Error::io("create", &at.join(&index), &e))?;
        tree::copy_tree(from, &to).map_err(|e| Error::io("snapshot", src, &e))?;
        if let Some(ident) = self.idents.get(idx) {
            let file = SnapshotIdentityFile {
                identity: Some(Identity::Typed(ident.clone())),
                extra: Default::default(),
            };
            self.guard
                .write_identity(&snap, &at, &OsString::from(format!("{idx}.json")), &file)?;
        } else {
            snap.sync().map_err(|e| Error::io("sync", &at, &e))?;
        }
        Ok(Some(name))
    }

    /// `<stamp>-<side>-<reason>`, the stamp one second past the newest
    /// snapshot on disk when that is not older than now: names are unique
    /// and strictly increasing.
    fn new_name(&self, side: Side, reason: &str) -> String {
        let now = text::unix_secs_i64(self.ctx.clock.now());
        let last = self
            .guard
            .vault()
            .snapshot_names()
            .iter()
            .filter_map(|n| snapshot_seconds(n))
            .max();
        let stamp = match last {
            Some(last) if last >= now => last + 1,
            _ => now,
        };
        format!("{}-{}-{reason}", text::snapshot_stamp(stamp), side.as_str())
    }

    /// Ends the run: `last_sync`, the state written, old snapshots pruned,
    /// the lines appended to `log.txt`. `last_sync` moves only after a
    /// compared pair: the UI would show a sync that did not happen.
    pub fn finish(mut self) -> Result<Vec<String>> {
        if self.compared {
            self.state.last_sync = Some(self.now_f64());
        }
        self.guard.write_state(&self.state)?;
        prune(self.guard, &self.state);
        self.guard.vault().append_log(&self.lines);
        Ok(self.lines)
    }
}

/// An empty state entry.
pub(crate) fn new_entry() -> PairState {
    PairState {
        conflict: None,
        identity: None,
        manifest: None,
        status: None,
        synced_at: None,
        extra: Default::default(),
    }
}

/// The reason in snapshot name `<stamp>-<side>-<reason>`.
fn reason(name: &str) -> &str {
    name.splitn(3, '-').nth(2).unwrap_or_default()
}

/// Whether snapshot `name` was moved in from another vault.
pub fn moved_in(name: &str) -> bool {
    reason(name).starts_with(FROM_SANDBOX)
}

/// Keeps the [`KEEP_SNAPSHOTS`] newest snapshots, of the [`INTERIM`] ones
/// the newest alone, plus every one a conflict of any entry names (removed
/// pairs included) and every moved-in one, which do not count (R-SAV-09).
/// A folder that cannot be removed is logged and left.
fn prune(guard: &VaultGuard<'_>, state: &VaultStateFile) {
    let held: Vec<&str> = state
        .pairs
        .values()
        .filter_map(|e| e.conflict.as_ref())
        .flat_map(|c| [&c.host_snapshot, &c.sandbox_snapshot])
        .filter_map(|n| n.as_ref()?.as_deref())
        .collect();
    let mut names = guard.vault().snapshot_names();
    names.reverse();
    names.retain(|n| !held.contains(&n.as_str()) && !moved_in(n));
    let newest = names.iter().find(|n| reason(n) == INTERIM).cloned();
    let (between, counted): (Vec<String>, Vec<String>) = names
        .into_iter()
        .partition(|n| reason(n) == INTERIM && Some(n) != newest.as_ref());
    let gone: Vec<String> = between
        .into_iter()
        .chain(counted.into_iter().skip(KEEP_SNAPSHOTS))
        .collect();
    if gone.is_empty() {
        return;
    }
    let Ok(Some(snaps)) = guard.vault().snapshots() else {
        return;
    };
    for name in gone {
        let removed =
            failpoint::step("prune").and_then(|()| snaps.remove_all(OsStr::new(name.as_str())));
        if let Err(e) = removed {
            log::warn!(
                "cannot prune snapshot {name} of {}: {e}",
                guard.vault().path().display()
            );
        }
    }
}
