//! `contracts/session-files-v1.json` against `podstage_proto::session_files`:
//! every object through a full and a minimal sample, the facts each file
//! object states, the paths, the rewrite rule for unknown keys at every
//! level, and every data file the reference recorded.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use podstage_proto::contract::Contract;
use podstage_proto::ids::Sid;
use podstage_proto::session_files::{SessionFile, paths};
use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};

#[path = "session_files/common.rs"]
mod common;
#[path = "session_files/golden.rs"]
mod golden;
#[path = "session_files/samples.rs"]
mod samples;
#[path = "session_files/samples_kept.rs"]
mod samples_kept;

use common::{
    CONTRACT, HOST_CONTRACT, LABELS, MORE_LABELS, Sample, contract, files, inner, is_file, label,
    shape,
};

fn all_samples() -> Vec<Sample> {
    let mut out = samples::all();
    out.extend(samples_kept::all());
    out
}

#[test]
fn test_session_file_objects_match_the_contract() {
    let c = contract();
    let samples = all_samples();
    let mut names: Vec<&str> = samples.iter().map(|s| s.name).collect();
    names.sort_unstable();
    let with_fields: Vec<&str> = c
        .objects
        .iter()
        .filter(|(_, o)| !o.fields.is_empty())
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(names, with_fields, "one sample per object with fields");
    let mut failures = Vec::new();
    for s in &samples {
        if let Err(e) = podstage_proto::contract::check_object(&c, s.name, &s.full, &s.minimal) {
            failures.push(e);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_every_file_object_states_where_who_and_how_it_is_read() {
    let c = contract();
    let files = files(&c);
    assert!(files.len() >= 32, "{} file objects", files.len());
    for (name, o) in &c.objects {
        assert_eq!(
            name.ends_with("File"),
            is_file(o.note.as_deref()),
            "{name}: a file object is named *File and its note starts with Path:"
        );
    }
    for (name, o) in files {
        let note = o.note.as_deref().unwrap();
        assert!(
            o.emitter.as_deref().is_some_and(|e| !e.is_empty()),
            "{name}: no writer"
        );
        assert!(!o.readers.is_empty(), "{name}: no reader");
        let mut at = 0;
        for l in LABELS {
            let pos = note[at..].find(l).map(|p| p + at);
            let pos = pos.unwrap_or_else(|| panic!("{name}: {l} missing or out of order"));
            assert!(!label(note, l).unwrap().is_empty(), "{name}: {l} is empty");
            at = pos + l.len();
        }
        for l in MORE_LABELS {
            if let Some(pos) = note.find(l) {
                assert!(pos >= at, "{name}: {l} out of order");
                at = pos + l.len();
            }
        }
        assert!(
            label(note, "Path:").unwrap().starts_with('`'),
            "{name}: path in backticks"
        );
        let atomic = label(note, "Atomic:").unwrap();
        assert!(
            atomic.starts_with("yes") || atomic.starts_with("no"),
            "{name}: Atomic: {atomic}"
        );
        match shape(note) {
            "object" => assert!(!o.fields.is_empty(), "{name}: shape object without fields"),
            "text" | "socket" => {
                assert!(o.fields.is_empty(), "{name}");
                assert!(
                    note.contains("Format:"),
                    "{name}: a text file states its format"
                );
            }
            ty => {
                assert!(o.fields.is_empty(), "{name}: names {ty} and has fields");
                let inner = inner(ty);
                let known = c.objects.get(inner).is_some_and(|o| !o.fields.is_empty())
                    || ["string", "integer"].contains(&inner);
                assert!(known, "{name}: Shape {ty} names no object with fields");
            }
        }
    }
}

/// Field names that hold a point in time: their object's note names each
/// after `Time:` as `name (unit, clock)`.
const TIME_FIELDS: &[&str] = &[
    "since",
    "at",
    "started",
    "ts",
    "stamp",
    "synced_at",
    "last_sync",
    "measured",
    "failed_at",
    "host_mtime",
    "sandbox_mtime",
    "pid_start",
    "start",
];

#[test]
fn test_time_fields_state_unit_and_clock() {
    for (file, text) in [("session-files", CONTRACT), ("host", HOST_CONTRACT)] {
        let c = Contract::load(text).unwrap();
        for (name, o) in &c.objects {
            let times: Vec<&String> = o
                .fields
                .keys()
                .filter(|f| TIME_FIELDS.contains(&f.as_str()))
                .collect();
            if times.is_empty() {
                continue;
            }
            let note = o.note.as_deref().unwrap_or("");
            let time = note.find("Time:").map(|p| &note[p..]);
            let time = time.unwrap_or_else(|| panic!("{file} {name}: no Time: in the note"));
            for f in times {
                assert!(
                    time.contains(&format!("{f} (")),
                    "{file} {name}: Time: does not name {f}"
                );
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Seg {
    Key(String),
    Index(usize),
}

/// The paths of every object with fields in `v`, read as contract type
/// `ty`: the levels an unknown key can be put at.
fn levels(c: &Contract, ty: &str, v: &Value, at: &mut Vec<Seg>, out: &mut Vec<Vec<Seg>>) {
    if let Some(t) = ty.strip_prefix("array<").and_then(|t| t.strip_suffix('>')) {
        for (i, x) in v.as_array().into_iter().flatten().enumerate() {
            at.push(Seg::Index(i));
            levels(c, t, x, at, out);
            at.pop();
        }
        return;
    }
    if let Some(t) = ty.strip_prefix("map<").and_then(|t| t.strip_suffix('>')) {
        for (k, x) in v.as_object().into_iter().flatten() {
            at.push(Seg::Key(k.clone()));
            levels(c, t, x, at, out);
            at.pop();
        }
        return;
    }
    let (Some(o), Some(m)) = (c.objects.get(ty), v.as_object()) else {
        return;
    };
    if o.fields.is_empty() {
        return;
    }
    out.push(at.clone());
    for (f, fty) in &o.fields {
        if let Some(x) = m.get(f) {
            at.push(Seg::Key(f.clone()));
            levels(c, fty, x, at, out);
            at.pop();
        }
    }
}

fn get<'a>(v: &'a Value, path: &[Seg]) -> Option<&'a Value> {
    path.iter().try_fold(v, |v, s| match s {
        Seg::Key(k) => v.get(k),
        Seg::Index(i) => v.get(i),
    })
}

fn get_mut<'a>(v: &'a mut Value, path: &[Seg]) -> &'a mut Value {
    path.iter().fold(v, |v, s| match s {
        Seg::Key(k) => v.get_mut(k).unwrap(),
        Seg::Index(i) => v.get_mut(i).unwrap(),
    })
}

#[test]
fn test_unknown_keys_at_every_level_follow_the_contract() {
    let c = contract();
    let samples = all_samples();
    let mut checked = 0;
    for (name, o) in files(&c) {
        let note = o.note.as_deref().unwrap();
        let ty = match shape(note) {
            "text" | "socket" => continue,
            "object" => name.as_str(),
            t => inner(t),
        };
        if ["string", "integer"].contains(&ty) {
            continue;
        }
        let s = samples.iter().find(|s| s.name == ty).unwrap();
        let says = label(note, "Unknown keys:").unwrap();
        let mut found = Vec::new();
        levels(&c, ty, &s.full, &mut Vec::new(), &mut found);
        assert!(!found.is_empty(), "{name}: no level");
        for path in found {
            // A key of game-appids.json is a game id; its value an appid.
            let unknown = if name == "GameAppidsFile" && path.is_empty() {
                json!(7)
            } else {
                json!({"x": [1]})
            };
            let mut v = s.full.clone();
            get_mut(&mut v, &path)
                .as_object_mut()
                .unwrap()
                .insert("zz_unknown".into(), unknown.clone());
            let read = (s.rewrite)(&v);
            checked += 1;
            if says.starts_with("refused") {
                assert!(read.is_err(), "{name} {path:?}: an unknown key reads");
                continue;
            }
            let back = read.unwrap_or_else(|e| panic!("{name} {path:?}: refused: {e}"));
            let kept = get(&back, &path).and_then(|o| o.get("zz_unknown")) == Some(&unknown);
            assert_eq!(
                kept,
                says.contains("kept"),
                "{name} {path:?}: rewrite keeps unknown keys: {kept}, note: {says}"
            );
        }
    }
    // Every object level of the file samples: 3 SessionFile, 2 StreamFile,
    // 2 StatsFile, 3 GamesFile, 5 VaultStateFile, 2 SwitchFile, 2
    // JournalFile, 1 for each of the other 17 JSON files.
    assert_eq!(checked, 36, "levels");
}

#[test]
fn test_file_paths_equal_the_rust_names() {
    use paths::*;
    let vault = "<vault>";
    let game = format!("DATA_DIR/{GAMES_DIR}/<game>");
    let want: BTreeMap<&str, String> = BTreeMap::from([
        ("SessionFile", format!("share_dir/{SESSION}")),
        ("StreamFile", format!("share_dir/{STREAM}")),
        ("StatsFile", format!("share_dir/{STATS}")),
        ("PerfFile", format!("share_dir/{APP_SHARE}/{PERF}")),
        ("LaunchFile", format!("share_dir/{APP_SHARE}/{LAUNCH}")),
        (
            "HostSocketFile",
            format!("share_dir/{}", podstage_proto::host::SOCKET),
        ),
        ("GamesFile", format!("HOME/{GAMES}")),
        ("PlayedFile", format!("HOME/{PLAYED}")),
        ("GameAppidsFile", format!("HOME/{GAME_APPIDS}")),
        ("OwnPrefixStampsFile", format!("HOME/{OWN_PREFIX_STAMPS}")),
        ("PlayingFile", format!("HOME/{PLAYING}")),
        ("RequestFile", format!("HOME/{REQUEST}")),
        ("AnswerFile", format!("HOME/{ANSWER}")),
        ("RefusedFile", format!("HOME/{REFUSED}")),
        ("SavesElsewhereFile", format!("HOME/{SAVES_ELSEWHERE}")),
        ("AutostartFile", format!("HOME/{AUTOSTART}")),
        ("CompatBaselineFile", format!("HOME/{COMPAT_BASELINE}")),
        (
            "LockFile",
            format!("DATA_DIR/{LOCKS_DIR}/<name>{LOCK_SUFFIX}"),
        ),
        (
            "LockHolderFile",
            format!("share_dir/{APP_SHARE}/{SHARE_LOCKS}/<name>{HOLDER_SUFFIX}"),
        ),
        ("VaultPairsFile", format!("{vault}/{VAULT_PAIRS}")),
        ("RetiredPairsFile", format!("{vault}/{VAULT_PAIRS_RETIRED}")),
        ("VaultStateFile", format!("{vault}/{VAULT_STATE}")),
        ("VaultLogFile", format!("{vault}/{VAULT_LOG}")),
        ("VaultLockFile", format!("{vault}/{VAULT_LOCK}")),
        (
            "SnapshotIdentityFile",
            format!("{vault}/{VAULT_SNAPSHOTS}/<snapshot>/<pair>.json"),
        ),
        ("BackupsFile", format!("{game}/{BACKUPS}")),
        ("BackupsLockFile", format!("{game}/{BACKUPS_LOCK}")),
        ("SwitchFile", format!("{game}/{SWITCH}")),
        (
            "JournalFile",
            format!("{game}/{JOURNALS}/<n>-<stamp>-<op>.json"),
        ),
        ("ProtonBuildFile", format!("{game}/{PROTON_BUILD}")),
        ("ProtonChangeFile", format!("{game}/{PROTON_CHANGE}")),
        ("CopierFile", format!("<copy>{COPIER_SUFFIX}")),
    ]);
    let c = contract();
    let mut got = BTreeMap::new();
    for (name, o) in files(&c) {
        let path = label(o.note.as_deref().unwrap(), "Path:").unwrap();
        let path = path.split('`').nth(1).unwrap_or("");
        got.insert(name.as_str(), path.to_owned());
    }
    assert_eq!(got, want);
    assert_eq!(
        format!("DATA_DIR/{SAVES_DIR}/{SHARED_VAULT}"),
        "DATA_DIR/saves/_shared"
    );
}

#[test]
fn test_sandbox_ids_take_runtime_on_read_only() {
    let mut v = samples::all()
        .into_iter()
        .find(|s| s.name == "SessionFile")
        .unwrap()
        .full;
    v["session"] = json!("_runtime");
    let read: SessionFile = serde_json::from_value(v).unwrap();
    assert_eq!(read.session, Sid::RUNTIME);
    assert!(Sid::parse("_runtime").is_err());
    let c = contract();
    for (name, o) in files(&c) {
        let runtime = label(o.note.as_deref().unwrap(), "Runtime:").unwrap();
        assert!(
            runtime.contains("_runtime"),
            "{name}: Runtime: says nothing on _runtime"
        );
    }
}

#[test]
fn test_every_recorded_data_file_parses_and_round_trips() {
    golden::run(&contract());
}

/// Any JSON value; an object that holds a key twice does not read. serde_json
/// reads such an object with the last value, silently, so a contract file
/// with an object twice would pass every other test.
struct Unique;

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_str<E>(self, _: &str) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_unit<E>(self) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
        while a.next_element::<Unique>()?.is_some() {}
        Ok(Unique)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
        let mut seen = BTreeSet::new();
        while let Some(k) = a.next_key::<String>()? {
            if !seen.insert(k.clone()) {
                return Err(A::Error::custom(format!("key {k} twice")));
            }
            a.next_value::<Unique>()?;
        }
        Ok(Unique)
    }
}

#[test]
fn test_the_contract_files_hold_no_key_twice() {
    assert!(serde_json::from_str::<Unique>(r#"{"a": {"b": 1, "b": 2}}"#).is_err());
    for (name, text) in [("session-files", CONTRACT), ("host", HOST_CONTRACT)] {
        if let Err(e) = serde_json::from_str::<Unique>(text) {
            panic!("{name}: {e}");
        }
    }
}

/// Whoever reads an object reads what it holds: the readers of a nested
/// object include its container's.
#[test]
fn test_a_nested_object_has_every_reader_of_its_container() {
    let mut missing = Vec::new();
    for text in [CONTRACT, HOST_CONTRACT] {
        let c = Contract::load(text).unwrap();
        for (name, object) in &c.objects {
            for (field, ty) in &object.fields {
                let Some(nested) = c.objects.get(inner(ty)) else {
                    continue;
                };
                for reader in &object.readers {
                    if !nested.readers.contains(reader) {
                        missing.push(format!("{}: {reader} ({name}.{field})", inner(ty)));
                    }
                }
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}
