//! Batch add from a source (F-GAC-16, R-GAM-24): a client names which
//! row (`source`, `ref`), the prefix, the name, `save`, an id; every entry
//! is read again on the host from its reference ([`sources::find`]) and
//! added under [`super::add`]'s rules, one write per row. A device names
//! no path but a scan reference, which must lie inside its browse roots;
//! the entry's paths are built on the host from the record and the device
//! bound does not judge them: a take-over whose icon lies in a dot
//! folder is added as the desktop set it up.
//!
//! A row on a desktop prefix runs there in place (`desktop`) or gets a
//! copy (`shared`): added in place without the `library_rw` question
//! (the entry leaves the desktop's prefix right after, an overlay
//! sandbox leaves it out of a start until then), then
//! `prefix::switch::detach_with` copies the prefix to the game's shared
//! place and never moves or changes the desktop's folder. The copy's own
//! checks run first on the entry not written yet
//! ([`prefix::switch::check_detach`]): a refused copy adds nothing. A
//! refusal after the write, before the copy began, withdraws the entry; a
//! copy that fails, began or waits keeps it in place with a
//! `prefix_not_copied` note (Detach finishes it).
//!
//! `save_pairs` names save folders of a Wine-runner row by their host path;
//! the pairs stored are the ones [`super::sources::save_candidates`] finds
//! again, never the client's text, and are written after the copy.

use std::collections::BTreeMap;

use podstage_proto::api::{
    BatchAdd, BatchItem, BatchResult, BatchSkip, Confirm, PrefixMode, SaveCandidate, SourceRef,
};
use podstage_proto::{Code, GameId, Sid};
use serde_json::Value;

use crate::config::{self, Problems, SavePair, has_category_c, trim_space};
use crate::error::{Error, Result};
use crate::games::model::Roots;
use crate::games::places::KeptLibraries;
use crate::ops::fs as host_fs;
use crate::run::{Caller, Ctx, Progress};
use crate::sources::{self, Found};

use super::sources::{Ident, Seen, entry_for, library_rw_of, linked, save_candidates, source};
use super::{confirm_codes, write};

mod row;

use row::Row;

/// The progress step of a row as it starts, after its label and `: `.
pub const ADDING: &str = "adding";
const SAVE_SHARED: &str = "save folders go with a row copied from the desktop's prefix; in place \
                           the desktop's prefix keeps its saves";
const SAVE_ONCE: &str = "save_pairs and save do not go together";
const NO_CANDIDATE: &str = "save_pairs: not a save folder found for this game";
const SAME_FOLDER: &str = "save_pairs: two folders sync into the same session folder";

/// What [`batch_add`] refuses before anything is written, for the route to
/// answer before its job: `Invalid` naming the item for an empty list, a
/// source without records to add (`manual`), a prefix other than `desktop`
/// or `shared`, a bad name or id, a reference without its parts, `save` or
/// `save_pairs` on a row that is not a copy of a desktop prefix or both at
/// once, and for an unknown confirm code; `confirm_needed` (`library_rw`)
/// as [`batch_add`] asks it, `local_only` in its place for a device. A
/// page asks the question on the request's answer only, never on a failed
/// job. Reads record sources; a scan reference has no desktop prefix, so
/// no folder is walked for it.
pub fn check_batch(ctx: &Ctx, caller: Caller, req: &BatchAdd) -> Result<()> {
    let confirm = confirm_codes(req.confirm.as_deref().unwrap_or_default())?;
    shape(req)?;
    let cfg = config::load(ctx)?;
    let roots = Roots::resolve(&ctx.paths);
    let records = req
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| source(item.source.as_str()).is_ok_and(|s| !s.reads_dirs));
    let mut picks = find_all(ctx, &caller, records);
    choose(&cfg, &roots, &caller, &confirm, &mut picks)
}

fn shape(req: &BatchAdd) -> Result<()> {
    let mut bad = Problems::default();
    if req.items.is_empty() {
        bad.add("items", "must be a non-empty list");
    }
    let names: Vec<&str> = sources::registry().iter().map(|s| s.name).collect();
    for (i, item) in req.items.iter().enumerate() {
        let at = |key: &str| format!("items[{i}].{key}");
        let src = sources::registry()
            .iter()
            .find(|s| s.name == item.source.as_str());
        match src {
            None => bad.add(at("source"), format!("must be one of {}", names.join(", "))),
            Some(s) if s.reads_dirs => {
                let part =
                    |v: &Option<String>| v.as_deref().is_some_and(|t| !trim_space(t).is_empty());
                if !part(&item.r#ref.folder) || !part(&item.r#ref.target) {
                    bad.add(at("ref"), "names the folder and the start file");
                }
            }
            Some(_) => {
                if !item
                    .r#ref
                    .key
                    .as_deref()
                    .is_some_and(|k| !trim_space(k).is_empty())
                {
                    bad.add(at("ref"), "names the record by its key");
                }
            }
        }
        if matches!(item.prefix, Some(PrefixMode::None | PrefixMode::Parallel)) {
            bad.add(at("prefix"), "must be desktop or shared");
        }
        if let Some(name) = &item.name {
            if trim_space(name).is_empty() {
                bad.add(at("name"), "must not be blank");
            } else if name.chars().count() > 128 {
                bad.add(at("name"), "must be at most 128 characters");
            } else if has_category_c(name) {
                bad.add(
                    at("name"),
                    "must not contain control, format, private-use or unassigned characters",
                );
            }
        }
        if let Some(id) = &item.id
            && GameId::parse(id).is_err()
        {
            bad.add(
                at("id"),
                "must be [a-z0-9][a-z0-9-]{0,62} and no reserved id",
            );
        }
        if item.save && !item.save_pairs.is_empty() {
            bad.add(at("save_pairs"), SAVE_ONCE);
        }
        if item.adopt_data && item.id.is_none() {
            bad.add(at("adopt_data"), "goes with an explicit id");
        }
    }
    bad.into_result()
}

/// One item: its row read again on the host, its prefix, or why it is
/// skipped.
struct Pick<'a> {
    index: usize,
    item: &'a BatchItem,
    found: Option<Found>,
    prefix: Option<PrefixMode>,
    skip: Option<(Code, String)>,
}

impl Pick<'_> {
    fn label(&self) -> String {
        if let Some(name) = &self.item.name {
            return trim_space(name).to_owned();
        }
        if let Some(f) = &self.found {
            return f.row.name.clone();
        }
        let r = &self.item.r#ref;
        r.key
            .clone()
            .or_else(|| r.target.clone())
            .unwrap_or_default()
    }
}

/// Adds the rows `req.items` to the global list, each shown in every
/// sandbox (see the module text). A `desktop` row runs in the desktop's
/// prefix; a `shared` row on a desktop prefix is copied, `save` adding the
/// newest save folder found there as a pair; a `shared` row without one
/// starts on an empty shared prefix. The prefix left out is the row's
/// default, `shared` where an in-place take-over would need `library_rw`.
///
/// Refused before anything is written: those of [`check_batch`];
/// `confirm_needed` (`library_rw`, extra `sandboxes`) once for every
/// in-place take-over on Steam's own Proton in an overlay sandbox, unless
/// confirmed (then each such sandbox switches); for a device `local_only`
/// in its place, confirmed or not: only a local caller switches a
/// sandbox to `library_rw`. A row that
/// cannot be added is skipped with its code, the rows after it go on:
/// `source_gone`, `source_unreadable`, `forbidden` (a device's scan
/// reference outside its roots), `blocked`, `invalid` (a prefix not
/// offered, the add's field errors), `duplicate` (R-GAM-24, a row added
/// earlier in the batch included; a `save_pairs` entry that is no save
/// folder of the row is `invalid`), the code a copy is refused with, the
/// add's own refusals, `write_failed` for a write that failed outside the
/// add's rules. `no_answer` is never a code of the batch: a source that
/// does not answer is `source_unreadable`. Copies whole prefixes: run it as
/// a job.
pub fn batch_add(
    ctx: &Ctx,
    caller: Caller,
    req: BatchAdd,
    progress: &dyn Progress,
) -> Result<BatchResult> {
    let confirm = confirm_codes(req.confirm.as_deref().unwrap_or_default())?;
    shape(&req)?;
    let cfg = config::load(ctx)?;
    let roots = Roots::resolve(&ctx.paths);
    let mut picks = find_all(ctx, &caller, req.items.iter().enumerate());
    choose(&cfg, &roots, &caller, &confirm, &mut picks)?;
    let texts: Vec<String> = confirm.iter().map(|c| c.as_str().to_owned()).collect();
    let mut seen = Seen::of(&cfg, &roots);
    let libs = KeptLibraries::for_call();
    let mut out = BatchResult {
        added_items: Vec::new(),
        skipped: Vec::new(),
        library_rw: Vec::new(),
        pinned: BTreeMap::new(),
        notes: Vec::new(),
    };
    for p in picks {
        let label = p.label();
        progress.step(&format!("{label}: {ADDING}"));
        // A blocked row is worded by the row's own note.
        let why = p.found.as_ref().and_then(|f| f.row.blocked_note.clone());
        let skip = |code: Code, detail: String| BatchSkip {
            r#ref: p.item.r#ref.clone(),
            index: index(p.index),
            code,
            detail,
            note: why.clone().filter(|_| code == Code::Blocked),
        };
        let mut found = match (p.found, p.skip) {
            (_, Some((code, detail))) => {
                out.skipped.push(skip(code, detail));
                continue;
            }
            (Some(found), None) => found,
            // Every pick has its row or its skip.
            (None, None) => continue,
        };
        linked::share(ctx, &caller, &cfg, &roots, &libs, &mut found);
        let mode = p.prefix.unwrap_or(PrefixMode::None);
        let copy = mode == PrefixMode::Shared && found.desktop_prefix.is_some();
        let mut entry = entry_for(
            &found.row,
            found.desktop_prefix.as_deref(),
            if copy { PrefixMode::Desktop } else { mode },
        );
        if let Some(name) = &p.item.name {
            trim_space(name).clone_into(&mut entry.name);
        }
        entry.id.clone_from(&p.item.id);
        entry.adopt_data = p.item.adopt_data;
        let ident = Ident::of_entry(&entry, &roots);
        if seen.holds(&ident).is_some() {
            out.skipped.push(skip(
                Code::Duplicate,
                format!("{} is already added", entry.name),
            ));
            continue;
        }
        // No pick, no walk: the candidates stat every file below the
        // save bases of the prefix.
        let picked = if p.item.save_pairs.is_empty() {
            Ok(Vec::new())
        } else {
            chosen(&save_candidates(&roots, &found), &p.item.save_pairs)
        };
        let pairs = match picked {
            Ok(pairs) => pairs,
            Err(why) => {
                out.skipped.push(skip(Code::Invalid, why.to_owned()));
                continue;
            }
        };
        let name = entry.name.clone();
        let row = Row {
            pairs,
            ctx,
            caller: &caller,
            index: p.index,
            item: p.item,
            found: &found,
            label: &label,
            progress,
        };
        let done = if copy {
            row.copied(entry, &mut out)
        } else {
            entry.confirm = Some(texts.clone());
            row.plain(entry, &mut out)
        };
        match done {
            Ok(()) => seen.add(ident, &name),
            Err((code, detail)) => out.skipped.push(skip(code, detail)),
        }
    }
    Ok(out)
}

/// Picks each found row's prefix or its skip, then asks the `library_rw`
/// question once for the batch. A device caller is `LocalOnly` for a batch
/// that would switch sandboxes, asked or confirmed (see
/// `write::device::library_rw`).
fn choose(
    cfg: &config::Config,
    roots: &Roots,
    caller: &Caller,
    confirm: &[Confirm],
    picks: &mut [Pick<'_>],
) -> Result<()> {
    let mut rw: Vec<Sid> = Vec::new();
    for p in picks {
        let (Some(found), None) = (&p.found, &p.skip) else {
            continue;
        };
        let row = &found.row;
        if !row.blocked.is_empty() {
            p.skip = Some((Code::Blocked, format!("{}: {}", row.name, row.blocked)));
            continue;
        }
        if let Some(want) = p.item.prefix
            && !row.prefix_choices.contains(&want)
        {
            let offered: Vec<&str> = row.prefix_choices.iter().map(|c| c.as_str()).collect();
            p.skip = Some((
                Code::Invalid,
                format!(
                    "prefix {} is not offered for {}: {}",
                    want.as_str(),
                    row.name,
                    if offered.is_empty() {
                        "none".to_owned()
                    } else {
                        offered.join(", ")
                    }
                ),
            ));
            continue;
        }
        let need = library_rw_of(cfg, roots, found);
        let prefix = p.item.prefix.or(if need.is_empty() {
            row.prefix
        } else {
            Some(PrefixMode::Shared)
        });
        let copy = prefix == Some(PrefixMode::Shared) && found.desktop_prefix.is_some();
        let save_key = if p.item.save {
            Some("save")
        } else {
            (!p.item.save_pairs.is_empty()).then_some("save_pairs")
        };
        if let Some(key) = save_key.filter(|_| !copy) {
            return Err(config::field(
                &format!("items[{}].{key}", p.index),
                SAVE_SHARED,
            ));
        }
        if prefix == Some(PrefixMode::Desktop) {
            rw.extend(
                need.into_iter()
                    .filter(|n| !rw.contains(n))
                    .collect::<Vec<_>>(),
            );
        }
        p.prefix = prefix;
    }
    let names: Vec<Sid> = cfg
        .sandboxes
        .iter()
        .map(|s| s.name.clone())
        .filter(|n| rw.contains(n))
        .collect();
    write::switch_refused(caller, &names)?;
    if !names.is_empty() && !confirm.contains(&Confirm::LibraryRw) {
        return Err(write::question(&[Confirm::LibraryRw], "", &names));
    }
    Ok(())
}

/// The pairs of the candidates whose host folder `picked` names; a host
/// named again is one pick.
fn chosen(
    found: &[SaveCandidate],
    picked: &[String],
) -> std::result::Result<Vec<SavePair>, &'static str> {
    let mut pairs: Vec<SavePair> = Vec::new();
    for host in picked {
        let candidate = found
            .iter()
            .find(|c| c.host.as_deref() == Some(host.as_str()))
            .ok_or(NO_CANDIDATE)?;
        if pairs.iter().any(|p| p.host == *host) {
            continue;
        }
        if pairs.iter().any(|p| p.sandbox == candidate.sandbox) {
            return Err(SAME_FOLDER);
        }
        pairs.push(SavePair {
            host: host.clone(),
            sandbox: candidate.sandbox.clone(),
        });
    }
    Ok(pairs)
}

fn index(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX)
}

/// Each item's row read again: a record source read once per call, a
/// scan reference on its own after the caller's bound, as the bound
/// resolved it.
fn find_all<'a>(
    ctx: &Ctx,
    caller: &Caller,
    items: impl Iterator<Item = (usize, &'a BatchItem)>,
) -> Vec<Pick<'a>> {
    let mut lists: BTreeMap<&'static str, std::result::Result<Vec<Found>, Error>> = BTreeMap::new();
    let mut out = Vec::new();
    for (index, item) in items {
        let mut p = Pick {
            index,
            item,
            found: None,
            prefix: None,
            skip: None,
        };
        match find_one(ctx, caller, item, &mut lists) {
            Ok(Some(found)) => p.found = Some(found),
            Ok(None) => {
                let r = &item.r#ref;
                let shown = r
                    .key
                    .clone()
                    .or_else(|| r.target.clone())
                    .unwrap_or_default();
                p.skip = Some((
                    Code::SourceGone,
                    format!("{shown} is not in {} any more", item.source.as_str()),
                ));
            }
            Err(e) => p.skip = Some((row_code(e.code), e.detail)),
        }
        out.push(p);
    }
    out
}

fn find_one(
    ctx: &Ctx,
    caller: &Caller,
    item: &BatchItem,
    lists: &mut BTreeMap<&'static str, std::result::Result<Vec<Found>, Error>>,
) -> Result<Option<Found>> {
    let src = source(item.source.as_str())?;
    let r = &item.r#ref;
    if src.reads_dirs {
        // The scan reads the paths as checked: the raw text would resolve
        // a `..` after a link and walk a folder the check never judged.
        let checked = |part: &Option<String>| -> Result<Option<String>> {
            let Some(part) = part else {
                return Ok(None);
            };
            let path = host_fs::check_path(ctx, caller, part, "ref")?;
            match path.to_str() {
                Some(text) => Ok(Some(text.to_owned())),
                None => Err(config::field("ref", "must be UTF-8")),
            }
        };
        let r = SourceRef {
            folder: checked(&r.folder)?,
            target: checked(&r.target)?,
            ..r.clone()
        };
        return sources::find(ctx, src.name, &r);
    }
    let list = lists
        .entry(src.name)
        .or_insert_with(|| sources::found_in(ctx, src.name, None));
    let rows = list.as_ref().map_err(Clone::clone)?;
    Ok(rows
        .iter()
        .find(|f| f.row.r#ref.key.is_some() && f.row.r#ref.key == r.key)
        .cloned())
}

/// The code a row is skipped with for error code `code`: no answer is an
/// unreadable source, a failure outside the rules a failed write.
fn row_code(code: Code) -> Code {
    match code {
        Code::NoAnswer => Code::SourceUnreadable,
        Code::Internal => Code::WriteFailed,
        other => other,
    }
}

/// The skip of a failed add: the field errors joined for `invalid`.
fn skip_of(e: Error) -> (Code, String) {
    let fields = e
        .extra
        .get("fields")
        .and_then(Value::as_object)
        .map(|f| {
            f.iter()
                .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|t| !t.is_empty());
    match (e.code, fields) {
        (Code::Invalid, Some(text)) => (Code::Invalid, text),
        (code, _) => (row_code(code), e.detail),
    }
}
