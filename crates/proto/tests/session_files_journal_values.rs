//! The journal rule's rows against the types and the reference's
//! recordings: a row with a closed value set names the values of its type,
//! the stamp row the form the parser takes, and the `kept` row the folder a
//! finished journal of a migrated umu game holds.

use std::path::Path;

use podstage_proto::api::GameKind;
use podstage_proto::session_files::{
    BackupsFile, JournalOp, JournalStep, KeptWhy, MoveMethod, SwitchFile, is_stamp,
};
use serde_json::Value;

#[path = "session_files/common.rs"]
mod common;

use common::{contract, journal_row as row, journal_table as table, named, note};

const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/data_files");
/// Recorded by the reference: `umu-b`, a migrated umu game on umu-run's
/// default folder, switched to its shared prefix after `umu-a` kept that
/// folder. Its commit cleared the migration mark, so the config that reads
/// this finished journal gives the game `Games/umu/podstage-umu-b`.
const UMU_DONE: &str = include_str!(
    "../../../tests/golden/data_files/journal-to_shared-umu-b-07-done/expected/switch.json"
);
const UMU_WORLD: &str = include_str!(
    "../../../tests/golden/data_files/journal-to_shared-umu-b-07-done/input/world.json"
);
/// The list that switch wrote.
const UMU_BACKUPS: &str =
    include_str!("../../../tests/golden/data_files/backups-kept-umu/expected/backups.json");

#[test]
fn test_the_kept_row_matches_a_finished_journal_of_a_migrated_umu_game() {
    let j: SwitchFile = serde_json::from_str(UMU_DONE).unwrap();
    assert_eq!(
        (j.op, j.step, j.kind.as_str()),
        (JournalOp::ToShared, JournalStep::Done, "umu")
    );
    let world: Value = serde_json::from_str(UMU_WORLD).unwrap();
    let entry = world["games"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == j.game.as_str())
        .unwrap();
    assert_eq!(entry["umu_legacy_prefix"], true, "a migrated umu game");
    let (prose, rows) = table();
    // U(n) as the rule derives it from the entry, whatever the config says
    // of the folder when the journal is read.
    let folder = "Games/umu/<GAMEID>";
    let default = "umu-default";
    for part in [
        format!("`{folder}` below that sandbox's HOME"),
        format!("`{default}` when the entry has none or an empty one"),
        "gamepaths.py:281-284".to_owned(),
        "prefixmove/common.py:250-254".to_owned(),
        "whether or not the game runs there".to_owned(),
        "steps.py:364".to_owned(),
    ] {
        assert!(prose.contains(&part), "U(n) lacks {part}");
    }
    let gameid = entry["env"]["GAMEID"]
        .as_str()
        .filter(|id| !id.is_empty())
        .unwrap_or(default);
    let (computed, used) = row(&rows, "kept");
    assert_eq!(computed, "U(n)");
    assert!(used.contains("equal to U(key)"), "{used}");
    let kept = &j.kept.as_ref().unwrap().0;
    let why = &j.kept_why.as_ref().unwrap().0;
    assert_eq!(kept.len(), 2);
    for (n, path) in kept {
        // The fixture's sandbox HOMEs.
        let home = format!("/fix/sessions/{n}");
        let u = format!("{home}/{}", folder.replace("<GAMEID>", gameid));
        assert_eq!(path, &u, "kept of {n} is U({n})");
        let p = format!("{home}/Games/umu/podstage-{}", j.game);
        assert_ne!(path, &p, "kept of {n} is not P({n})");
        let reason = &why.iter().find(|w| &w.0 == n).unwrap().1;
        assert!(
            KeptWhy::ALL.iter().any(|w| w.as_str() == reason),
            "{reason}"
        );
    }
    // The list that switch wrote names the same folders with the same
    // reasons, and the rule admits them.
    let listed: BackupsFile = serde_json::from_str(UMU_BACKUPS).unwrap();
    assert_eq!(listed.len(), kept.len());
    for e in &listed {
        let at = kept.iter().find(|k| k.0 == e.sandbox).unwrap();
        assert_eq!(e.path, at.1);
        assert_eq!(e.why, why.iter().find(|w| w.0 == e.sandbox).unwrap().1);
    }
    for field in ["source", "others"] {
        let (computed, used) = row(&rows, field);
        assert!(computed.contains("U("), "{field}: {computed}");
        assert!(used.contains("U("), "{field}: {used}");
    }
    let (computed, _) = row(&rows, "roots");
    assert!(computed.contains("R(n)"), "{computed}");
    assert!(
        prose.contains("for kind umu also U(n)"),
        "R(n) of a migrated umu game"
    );
    let roots = &j.roots.as_ref().unwrap().0;
    for (n, root) in roots {
        let u = format!("/home/player/{}", folder.replace("<GAMEID>", gameid));
        assert_eq!(root, &u, "root of {n}");
    }
}

#[test]
fn test_rows_with_a_closed_value_set_name_the_values_of_their_type() {
    fn texts<T: Copy>(all: &[T], text: fn(T) -> &'static str) -> Vec<&'static str> {
        all.iter().map(|v| text(*v)).collect()
    }
    let c = contract();
    let (_, rows) = table();
    for (field, name, want) in [
        ("op", "JournalOp", texts(JournalOp::ALL, JournalOp::as_str)),
        (
            "method",
            "MoveMethod",
            texts(MoveMethod::ALL, MoveMethod::as_str),
        ),
        (
            "step",
            "JournalStep",
            texts(JournalStep::ALL, JournalStep::as_str),
        ),
        ("kind", "GameKind", texts(GameKind::ALL, GameKind::as_str)),
        ("kept_why", "KeptWhy", texts(KeptWhy::ALL, KeptWhy::as_str)),
    ] {
        let (_, used) = row(&rows, field);
        assert!(used.starts_with("one of `"), "{field}: {used}");
        assert_eq!(named(used), want, "{field}");
        assert_eq!(c.enums[name], want, "{name} in the contract");
    }
    // What a reader does with a text outside the set.
    let (_, used) = row(&rows, "kept_why");
    for part in ["steps.py:32-34", "cleanup.py:199-201", "reads as the first"] {
        assert!(used.contains(part), "kept_why lacks {part}: {used}");
    }
    assert!(!used.contains("shown only"), "{used}");
    let entry = note(&c, "BackupEntry");
    for w in KeptWhy::ALL {
        assert!(
            entry.contains(w.as_str()),
            "BackupEntry lacks {}",
            w.as_str()
        );
    }
}

#[test]
fn test_the_stamp_row_names_the_form_the_parser_takes() {
    let (prose, rows) = table();
    assert!(prose.contains("8 digits, T, 6 digits, Z"));
    let (_, used) = row(&rows, "stamp");
    assert!(used.contains("else the file is refused"), "{used}");
    let form = named(used)[0];
    let c = contract();
    let time = note(&c, "SwitchFile").split("Time:").nth(1).unwrap();
    assert!(time.contains(&format!("stamp (text {form},")), "{time}");
    // The form with each field as its digits.
    let fields = [
        ("%Y", "2001"),
        ("%m", "02"),
        ("%d", "03"),
        ("%H", "04"),
        ("%M", "05"),
        ("%S", "06"),
    ];
    let stamp = fields
        .iter()
        .fold(form.to_owned(), |s, (f, digits)| s.replace(f, digits));
    assert_eq!(stamp, "20010203T040506Z");
    assert!(is_stamp(&stamp));
    for bad in [
        "",
        "20010203T040506",
        "20010203T040506z",
        "20010203t040506Z",
        "2001020T0405060Z",
        "20010203T0405060Z",
        "20010203T040506Z ",
        "2001-02-03T04:05:06Z",
        "2001020xT040506Z",
        "20010203T04050xZ",
        "20010203T040506000000Z",
    ] {
        assert!(!is_stamp(bad), "{bad:?}");
    }
    // Every journal the reference recorded.
    let mut seen = 0;
    let mut cases: Vec<_> = std::fs::read_dir(GOLDEN)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    cases.sort();
    for case in cases {
        let Ok(files) = std::fs::read_dir(case.join("expected")) else {
            continue;
        };
        for file in files.map(|f| f.unwrap().path()) {
            let name = file.file_name().unwrap().to_str().unwrap().to_owned();
            let journal = name == "switch.json" || is_history_name(&file);
            if !journal {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let j: SwitchFile = serde_json::from_str(&text).unwrap();
            assert!(is_stamp(&j.stamp), "{}: {}", file.display(), j.stamp);
            seen += 1;
        }
    }
    assert!(seen >= 40, "{seen} recorded journals");
}

/// `<n>-<stamp>-<op>.json`, a finished journal in `journals`.
fn is_history_name(file: &Path) -> bool {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut parts = name.strip_suffix(".json").unwrap_or("").splitn(3, '-');
    let n = parts.next().unwrap_or("");
    let stamp = parts.next().unwrap_or("");
    let op = parts.next().unwrap_or("");
    n.len() == 4
        && n.bytes().all(|b| b.is_ascii_digit())
        && is_stamp(stamp)
        && JournalOp::ALL.iter().any(|o| o.as_str() == op)
}
