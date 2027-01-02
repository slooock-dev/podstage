//! What the launcher reads about games: `games.json`, `played.json`, the
//! art copies, locks, save state, a held launch and the autostart mark.
//!
//! The host writes `games.json` with the build the service runs; this
//! program is the image's, which can be older or newer. So the list is read
//! leniently: unknown keys and a missing one are no error, a record without
//! a usable id is skipped.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use podstage_core::fsx::beneath;
use podstage_core::saves::status::vault_view;
use podstage_proto::GameId;
use podstage_proto::api::VaultStatus;
use podstage_proto::session_files::limits::{
    AUTOSTART_FILE_BYTES, GAMES_FILE_BYTES, LAUNCH_FILE_BYTES, PLAYED_FILE_BYTES,
    REFUSED_FILE_BYTES, SAVES_ELSEWHERE_FILE_BYTES, SAVES_ELSEWHERE_FILE_ITEMS,
};
use podstage_proto::session_files::paths::{
    AUTOSTART, GAMES, LAUNCH, PLAYED, REFUSED, SAVES_ELSEWHERE, VAULT_PAIRS,
};
use podstage_proto::session_files::{RefusedFile, SavesElsewhereFile};
use podstage_sdlui::tr;
use serde_json::Value;

/// The folder of the games list; stubs and art are below it.
const DATA: &str = ".local/share/podstage";

/// One game of the list.
#[derive(Debug, Clone)]
pub struct Game {
    pub id: GameId,
    pub name: String,
    pub kind: String,
    pub prefix_kind: String,
    /// The Proton's name, `""` for none.
    pub runs_with: String,
    pub stub: PathBuf,
    pub lock: String,
    pub vault: String,
    /// Slot to art copy, relative to the data folder.
    pub art: BTreeMap<String, PathBuf>,
    pub startable: bool,
    /// The host's English line, shown for a code this program does not know
    /// and for a game the start left out.
    pub reason: String,
    pub reason_code: String,
    pub reason_args: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    pub sandbox: String,
    /// The session's stamp, 0 without one.
    pub started: u64,
    pub language: String,
    pub guide_hold_ms: u64,
    pub autostart: String,
    pub games: Vec<Game>,
}

impl Library {
    pub fn game(&self, id: &GameId) -> Option<&Game> {
        self.games.iter().find(|g| &g.id == id)
    }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn map(v: &Value, key: &str) -> BTreeMap<String, String> {
    v.get(key)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect()
}

const NEEDS_BIG_PICTURE: &str = "needs_big_picture";

fn game(rec: &Value, data: &Path) -> Option<Game> {
    let id = GameId::parse(&text(rec, "id")).ok()?;
    let flag = |key: &str| rec.get(key).and_then(Value::as_bool).unwrap_or(true);
    let (mut startable, mut reason) = (flag("startable"), text(rec, "reason"));
    let mut reason_code = text(rec, "reason_code");
    let mut reason_args = map(rec, "reason_args");
    if startable && !flag("startable_nosteam") {
        // Big Picture runs it; the record's own reason (a missing Proton,
        // bad arguments) says why the launcher cannot.
        startable = false;
        if reason_code == NEEDS_BIG_PICTURE || (reason_code.is_empty() && reason.is_empty()) {
            reason = String::new();
            reason_args.clear();
            reason_code = NEEDS_BIG_PICTURE.to_owned();
        }
    }
    let name = text(rec, "name");
    Some(Game {
        name: if name.is_empty() {
            id.as_str().to_owned()
        } else {
            name
        },
        kind: text(rec, "kind"),
        prefix_kind: text(rec, "prefix_kind"),
        runs_with: text(rec, "proton_name"),
        stub: data.join("launchers").join(format!("{id}.sh")),
        lock: text(rec, "lock"),
        vault: text(rec, "vault"),
        art: map(rec, "art")
            .into_iter()
            .map(|(k, v)| (k, PathBuf::from(v)))
            .collect(),
        startable,
        reason,
        reason_code,
        reason_args,
        id,
    })
}

fn read_json(home: &Path, rel: &str, limit: u64) -> Option<Value> {
    let bytes = beneath::read(home, Path::new(rel), limit).ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// The library of `home`. A missing or unreadable list is an empty library,
/// so the menu still shows.
pub fn load(home: &Path) -> Library {
    let Some(doc) = read_json(home, GAMES, GAMES_FILE_BYTES) else {
        return Library::default();
    };
    let data = home.join(DATA);
    let number = |key: &str| doc.get(key).and_then(Value::as_u64);
    Library {
        sandbox: text(&doc, "sandbox"),
        started: number("started").unwrap_or(0),
        language: text(&doc, "language"),
        guide_hold_ms: number("guide_hold_ms").unwrap_or(2000),
        autostart: text(&doc, "autostart"),
        games: doc
            .get("games")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| game(r, &data))
            .collect(),
    }
}

/// Every game, by name without case.
pub fn all_games(lib: &Library) -> Vec<&Game> {
    let mut out: Vec<&Game> = lib.games.iter().collect();
    out.sort_by_cached_key(|g| (g.name.to_lowercase(), g.id.clone()));
    out
}

/// `played.json`: game id to the UTC ISO time of its last end.
pub fn read_played(home: &Path) -> BTreeMap<String, String> {
    read_json(home, PLAYED, PLAYED_FILE_BYTES)
        .and_then(|doc| {
            Some(
                doc.as_object()?
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

/// How many games "Recently played" shows.
pub const RECENT: usize = 6;

/// The last ended games of the library, newest first. The stamps are UTC
/// ISO text of one format, so they sort as text.
pub fn recent<'a>(lib: &'a Library, played: &BTreeMap<String, String>) -> Vec<&'a Game> {
    let mut out: Vec<(&String, &Game)> = lib
        .games
        .iter()
        .filter_map(|g| Some((played.get(g.id.as_str())?, g)))
        .collect();
    out.sort_by(|a, b| b.0.cmp(a.0));
    out.into_iter().take(RECENT).map(|(_, g)| g).collect()
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` start of `stamp`.
pub(crate) fn day_of(stamp: &str) -> Option<i64> {
    let mut parts = stamp.get(..10)?.split('-').map(|p| p.parse::<i64>());
    let (y, m, d) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    // Days from civil date, Howard Hinnant's algorithm.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// "played today" and so on; `""` when the stamp does not parse. The
/// session has no time zone, so days are UTC days.
pub fn played_text(lang: &str, stamp: &str, now: SystemTime) -> String {
    let today = now
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64);
    let (Some(day), Ok(today)) = (day_of(stamp), today) else {
        return String::new();
    };
    match today - day {
        ..=0 => tr(lang, "played today", &[]),
        1 => tr(lang, "played yesterday", &[]),
        n @ 2..30 => tr(lang, "played {n} days ago", &[("n", &n.to_string())]),
        _ => tr(
            lang,
            "played on {date}",
            &[("date", stamp.get(..10).unwrap_or(stamp))],
        ),
    }
}

/// Why `g` cannot start: a known code translated, else the host's line, in
/// `lang` when the catalog has it.
pub fn reason_text(lang: &str, g: &Game) -> String {
    match (g.reason_code.as_str(), g.reason_args.get("tool")) {
        (NEEDS_BIG_PICTURE, _) => tr(lang, "needs Big Picture", &[]),
        ("proton_missing", Some(tool)) => tr(
            lang,
            "Proton {tool} is not installed on the host",
            &[("tool", tool)],
        ),
        ("bad_args", _) => tr(lang, "arguments do not parse", &[]),
        _ => tr(lang, &g.reason, &[]),
    }
}

/// The art of the first `slots` that names a copy.
pub fn art_of<'a>(g: &'a Game, slots: &[&str]) -> Option<&'a Path> {
    slots
        .iter()
        .find_map(|s| g.art.get(*s))
        .map(PathBuf::as_path)
}

pub const TILE_ART: &[&str] = &["grid", "wide"];
pub const HERO_ART: &[&str] = &["hero", "wide", "grid"];

/// The bytes of an art copy, read below the data folder with no link
/// followed.
pub fn art_bytes(home: &Path, rel: &Path) -> Option<Vec<u8>> {
    const LIMIT: u64 = 16 << 20;
    beneath::read(&home.join(DATA), rel, LIMIT).ok()?
}

/// Whether `g`'s prefix lock is held. The file is opened read-only and
/// never created (a created file would be a lock no runner knows), probed
/// without waiting. A file that exists but cannot be opened or probed
/// counts as held. A game this launcher runs holds its own lock too.
pub fn lock_held(g: &Game) -> bool {
    if g.lock.is_empty() {
        return false;
    }
    // No link followed, and a fifo there does not hold the thread.
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&g.lock)
    {
        Ok(file) => file,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return true;
    }
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock | TryLockError::Error(_)) => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Save {
    /// The game syncs no saves.
    None,
    /// It does, but not in this session, or the vault does not read.
    Off,
    Conflict,
    InSync,
    /// Another session syncs them, or this one runs without save sync.
    Elsewhere,
}

/// The save state of `g`, from its vault (mounted at the host's path).
pub fn save_state(g: &Game) -> Save {
    if g.vault.is_empty() {
        return Save::None;
    }
    let dir = Path::new(&g.vault);
    if !dir.join(VAULT_PAIRS).is_file() {
        return Save::Off;
    }
    let view = vault_view(Some(dir));
    match view.status {
        VaultStatus::Conflict => Save::Conflict,
        _ if !view.problems.is_empty() => Save::Off,
        _ => Save::InSync,
    }
}

/// How long a refusal counts, as the service shows it.
const REFUSED_S: u64 = 60;

/// The games whose saves do not sync in this session (`started`), as the
/// runner records them and the service reads them: started without save
/// sync, or just refused because the game runs elsewhere. Neither record
/// names the other sandbox.
pub fn unsynced(home: &Path, started: u64) -> BTreeSet<GameId> {
    let mut out = BTreeSet::new();
    let record = |rel, limit| beneath::read(home, Path::new(rel), limit).ok().flatten();
    let file = record(SAVES_ELSEWHERE, SAVES_ELSEWHERE_FILE_BYTES)
        .and_then(|b| serde_json::from_slice::<SavesElsewhereFile>(&b).ok())
        .unwrap_or_default();
    if file.len() as u64 <= SAVES_ELSEWHERE_FILE_ITEMS {
        out.extend(
            file.into_iter()
                .filter(|(_, r)| r.started == started)
                .map(|(id, _)| id),
        );
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let refused = record(REFUSED, REFUSED_FILE_BYTES)
        .and_then(|b| serde_json::from_slice::<RefusedFile>(&b).ok());
    if let Some(r) = refused
        && r.since >= started
        && now.saturating_sub(r.since) < REFUSED_S
    {
        out.insert(r.game);
    }
    out
}

/// `""` for a game without saves.
pub fn save_text(lang: &str, state: Save, game: &str) -> String {
    match state {
        Save::None => String::new(),
        Save::InSync => tr(lang, "saves in sync", &[]),
        Save::Conflict => tr(lang, "save conflict", &[]),
        Save::Off => tr(lang, "save sync off", &[]),
        Save::Elsewhere => tr(
            lang,
            "Saves of {game} are not synced: they are in use.",
            &[("game", game)],
        ),
    }
}

/// Whether Steam holds a game launch in this session: the launch helper's
/// `launch.json` in the share dir's app folder `share`, of this session (`since` not before its
/// stamp). A second start beside the held one would run the game twice.
pub fn launch_held(share: &Path, started: u64) -> bool {
    let Some(doc) = read_json(share, LAUNCH, LAUNCH_FILE_BYTES) else {
        return false;
    };
    let app = text(&doc, "app");
    !app.is_empty()
        && app.bytes().all(|b| b.is_ascii_digit())
        && text(&doc, "state") == "interstitial"
        && doc
            .get("since")
            .and_then(Value::as_u64)
            .is_some_and(|since| since >= started)
}

/// The autostart game the first time this is asked in a session. The mark
/// is written before the answer: a launcher that crashes while starting the
/// game does not start it again, and a mark that cannot be written starts
/// nothing.
pub fn autostart_due(lib: &Library, home: &Path) -> Option<GameId> {
    if lib.autostart.is_empty() || lib.started == 0 {
        return None;
    }
    let stamp = lib.started.to_string();
    let rel = Path::new(AUTOSTART);
    match beneath::read(home, rel, AUTOSTART_FILE_BYTES) {
        Ok(Some(mark)) if mark.trim_ascii() == stamp.as_bytes() => return None,
        // A mark that cannot be read is another session's.
        Ok(_) | Err(_) => {}
    }
    beneath::write(home, rel, 0o644, stamp.as_bytes()).ok()?;
    let id = GameId::parse(&lib.autostart).ok()?;
    lib.game(&id).map(|g| g.id.clone())
}
