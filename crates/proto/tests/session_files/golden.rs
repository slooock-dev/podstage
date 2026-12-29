//! Every data file the reference recorded under `tests/golden/data_files/`
//! and in the vaults of `tests/golden/saves/`, the manifest's `games.json`
//! and `pairs.json`, the `own-prefix-stamps.json` of `shortcuts/` and the
//! `compat-baseline.vdf` of `provision/` and `vdf_splice/`: parsed into its
//! type, written back, the JSON values equal, and no larger than the
//! type's byte limit. Bytes are compared with the reference's two
//! renderings (`json.dumps(indent=1)` and `json.dumps()`, each with and
//! without a trailing newline); only a carry journal is exempt, its reason
//! is in `Bytes::ValueOnly`. The count per type is fixed: a type whose
//! recordings vanish fails.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::contract::Contract;
use podstage_proto::session_files::{
    BackupsFile, GameAppidsFile, GamesFile, JournalFile, OwnPrefixStampsFile, PlayedFile,
    ProtonBuildFile, ProtonChangeFile, RetiredPairsFile, SnapshotIdentityFile, SwitchFile,
    VaultPairsFile, VaultStateFile,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_json::ser::{Formatter, PrettyFormatter, Serializer};

enum Bytes {
    /// The rewrite equals the recorded bytes in one of the renderings.
    Same,
    /// Only the JSON values are equal, for the reason given.
    ValueOnly(&'static str),
}

/// What a recorded file is.
enum Kind {
    Json {
        ty: &'static str,
        trip: fn(&[u8]) -> Result<Trip, String>,
        bytes: Bytes,
    },
    /// A text file of the contract, with a check of its content.
    Text {
        ty: &'static str,
        check: fn(&str) -> Result<(), String>,
    },
    /// Not a data file of the contract: recorder output, save payload, proc view.
    Other,
}

struct Trip {
    value_equal: bool,
    bytes_equal: bool,
}

/// `json.dumps()` without indent: `", "` and `": "` between items.
struct PythonCompact;

impl Formatter for PythonCompact {
    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }
    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

fn render<T: Serialize, F: Formatter>(t: &T, f: F) -> Vec<u8> {
    let mut out = Vec::new();
    let mut ser = Serializer::with_formatter(&mut out, f);
    t.serialize(&mut ser).unwrap();
    out
}

fn trip<T: Serialize + DeserializeOwned>(raw: &[u8]) -> Result<Trip, String> {
    let recorded: Value = serde_json::from_slice(raw).map_err(|e| format!("no JSON: {e}"))?;
    let typed: T = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    let written = serde_json::to_value(&typed).map_err(|e| e.to_string())?;
    let renderings = [
        render(&typed, PrettyFormatter::with_indent(b" ")),
        render(&typed, PythonCompact),
    ];
    let bytes_equal = renderings.iter().any(|r| {
        raw == r.as_slice()
            || (raw.len() == r.len() + 1 && raw.starts_with(r) && raw.ends_with(b"\n"))
    });
    Ok(Trip {
        value_equal: written == recorded,
        bytes_equal,
    })
}

fn json(ty: &'static str, trip: fn(&[u8]) -> Result<Trip, String>) -> Kind {
    Kind::Json {
        ty,
        trip,
        bytes: Bytes::Same,
    }
}

const CARRY_ORDER: &str = "a carry journal puts sandbox after kind, the other operations before \
                           step; one struct has one order";

fn no_check(_: &str) -> Result<(), String> {
    Ok(())
}

/// `<%Y-%m-%dT%H:%M:%SZ> <phase> <message>` per line.
fn log_lines(text: &str) -> Result<(), String> {
    for line in text.lines() {
        let stamp = line.get(..20).unwrap_or("");
        let ok = stamp.len() == 20
            && stamp.ends_with('Z')
            && stamp.as_bytes()[10] == b'T'
            && line.as_bytes().get(20) == Some(&b' ');
        if !ok {
            return Err(format!("log line {line:?}"));
        }
    }
    Ok(())
}

fn empty(text: &str) -> Result<(), String> {
    if text.is_empty() {
        Ok(())
    } else {
        Err("lock file with content".into())
    }
}

/// A path below the fixture root `/fix`, as `tree/` holds it.
fn classify_tree(inner: &[&str]) -> Option<Kind> {
    let kind = match inner {
        ["data", "saves", _, _, "pairs.json"] => json("VaultPairsFile", trip::<VaultPairsFile>),
        ["data", "saves", _, _, "state.json"] => json("VaultStateFile", trip::<VaultStateFile>),
        ["data", "saves", _, _, "log.txt"] => Kind::Text {
            ty: "VaultLogFile",
            check: log_lines,
        },
        ["data", "saves", _, _, "lock"] => Kind::Text {
            ty: "VaultLockFile",
            check: empty,
        },
        ["data", "saves", _, _, "snapshots", _, f] if f.ends_with(".json") => {
            json("SnapshotIdentityFile", trip::<SnapshotIdentityFile>)
        }
        ["data", "saves", _, _, "snapshots", _, _, _, ..] => Kind::Other,
        ["data", "locks", f] if f.ends_with(".lock") => Kind::Text {
            ty: "LockFile",
            check: empty,
        },
        ["host" | "sandbox" | "sandboxes", ..] | ["proc", ..] => Kind::Other,
        ["sessions", _, ".local", "share", "podstage", "games.json"] => {
            json("GamesFile", trip::<GamesFile>)
        }
        [
            "sessions",
            _,
            ".local",
            "share",
            "podstage",
            "own-prefix-stamps.json",
        ] => json("OwnPrefixStampsFile", trip::<OwnPrefixStampsFile>),
        ["sessions", _, ".cache", "podstage", "compat-baseline.vdf"] => Kind::Text {
            ty: "CompatBaselineFile",
            check: no_check,
        },
        _ => return None,
    };
    Some(kind)
}

/// `rel` is relative to `tests/golden`.
fn classify(rel: &str) -> Option<Kind> {
    let parts: Vec<&str> = rel.split('/').collect();
    if let Some(i) = parts.iter().position(|p| *p == "tree")
        && i + 1 < parts.len()
    {
        return classify_tree(&parts[i + 1..]);
    }
    let name = *parts.last()?;
    let recorder = [
        "case.toml",
        "world.json",
        "result.json",
        "tree.json",
        "steps.json",
        "args.json",
    ];
    if recorder.contains(&name) {
        return Some(Kind::Other);
    }
    if parts.first() != Some(&"data_files") || parts.get(2) != Some(&"expected") {
        return None;
    }
    let kind = match name {
        "backups.json" => json("BackupsFile", trip::<BackupsFile>),
        "switch.json" => json("SwitchFile", trip::<SwitchFile>),
        n if n.len() > 5 && n[..4].bytes().all(|b| b.is_ascii_digit()) && n.ends_with(".json") => {
            Kind::Json {
                ty: "JournalFile",
                trip: trip::<JournalFile>,
                bytes: if n.ends_with("-carry.json") {
                    Bytes::ValueOnly(CARRY_ORDER)
                } else {
                    Bytes::Same
                },
            }
        }
        "game-appids.json" => json("GameAppidsFile", trip::<GameAppidsFile>),
        "own-prefix-stamps.json" => json("OwnPrefixStampsFile", trip::<OwnPrefixStampsFile>),
        "played.json" => json("PlayedFile", trip::<PlayedFile>),
        "proton-build" => json("ProtonBuildFile", trip::<ProtonBuildFile>),
        "proton-change" => json("ProtonChangeFile", trip::<ProtonChangeFile>),
        "pairs.json" => json("VaultPairsFile", trip::<VaultPairsFile>),
        "pairs.json.retired" => json("RetiredPairsFile", trip::<RetiredPairsFile>),
        "state.json" => json("VaultStateFile", trip::<VaultStateFile>),
        "compat-baseline.vdf" => Kind::Text {
            ty: "CompatBaselineFile",
            check: no_check,
        },
        _ => return None,
    };
    Some(kind)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[derive(Default)]
struct Tally {
    files: usize,
    bytes_equal: usize,
    /// Why bytes may differ, for the types that may.
    why: &'static str,
}

/// Recorded files per type; a change here is a change of the recordings.
const COUNTS: [(&str, usize); 17] = [
    ("BackupsFile", 6),
    ("CompatBaselineFile", 12),
    ("GameAppidsFile", 3),
    ("GamesFile", 1),
    ("JournalFile", 1),
    ("LockFile", 8),
    ("OwnPrefixStampsFile", 4),
    ("PlayedFile", 1),
    ("ProtonBuildFile", 2),
    ("ProtonChangeFile", 1),
    ("RetiredPairsFile", 1),
    ("SnapshotIdentityFile", 77),
    ("SwitchFile", 44),
    ("VaultLockFile", 90),
    ("VaultLogFile", 90),
    ("VaultPairsFile", 104),
    ("VaultStateFile", 93),
];

/// The deepest nesting of `{` blocks in a text VDF, quoted text skipped.
fn depth(text: &str) -> u64 {
    let (mut at, mut max, mut quoted, mut escaped) = (0u64, 0u64, false, false);
    for ch in text.chars() {
        match (quoted, escaped, ch) {
            (true, false, '\\') => escaped = true,
            (true, true, _) => escaped = false,
            (_, _, '"') => quoted = !quoted,
            (false, _, '{') => {
                at += 1;
                max = max.max(at);
            }
            (false, _, '}') => at = at.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// The files below `dir` whose path ends with one of `ends`.
fn picked(dir: &Path, ends: &[&str]) -> Vec<PathBuf> {
    let mut all = Vec::new();
    walk(dir, &mut all);
    all.retain(|p| {
        let s = p.to_string_lossy();
        s.contains("/tree/") && ends.iter().any(|e| s.ends_with(e))
    });
    all
}

pub fn run(c: &Contract) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden");
    let mut files = Vec::new();
    walk(&root.join("data_files"), &mut files);
    walk(&root.join("saves"), &mut files);
    let manifest = picked(&root.join("manifest"), &["/games.json", "/pairs.json"]);
    files.extend(
        manifest
            .into_iter()
            .filter(|p| p.to_string_lossy().contains("/expected/")),
    );
    files.extend(picked(
        &root.join("shortcuts"),
        &["/own-prefix-stamps.json"],
    ));
    for area in ["provision", "vdf_splice"] {
        files.extend(picked(&root.join(area), &["/compat-baseline.vdf"]));
    }

    let mut tally: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut failures = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let raw = std::fs::read(path).unwrap();
        let kind = classify(&rel);
        let ty = match &kind {
            Some(Kind::Json { ty, .. } | Kind::Text { ty, .. }) => Some(*ty),
            _ => None,
        };
        if let Some(ty) = ty {
            match c.limits.get(&format!("{ty}.bytes")) {
                Some(max) if raw.len() as u64 > *max => {
                    failures.push(format!("{rel} ({ty}): {} bytes over {max}", raw.len()))
                }
                Some(_) => {}
                None if ty.ends_with("LockFile") => {}
                None => failures.push(format!("{rel} ({ty}): no byte limit")),
            }
            if let Some(max) = c.limits.get(&format!("{ty}.depth")) {
                let depth = depth(&String::from_utf8_lossy(&raw));
                if depth > *max {
                    failures.push(format!("{rel} ({ty}): nesting {depth} over {max}"));
                }
            }
        }
        match kind {
            None => failures.push(format!("{rel}: a recorded file without a type")),
            Some(Kind::Other) => {}
            Some(Kind::Text { ty, check }) => {
                let text = String::from_utf8_lossy(&raw);
                if let Err(e) = check(&text) {
                    failures.push(format!("{rel} ({ty}): {e}"));
                }
                tally.entry(ty).or_default().files += 1;
            }
            Some(Kind::Json { ty, trip, bytes }) => {
                let t = tally.entry(ty).or_default();
                t.files += 1;
                match trip(&raw) {
                    Err(e) => failures.push(format!("{rel} ({ty}): {e}")),
                    Ok(r) if !r.value_equal => {
                        failures.push(format!("{rel} ({ty}): value changed"))
                    }
                    Ok(r) => {
                        t.bytes_equal += usize::from(r.bytes_equal);
                        match bytes {
                            Bytes::Same if !r.bytes_equal => {
                                failures.push(format!("{rel} ({ty}): bytes changed"));
                            }
                            Bytes::Same => {}
                            Bytes::ValueOnly(why) => t.why = why,
                        }
                    }
                }
            }
        }
    }
    for (ty, t) in &tally {
        eprintln!(
            "{ty}: {} files, {} byte for byte {}",
            t.files, t.bytes_equal, t.why
        );
    }
    let got: Vec<(&str, usize)> = tally.iter().map(|(ty, t)| (*ty, t.files)).collect();
    if got != COUNTS {
        failures.push(format!("recordings per type {got:?}, expected {COUNTS:?}"));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
