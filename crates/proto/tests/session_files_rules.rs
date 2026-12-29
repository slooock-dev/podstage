//! The rules of `contracts/session-files-v1.json` for input a game can
//! write: trust, limits, how the host opens such a file, the kept-file
//! rule, strict files, guarded fields, and the values 0.10 tolerated.

use std::collections::BTreeSet;

use podstage_proto::Code;
use podstage_proto::host::Open;
use podstage_proto::session_files::{
    AnswerFile, BackupEntry, GameAppidsFile, LaunchFile, LockHolderFile, Ordered,
    OwnPrefixStampsFile, PlayedFile, PlayingFile, ProtonBuildFile, SessionFile, SwitchFile, limits,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[path = "session_files/common.rs"]
mod common;
#[path = "session_files/samples.rs"]
mod samples;
#[path = "session_files/samples_kept.rs"]
mod samples_kept;

use common::{contract, files, head, inner, label, note, shape};

/// Reads `v` as `T` and writes it again; the value must not change.
fn stays<T: Serialize + DeserializeOwned>(what: &str, v: Value) {
    let t: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(serde_json::to_value(&t).unwrap(), v, "{what}");
}

#[test]
fn test_file_objects_state_their_trust() {
    let c = contract();
    let defined: BTreeSet<&str> = c.trust.keys().map(String::as_str).collect();
    assert_eq!(
        defined,
        BTreeSet::from(["service", "session", "shared-folder"])
    );
    let mut used = BTreeSet::new();
    for (name, o) in &c.objects {
        let file = common::is_file(o.note.as_deref());
        match (&o.trust, file) {
            (Some(t), true) => {
                used.insert(t.as_str());
            }
            (None, false) => {}
            (t, _) => panic!("{name}: trust {t:?}, file {file}"),
        }
    }
    assert_eq!(used, defined, "every trust value is used");
    let trust = |o: &str| c.objects[o].trust.as_deref().unwrap();
    for o in [
        "BackupsFile",
        "BackupsLockFile",
        "SwitchFile",
        "JournalFile",
        "ProtonBuildFile",
        "ProtonChangeFile",
    ] {
        assert_eq!(trust(o), "shared-folder", "{o}");
    }
    for o in ["RequestFile", "PlayingFile", "StreamFile", "LockHolderFile"] {
        assert_eq!(trust(o), "session", "{o}");
    }
    for o in ["SessionFile", "GamesFile", "AnswerFile", "VaultPairsFile"] {
        assert_eq!(trust(o), "service", "{o}");
    }
}

#[test]
fn test_limits_name_their_objects_and_equal_the_rust_side() {
    let c = contract();
    let file: Vec<(&str, u64)> = c.limits.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let mut rust = limits::ALL.to_vec();
    rust.sort_unstable();
    assert_eq!(file, rust);
    let mut with_bytes = BTreeSet::new();
    for key in c.limits.keys() {
        let parts: Vec<&str> = key.split('.').collect();
        let o = c
            .objects
            .get(parts[0])
            .unwrap_or_else(|| panic!("{key}: no object"));
        let n = o.note.as_deref().unwrap_or("");
        assert!(
            n.contains(key.as_str()),
            "{key}: not named in its object's note"
        );
        // A file object whose Shape names another object has its fields.
        let fields = match c.objects.get(shape(n)) {
            Some(s) if o.fields.is_empty() => &s.fields,
            _ => &o.fields,
        };
        match parts[1..] {
            ["bytes"] => {
                assert!(common::is_file(Some(n)), "{key}: bytes of no file");
                with_bytes.insert(parts[0]);
            }
            ["depth"] => assert_eq!(shape(n), "text", "{key}: depth of a text file"),
            // The flock a taker waits for: the file's own, or for
            // ProtonChangeFile the flock of its folder.
            ["wait"] => assert!(n.contains("flock"), "{key}: wait of no lock"),
            ["items"] => {
                let s = shape(n);
                let dynamic = parts[0] == "GameAppidsFile";
                assert!(
                    s.starts_with("array<") || s.starts_with("map<") || dynamic,
                    "{key}: items of a {s}"
                );
            }
            [field, "items"] => {
                let ty = fields.get(field).map(String::as_str).unwrap_or("");
                assert!(
                    ty.starts_with("array<") || ty.starts_with("map<"),
                    "{key}: {field} is {ty:?}"
                );
            }
            _ => panic!("{key}: none of <Object>.bytes, .depth, .wait, [.<field>].items"),
        }
    }
    for (name, o) in files(&c) {
        let n = o.note.as_deref().unwrap();
        let read = shape(n) != "socket" && !n.contains("never read");
        assert_eq!(
            with_bytes.contains(name.as_str()),
            read,
            "{name}: a file the host or session reads has a byte limit"
        );
    }
    let rule = head(&c, "Limits:");
    for part in [
        "refused",
        "the reader of the file",
        "before it uses",
        ".depth",
        ".wait",
        "milliseconds",
        "names every limit of its object, the byte limit included",
    ] {
        assert!(rule.contains(part), "Limits: lacks {part}");
    }
}

#[test]
fn test_opening_rule_is_normative() {
    let c = contract();
    let rule = head(&c, "Opening (normative)");
    for part in [
        "O_NOFOLLOW",
        "O_NONBLOCK",
        "regular file",
        "FIFO",
        "limits",
        "refused",
        "link",
        "root",
    ] {
        assert!(rule.contains(part), "opening rule lacks {part}");
    }
}

/// Files of the 0.10 layout that a write merges into or rewrites from what
/// it read.
const KEPT: [&str; 8] = [
    "PlayedFile",
    "GameAppidsFile",
    "OwnPrefixStampsFile",
    "VaultStateFile",
    "SnapshotIdentityFile",
    "BackupsFile",
    "SwitchFile",
    "ProtonChangeFile",
];

#[test]
fn test_kept_files_refuse_a_write_they_cannot_read() {
    let c = contract();
    let rule = head(&c, "Kept files (normative)");
    assert!(rule.contains("refuses") && rule.contains("backups.json"));
    for (name, o) in files(&c) {
        let n = o.note.as_deref().unwrap();
        let path = label(n, "Path:").unwrap().split('`').nth(1).unwrap();
        let base = path.rsplit('/').next().unwrap();
        let kept = KEPT.contains(&name.as_str());
        assert_eq!(rule.contains(base), kept, "{name}: {base} in the rule");
        let unparsable = label(n, "Unparsable:").unwrap();
        assert_eq!(
            unparsable.contains("kept-file rule"),
            kept,
            "{name}: {unparsable}"
        );
    }
}

#[test]
fn test_strict_files_refuse_unknown_keys_and_say_what_that_means() {
    let c = contract();
    for (o, means) in [
        ("PlayingFile", "no podstage game"),
        ("RefusedFile", "no notice"),
        ("SavesElsewhereFile", "no notice"),
        ("LockHolderFile", "never decides whether a lock is free"),
        ("RequestFile", "answered with ok false"),
    ] {
        let says = label(note(&c, o), "Unknown keys:").unwrap();
        assert!(says.starts_with("refused"), "{o}: {says}");
        assert!(note(&c, o).contains(means), "{o}: lacks {means}");
    }
    let holder = json!({"game": "example-game", "session": "stream-a", "since": "x", "pid": 1});
    serde_json::from_value::<LockHolderFile>(holder.clone()).unwrap();
    let mut more = holder;
    more["zz"] = json!(1);
    assert!(serde_json::from_value::<LockHolderFile>(more).is_err());
}

#[test]
fn test_streamer_files_say_why_unknown_keys_are_ignored() {
    let c = contract();
    for o in [
        "SessionFile",
        "StreamFile",
        "StatsFile",
        "PerfFile",
        "LaunchFile",
    ] {
        let says = label(note(&c, o), "Unknown keys:").unwrap();
        assert!(
            says.starts_with("ignored") && says.contains("differ by a version"),
            "{o}: {says}"
        );
    }
}

#[test]
fn test_guarded_fields_carry_their_rule() {
    let c = contract();
    let guard = |o: &str| label(note(&c, o), "Guard:").unwrap_or("").to_owned();
    let holder = guard("LockHolderFile");
    assert!(
        holder.contains("never signalled or looked up on the host") && holder.contains("R-PLK-04")
    );
    let playing = guard("PlayingFile");
    assert!(playing.contains("NSpid") && playing.contains("T-MON-01"));
    let copier = guard("CopierFile");
    for part in ["pid", "start", "command line", "dest", "pidfd"] {
        assert!(copier.contains(part), "CopierFile guard lacks {part}");
    }
    let backup = note(&c, "BackupEntry");
    assert!(backup.contains("R-PFX-01") && backup.contains("symbolic link"));
    let marker = note(&c, "RunningMarker");
    assert!(marker.contains("/proc/self/ns/pid") && marker.contains("R-SAV-11"));
    let marker = label(marker, "Guard:").unwrap_or("");
    assert!(
        marker.contains("shown only") && marker.contains("never used to signal or to decide"),
        "RunningMarker Guard: {marker}"
    );
}

#[test]
fn test_an_answer_reads_for_a_request_that_did_not_read() {
    let v = json!({"op": null, "started": null, "ok": false, "code": "bad_request",
                   "detail": "request.json does not read"});
    let a: AnswerFile = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(
        (a.op, a.started, a.code),
        (None, None, Some(Code::BadRequest))
    );
    assert_eq!(serde_json::to_value(&a).unwrap(), v);
    let c = contract();
    let answer = &c.objects["AnswerFile"];
    for f in ["op", "started", "code"] {
        assert!(answer.nullable.iter().any(|n| n == f), "{f} nullable");
        assert!(answer.required.iter().any(|n| n == f), "{f} required");
    }
}

#[test]
fn test_share_folder_files_belong_to_one_run() {
    let c = contract();
    let rule = head(&c, "Share folder (normative)");
    for part in ["0700", "empties", "started", "secret", "tmpfs"] {
        assert!(rule.contains(part), "share folder rule lacks {part}");
    }
    assert!(
        c.objects["SessionFile"]
            .required
            .iter()
            .any(|f| f == "started")
    );
    assert!(!c.objects["SessionFile"].fields.contains_key("games"));
    for o in ["StreamFile", "StatsFile", "PerfFile", "LaunchFile"] {
        assert!(note(&c, o).contains("before session.json's started"), "{o}");
    }
}

#[test]
fn test_saves_elsewhere_holds_a_record_per_game_of_one_session() {
    let c = contract();
    let n = note(&c, "SavesElsewhereFile");
    assert_eq!(shape(n), "map<SavesElsewhereRecord>");
    assert!(
        c.objects["SavesElsewhereRecord"]
            .required
            .iter()
            .any(|f| f == "started")
    );
    for part in ["ignore a record whose started", "removes", "drops"] {
        assert!(n.contains(part), "SavesElsewhereFile lacks {part}");
    }
    let refused = note(&c, "RefusedFile");
    for part in ["prefix operation on the host", "same session"] {
        assert!(refused.contains(part), "RefusedFile lacks {part}");
    }
    assert!(inner(shape(n)) == "SavesElsewhereRecord");
}

#[test]
fn test_roles_put_every_engine_run_in_the_session() {
    let c = contract();
    let roles = head(&c, "Roles:");
    assert!(roles.contains("podman exec"), "{roles}");
    assert!(!roles.contains("core on the host for resolve"), "{roles}");
}

#[test]
fn test_odd_values_of_kept_files_read_and_stay() {
    stays::<PlayedFile>(
        "played.json",
        json!({"example-game": "2001-02-03T04:05:06+00:00", "demo-racer": 5}),
    );
    stays::<GameAppidsFile>(
        "game-appids.json",
        json!({"example-game": 4_040_770_936u64, "demo-racer": "x", "other": -1,
               "~moving": {"example-game": [1, 2, 3, 4], "demo-racer": "odd"}}),
    );
    stays::<GameAppidsFile>("game-appids.json", json!({"~moving": 5}));

    // Sandbox names of 0.10 that a Sid refuses stay readable.
    let long = "s".repeat(70);
    let mut switch = samples_kept::all()
        .into_iter()
        .find(|s| s.name == "SwitchFile")
        .unwrap()
        .full;
    switch["sandbox"] = json!(long);
    switch["others"] = json!({"adopt-check": "/x", "adoptable": "/y"});
    stays::<SwitchFile>("switch.json", switch);
    stays::<BackupEntry>(
        "backups.json entry",
        json!({"path": "/p", "sandbox": "adopt-check", "why": "replaced", "size": 1, "measured": ""}),
    );
    stays::<ProtonBuildFile>(
        "proton-build",
        json!({"build": "b", "sandbox": long, "tool": "t", "at": "a"}),
    );
    stays::<LockHolderFile>(
        "holder record",
        json!({"game": "example-game", "session": "adoptable", "since": "s", "pid": 1}),
    );
    // Entries of own-prefix-stamps.json 0.10 skipped.
    stays::<OwnPrefixStampsFile>(
        "own-prefix-stamps.json",
        json!({"example-game": {"prefix": "/p", "stamp": 5}, "demo-racer": 7,
               "other": {"prefix": 7, "stamp": 1}, "more": {"prefix": "/q", "stamp": "x"},
               "none": {"prefix": "/r", "stamp": null}}),
    );
    // Only this version writes playing.json: its id is a game id.
    let playing = json!({"id": "batch", "name": "n", "since": "s", "pid": 1,
                         "pid_start": null, "started": 1});
    assert!(serde_json::from_value::<PlayingFile>(playing).is_err());
}

#[test]
fn test_a_key_read_twice_keeps_its_last_value_at_its_first_place() {
    let read: Ordered<String> =
        serde_json::from_str(r#"{"a": "1", "b": "2", "a": "3", "c": "4", "a": "5"}"#).unwrap();
    assert_eq!(
        read,
        Ordered(vec![
            ("a".into(), "5".into()),
            ("b".into(), "2".into()),
            ("c".into(), "4".into())
        ])
    );
    // Only a map reads a key twice as the reference did: a named field
    // twice makes the object unreadable, an unknown key keeps its last value.
    let entry = r#"{"path": "/p", "sandbox": "", "why": "w", "x": 1, "x": 2}"#;
    let read: BackupEntry = serde_json::from_str(entry).unwrap();
    assert_eq!(read.extra["x"], json!(2));
    let twice = r#"{"path": "/p", "sandbox": "", "why": "w", "path": "/q"}"#;
    assert!(serde_json::from_str::<BackupEntry>(twice).is_err());
    let holder = r#"{"game": "g", "session": "s", "since": "t", "pid": 1, "pid": 2}"#;
    assert!(serde_json::from_str::<LockHolderFile>(holder).is_err());
    let c = contract();
    let bytes = head(&c, "Bytes:");
    for part in [
        "a map type",
        "the last value at the first key's place",
        "a named field twice",
        "unreadable",
        "an unknown key twice keeps its last value",
    ] {
        assert!(bytes.contains(part), "Bytes: lacks {part}");
    }
}

#[test]
fn test_streamer_side_enums_read_values_of_another_version() {
    let mut session = samples::all()
        .into_iter()
        .find(|s| s.name == "SessionFile")
        .unwrap()
        .full;
    session["surface"] = json!("zz_later");
    let read: SessionFile = serde_json::from_value(session.clone()).unwrap();
    assert_eq!(read.surface, Open::Unknown("zz_later".into()));
    assert_eq!(serde_json::to_value(&read).unwrap(), session);
    let launch = json!({"app": "4242", "state": "zz_later", "since": 1});
    let read: LaunchFile = serde_json::from_value(launch.clone()).unwrap();
    assert_eq!(read.state, Open::Unknown("zz_later".into()));
    assert_eq!(serde_json::to_value(&read).unwrap(), launch);
    assert!(
        label(note(&contract(), "LaunchFile"), "Unparsable:")
            .unwrap()
            .contains("unknown value")
    );
}

#[test]
fn test_notes_state_the_bytes_the_reference_wrote() {
    let c = contract();
    let state = note(&c, "VaultStateFile");
    assert!(!state.contains("in the order it read"), "{state}");
    assert!(
        state.contains("steps.py:200") && state.contains("sorted keys and a trailing LF"),
        "{state}"
    );
    let bytes = head(&c, "Bytes:");
    assert!(bytes.contains("not their place"), "{bytes}");
}
