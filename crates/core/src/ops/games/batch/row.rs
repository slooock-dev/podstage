//! One row of a batch add written: as it is, or in place and then copied
//! from the desktop's prefix (see `ops::games::batch`).

use podstage_proto::api::{
    BatchAdded, BatchItem, BatchNote, BatchResult, GameDelete, GameNew, GamePatch, Note, NoteCode,
    PrefixMode,
};
use podstage_proto::{Code, GameId};

use crate::config::{self, Config, SavePair, trim_space};
use crate::games::carry;
use crate::games::model::{Game, Roots};
use crate::prefix::{self, switch as engine};
use crate::run::{Caller, Ctx, Progress};
use crate::saves::pairs;
use crate::sources::{self, Found};

use super::super::sources::save_hint;
use super::super::write::{self, Origin};
use super::super::{add_with, free_id, save_with};
use super::{index, row_code, skip_of};

const SAVE_NOT_ADDED: &str = crate::tr_key!("save folder not added: {why}");
const PICKS_DROPPED: &str = crate::tr_key!(
    "save folders not added, the prefix was not copied: pick {hosts} again after Detach"
);
const SAVE_DROPPED: &str =
    crate::tr_key!("save folder not added, the prefix was not copied: pick it after Detach");
const NOT_COPIED: &str =
    crate::tr_key!("added in place as '{id}'; prefix not copied: {why}; run Detach again");

/// A row's entry: built on the host from the record the caller named.
const HOST: Origin = Origin {
    library_rw: true,
    host_made: true,
};
/// The in-place write before a copy: asks no `library_rw`.
const IN_PLACE: Origin = Origin {
    library_rw: false,
    host_made: true,
};

/// One row being added.
pub(super) struct Row<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) caller: &'a Caller,
    pub(super) index: usize,
    pub(super) item: &'a BatchItem,
    pub(super) found: &'a Found,
    /// The save folders picked from the row's candidates.
    pub(super) pairs: Vec<SavePair>,
    pub(super) label: &'a str,
    pub(super) progress: &'a dyn Progress,
}

impl Row<'_> {
    fn note(&self, id: &GameId, code: NoteCode, detail: String, note: Option<Note>) -> BatchNote {
        BatchNote {
            r#ref: self.item.r#ref.clone(),
            index: index(self.index),
            id: id.clone(),
            code,
            detail,
            note,
        }
    }

    /// An entry whose detail is the English sentence of `note`.
    fn worded(&self, id: &GameId, code: NoteCode, note: Note) -> BatchNote {
        self.note(id, code, sources::english(&note), Some(note))
    }

    fn added(&self, out: &mut BatchResult, id: &GameId) {
        out.added_items.push(BatchAdded {
            index: index(self.index),
            id: id.clone(),
        });
    }

    /// An add as it is: in place, a copy's shared prefix without a desktop
    /// one, or none.
    pub(super) fn plain(
        &self,
        entry: GameNew,
        out: &mut BatchResult,
    ) -> std::result::Result<(), (Code, String)> {
        let saved = add_with(self.ctx, self.caller.clone(), entry, HOST).map_err(skip_of)?;
        let id = saved.game.id.clone();
        self.added(out, &id);
        for sid in saved.library_rw {
            if !out.library_rw.contains(&sid) {
                out.library_rw.push(sid);
            }
        }
        let pin = if !saved.pinned.is_empty() {
            saved.pinned
        } else if saved.game.prefix_mode == PrefixMode::Shared {
            saved.game.compat_tool.clone()
        } else {
            String::new()
        };
        if !pin.is_empty() {
            out.pinned.insert(id.to_string(), pin);
        }
        if !saved.unpinned.is_empty() {
            out.notes.push(unpinned(self, &id, saved.unpinned));
        }
        Ok(())
    }

    /// Adds `entry` (in place) and copies the desktop's prefix. Skipped,
    /// nothing written, when the copy's check refuses; see the module text.
    pub(super) fn copied(
        &self,
        mut entry: GameNew,
        out: &mut BatchResult,
    ) -> std::result::Result<(), (Code, String)> {
        let ctx = self.ctx;
        let cfg = config::load(ctx).map_err(skip_of)?;
        let id = match &entry.id {
            Some(text) => {
                GameId::parse(text).map_err(|_| (Code::Invalid, "id: not valid".to_owned()))?
            }
            None => free_id(ctx, &cfg, &entry.name).map_err(skip_of)?,
        };
        entry.id = Some(id.to_string());
        entry.confirm = None;
        let patch = write::patch_of(&entry);
        let probe = write::Write {
            base: None,
            patch: &patch,
            id: entry.id.as_deref(),
            adopt: entry.adopt_data,
            appears: None,
            confirm: &[],
            origin: IN_PLACE,
        }
        .draft(ctx, &cfg)
        .map_err(skip_of)?;
        engine::check_detach(ctx, &probe).map_err(skip_of)?;
        let saved = add_with(ctx, self.caller.clone(), entry, IN_PLACE).map_err(skip_of)?;
        let id = saved.game.id.clone();
        let say = Labeled {
            label: self.label,
            inner: self.progress,
        };
        let carry = |cfg: &Config, g: &Game| carry::before_switch(ctx, cfg, g);
        let why = match engine::detach_with(ctx, &id, &carry, &say) {
            Ok(s) => {
                self.added(out, &id);
                for n in &s.notes {
                    // The other lines of a detach are host text.
                    let worded = (n.as_str() == prefix::pin::UNPINNED_UMU)
                        .then(|| sources::plain(prefix::pin::UNPINNED_UMU));
                    out.notes
                        .push(self.note(&id, NoteCode::DetachNote, n.clone(), worded));
                }
                match s.waiting {
                    Some(w) => w,
                    None => {
                        self.after_copy(&id, out);
                        return Ok(());
                    }
                }
            }
            Err(e) => {
                if refusal(e.code) && !self.begun(&id) && self.withdrawn(&id) {
                    // Refused before the copy began: the entry goes again,
                    // a refused copy adds nothing. A failure keeps it in
                    // place: Detach runs the copy again.
                    return Err((row_code(e.code), e.detail));
                }
                self.added(out, &id);
                e.detail
            }
        };
        let note = sources::note(NOT_COPIED, &[("id", id.as_str()), ("why", &why)]);
        out.notes
            .push(self.worded(&id, NoteCode::PrefixNotCopied, note));
        self.saves_dropped(&id, out);
        Ok(())
    }

    /// Names the save folders the row picked when its copy did not run: a
    /// later Detach does not add them, and dropped without a word the
    /// pick would vanish, silently.
    fn saves_dropped(&self, id: &GameId, out: &mut BatchResult) {
        let picked: Vec<&str> = self.pairs.iter().map(|p| p.host.as_str()).collect();
        let note = if !picked.is_empty() {
            sources::note(PICKS_DROPPED, &[("hosts", &picked.join(", "))])
        } else if self.item.save {
            sources::plain(SAVE_DROPPED)
        } else {
            return;
        };
        out.notes
            .push(self.worded(id, NoteCode::SaveNotAdded, note));
    }

    /// After a finished copy: the pin, the umu note, the save pairs.
    fn after_copy(&self, id: &GameId, out: &mut BatchResult) {
        let ctx = self.ctx;
        let Ok(cfg) = config::load(ctx) else {
            return;
        };
        let Some(raw) = cfg.games.iter().find(|g| &g.id == id) else {
            return;
        };
        if !trim_space(&raw.compat_tool).is_empty() {
            out.pinned.insert(id.to_string(), raw.compat_tool.clone());
        } else if raw.kind == config::GameKind::Umu {
            out.notes
                .push(unpinned(self, id, prefix::pin::UNPINNED_UMU.to_owned()));
        }
        let saves = if self.item.save {
            self.newest_pair(raw).into_iter().collect()
        } else {
            self.pairs.clone()
        };
        if saves.is_empty() {
            return;
        }
        let patch = GamePatch {
            saves: Some(saves.into_iter().map(api_pair).collect()),
            ..GamePatch::default()
        };
        if let Err(e) = save_with(ctx, self.caller.clone(), id, patch, HOST) {
            let (_, why) = skip_of(e);
            let note = sources::note(SAVE_NOT_ADDED, &[("why", &why)]);
            out.notes
                .push(self.worded(id, NoteCode::SaveNotAdded, note));
        }
    }

    /// The pair of the newest save folder of the desktop's prefix, for
    /// `save`.
    fn newest_pair(&self, raw: &config::RawGame) -> Option<SavePair> {
        let (_, host) = self.found.desktop_prefix.as_deref().and_then(save_hint)?;
        let roots = Roots::resolve(&self.ctx.paths);
        let game = Game::parse(raw, &roots).ok()?;
        let host = sources::home_relative(&roots, &host);
        let sandbox = pairs::default_sandbox_path(&self.ctx.paths, &roots, &game, &host);
        Some(SavePair { host, sandbox })
    }

    /// The copy of game `id` began: the entry left the desktop's prefix or
    /// a stopped change leaves it out. True also when that cannot be
    /// read: withdrawn after its config write, a begun copy would lose its
    /// entry while its folders stay.
    fn begun(&self, id: &GameId) -> bool {
        let Ok(cfg) = config::load(self.ctx) else {
            return true;
        };
        let Some(raw) = cfg.games.iter().find(|g| &g.id == id) else {
            return true;
        };
        if raw.prefix_mode != config::PrefixMode::Desktop {
            return true;
        }
        Game::parse(raw, &Roots::resolve(&self.ctx.paths))
            .map_or(true, |g| prefix::left_out(self.ctx, &g).is_some())
    }

    /// Removes `id`, added in place a moment ago; false when that fails
    /// (the game then stays in place, with a `prefix_not_copied` note).
    fn withdrawn(&self, id: &GameId) -> bool {
        match super::super::delete(self.ctx, self.caller.clone(), id, GameDelete::default()) {
            Ok(_) => true,
            Err(e) => {
                log::warn!("{id}: added in place, not withdrawn: {}", e.detail);
                false
            }
        }
    }
}

fn api_pair(p: SavePair) -> podstage_proto::api::SavePair {
    podstage_proto::api::SavePair {
        host: p.host,
        sandbox: p.sandbox,
    }
}

/// `code` is a refusal of the copy: it may not run now (a session, an
/// open Steam, a held lock, saves not settled, a process in a prefix, a
/// stopped change) and wrote nothing of its own. Any other code is a
/// failure: the entry stays in place with `prefix_not_copied` (R-GAM-24).
fn refusal(code: Code) -> bool {
    matches!(
        code,
        Code::SessionRunning
            | Code::OtherSession
            | Code::SandboxSteamOpen
            | Code::Busy
            | Code::LockBusy
            | Code::SaveConflict
            | Code::SavePending
            | Code::PairOutsidePrefix
            | Code::DesktopUsesPrefix
            | Code::MoveUnfinished
            | Code::GamesDir
            | Code::BackupChanged
            | Code::NotSwitchable
            | Code::ConversionUnsaved
            | Code::NoAnswer
    )
}

/// The note of a umu row no Proton is pinned for: `detail` is the pin's
/// sentence, a catalog key.
fn unpinned(row: &Row<'_>, id: &GameId, detail: String) -> BatchNote {
    let note = sources::plain(&detail);
    row.note(id, NoteCode::UnpinnedUmu, detail, Some(note))
}

/// The progress of a row's copy, each line after the row's label.
struct Labeled<'a> {
    label: &'a str,
    inner: &'a dyn Progress,
}

impl Progress for Labeled<'_> {
    fn step(&self, line: &str) {
        self.inner.step(&format!("{}: {line}", self.label));
    }
}
