//! One record of a source and its mapping to a [`SourceRow`]. The readers
//! build [`Cand`]s; [`Cand::into_row`] decides the choices, the default
//! prefix and whether the entry passes the entry rules.

use std::collections::BTreeMap;
use std::path::Path;

use podstage_proto::GameId;
use podstage_proto::api::{
    GameKind, GameNew, GameSource, Note, PrefixMode, SourceRef, SourceRow, StartKind,
};

use crate::config::{self, RawGame};

use super::{Lead, english, joined, note, plain};

/// Reasons shared by the readers (catalog keys of the surfaces).
pub(crate) const NOT_FOUND: &str = crate::tr_key!("not found on disk");
pub(crate) const WINE_NOTE: &str = crate::tr_key!("Runs with UMU-Proton in the stream");
pub(crate) const NO_CONFIG: &str = crate::tr_key!("config not readable");
/// `{problem}` is the first entry rule the row breaks, as `key message`.
pub(crate) const CANNOT_READ: &str = crate::tr_key!("could not be read");
const ENTRY_REFUSED: &str = crate::tr_key!("not a valid game entry: {problem}");
/// The note of a row that copies the desktop's prefix; a front end that
/// tells a copy from an empty shared prefix matches this key.
pub const COPIED: &str = crate::tr_key!("copied");
const UNTOUCHED: &str = crate::tr_key!("the desktop's prefix stays untouched");

/// One record of a source before it is a row.
pub(crate) struct Cand {
    /// The record's key (`heroic:gog:<app>`, `lutris:<id>`); empty for the
    /// scan, which keeps no records.
    pub key: String,
    /// The scan's reference: folder and start file (home-relative).
    pub place: Option<(String, String)>,
    pub name: String,
    pub kind: config::GameKind,
    pub target: String,
    pub args: String,
    pub workdir: String,
    pub env: BTreeMap<String, String>,
    pub compat_tool: String,
    /// The prefix the desktop program runs the game in.
    pub desktop_prefix: Option<String>,
    pub mounts: Vec<String>,
    pub art: BTreeMap<String, String>,
    /// The pattern of a desktop process that runs the game; empty for none.
    pub host_lock: String,
    pub own_files: Vec<String>,
    /// The desktop Steam shortcut the row stands for; 0 for none.
    pub desktop_appid: u32,
    /// The start file below its game folder and its kind, in a scan's list.
    pub start: Option<(String, StartKind)>,
    /// The links its start depends on that leave the game folder.
    pub leads: Vec<Lead>,
    /// The row with each start file it offers, its own among them; empty
    /// with only one.
    pub starts: Vec<Cand>,
    /// The source the row is a record of when another source lists it
    /// (the scan's desktop shortcut rows); None: the listing source.
    pub source: Option<GameSource>,
    pub runs_with: String,
    pub notes: Vec<Note>,
    /// Why it cannot be added; None when it can.
    pub blocked: Option<Note>,
    /// The desktop runs the prefix with a Wine build, not a Proton.
    pub wine_runner: bool,
    pub pick: bool,
}

impl Cand {
    pub(crate) fn new(key: &str, name: &str, kind: config::GameKind) -> Cand {
        Cand {
            key: key.to_owned(),
            place: None,
            name: config::trim_space(name).to_owned(),
            kind,
            target: String::new(),
            args: String::new(),
            workdir: String::new(),
            env: BTreeMap::new(),
            compat_tool: String::new(),
            desktop_prefix: None,
            mounts: Vec::new(),
            art: BTreeMap::new(),
            host_lock: String::new(),
            own_files: Vec::new(),
            desktop_appid: 0,
            start: None,
            leads: Vec::new(),
            starts: Vec::new(),
            source: None,
            runs_with: String::new(),
            notes: Vec::new(),
            blocked: None,
            wine_runner: false,
            pick: true,
        }
    }

    pub(crate) fn blocked(mut self, reason: &'static str) -> Cand {
        self.blocked = Some(plain(reason));
        self
    }

    /// The offered prefixes: see the module text of `sources`.
    fn choices(&self) -> Vec<PrefixMode> {
        if self.blocked.is_some() || self.kind == config::GameKind::Native {
            Vec::new()
        } else if self.desktop_prefix.is_none()
            || (self.wine_runner && !super::WINE_RUNNER_IN_PLACE)
        {
            vec![PrefixMode::Shared]
        } else {
            vec![PrefixMode::Desktop, PrefixMode::Shared]
        }
    }

    /// The `compat_tool` the entry carries for `mode`: a Windows proton
    /// row that defaults to `shared` carries its pin (the entry rules
    /// require a pinned tool there, and the add pins the same one).
    fn tool_for(&self, mode: PrefixMode) -> String {
        if self.kind == config::GameKind::Proton
            && mode == PrefixMode::Shared
            && self.compat_tool.is_empty()
        {
            self.runs_with.clone()
        } else {
            self.compat_tool.clone()
        }
    }

    /// The raw entry as it would be stored in `mode`.
    fn raw(&self, mode: PrefixMode, source: GameSource) -> Option<RawGame> {
        let stored = match mode {
            PrefixMode::None => config::PrefixMode::None,
            PrefixMode::Desktop => config::PrefixMode::Desktop,
            PrefixMode::Parallel => config::PrefixMode::Parallel,
            PrefixMode::Shared => config::PrefixMode::Shared,
            PrefixMode::Other(_) => return None,
        };
        Some(RawGame {
            id: GameId::parse("example").ok()?,
            name: self.name.clone(),
            kind: self.kind,
            target: self.target.clone(),
            args: self.args.clone(),
            workdir: self.workdir.clone(),
            env: self.env.clone(),
            compat_tool: self.tool_for(mode),
            prefix_mode: stored,
            prefix_path: self
                .desktop_prefix
                .clone()
                .filter(|_| mode == PrefixMode::Desktop)
                .unwrap_or_default(),
            prefix_base: config::PrefixBase::default(),
            mounts: self.mounts.clone(),
            art: config::Art::default(),
            host_lock: self.host_lock.clone(),
            saves: Vec::new(),
            own_files: self.own_files.clone(),
            desktop_appid: self.desktop_appid,
            source: source.as_str().to_owned(),
            source_ref: self.key.clone(),
            proton_drift_ok: false,
            save_sync: true,
        })
    }

    /// The first entry rule this row breaks, as `key message`; `None` for
    /// a row the rules accept with its default prefix and, where offered,
    /// as `desktop`.
    fn problem(&self, source: GameSource, default: Option<PrefixMode>) -> Option<String> {
        let mut modes = vec![default.unwrap_or(PrefixMode::None)];
        if self.choices().contains(&PrefixMode::Desktop) && default != Some(PrefixMode::Desktop) {
            modes.push(PrefixMode::Desktop);
        }
        for mode in modes {
            let Some(raw) = self.raw(mode, source) else {
                return Some("id is not valid".into());
            };
            if let Some((key, message)) = raw.problems().into_iter().next() {
                return Some(format!("{key} {message}"));
            }
        }
        None
    }

    pub(crate) fn into_row(mut self, source: GameSource) -> SourceRow {
        let first = self.choices();
        let default = default_prefix(&self, &first);
        // A prefix that is there and cannot be looked at is not "never ran
        // on the desktop": offered so, the game starts on an empty prefix.
        if self.desktop_prefix.as_deref().is_some_and(unseen) {
            self.blocked = Some(plain(CANNOT_READ));
        }
        if self.blocked.is_none()
            && let Some(problem) = self.problem(source, default)
        {
            self.blocked = Some(note(ENTRY_REFUSED, &[("problem", &problem)]));
        }
        let choices = self.choices();
        let prefix = default_prefix(&self, &choices);
        let copied = self.desktop_prefix.is_some() && choices == [PrefixMode::Shared];
        let mut notes = std::mem::take(&mut self.notes);
        if copied {
            notes.extend([plain(COPIED), plain(UNTOUCHED)]);
        }
        let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let kind = match self.kind {
            config::GameKind::Proton => GameKind::Proton,
            config::GameKind::Native => GameKind::Native,
            config::GameKind::Umu => GameKind::Umu,
        };
        let entry_mode = match self.kind {
            config::GameKind::Native => Some(PrefixMode::None),
            _ => prefix,
        };
        let entry = GameNew {
            id: None,
            name: self.name.clone(),
            target: self.target.clone(),
            kind: Some(kind),
            args: some(&self.args),
            workdir: some(&self.workdir),
            env: (!self.env.is_empty()).then(|| self.env.clone()),
            compat_tool: some(&self.tool_for(prefix.unwrap_or(PrefixMode::None))),
            prefix_mode: entry_mode,
            prefix_path: self
                .desktop_prefix
                .clone()
                .filter(|_| prefix == Some(PrefixMode::Desktop)),
            mounts: (!self.mounts.is_empty()).then(|| self.mounts.clone()),
            art: (!self.art.is_empty()).then(|| self.art.clone()),
            host_lock: some(&self.host_lock),
            saves: None,
            own_files: (!self.own_files.is_empty()).then(|| self.own_files.clone()),
            desktop_appid: (self.desktop_appid != 0).then_some(self.desktop_appid),
            source: Some(source),
            source_ref: some(&self.key),
            proton_drift_ok: None,
            save_sync: None,
            appears_in: None,
            adopt_data: false,
            confirm: None,
        };
        let r#ref = match &self.place {
            Some((folder, target)) => SourceRef {
                key: None,
                folder: Some(folder.clone()),
                target: Some(target.clone()),
            },
            None => SourceRef {
                key: Some(self.key.clone()),
                folder: None,
                target: None,
            },
        };
        let (start_file, start_kind) = self.start.unzip();
        SourceRow {
            r#ref,
            source,
            name: self.name,
            kind,
            runs_with: self.runs_with,
            prefix_choices: choices,
            prefix,
            note: joined(&notes),
            notes,
            sandboxes_note: Vec::new(),
            duplicate: String::new(),
            blocked: self.blocked.as_ref().map(english).unwrap_or_default(),
            blocked_note: self.blocked.clone(),
            save_hint: None,
            save_candidates: Vec::new(),
            entry,
            default_pick: self.pick && self.blocked.is_none(),
            start_file,
            start_kind,
            warnings: Vec::new(),
            start_choices: Vec::new(),
        }
    }
}

/// Whether prefix folder `path`, or its `pfx` or `drive_c`, cannot be
/// looked at.
fn unseen(path: &str) -> bool {
    let folder = Path::new(path);
    ["", "pfx", "drive_c"]
        .iter()
        .any(|sub| super::dir_at(&folder.join(sub)).is_err())
}

/// `shared` without a Wine prefix to use in place, else `desktop` when the
/// prefix folder holds `pfx/` or `drive_c`; `None` without a choice.
fn default_prefix(c: &Cand, choices: &[PrefixMode]) -> Option<PrefixMode> {
    if choices.is_empty() {
        return None;
    }
    if !choices.contains(&PrefixMode::Desktop) {
        return Some(PrefixMode::Shared);
    }
    let folder = Path::new(c.desktop_prefix.as_deref()?);
    if folder.join("pfx").is_dir() || folder.join("drive_c").is_dir() {
        Some(PrefixMode::Desktop)
    } else {
        Some(PrefixMode::Shared)
    }
}
