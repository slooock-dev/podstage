//! What a game in a session can reach on the host through the session
//! files, and what bounds it: the roots every file is opened beneath, the
//! order and limits of a journal's maps, and the locks' roles and wait limits.

use podstage_proto::session_files::SwitchFile;
use serde_json::json;

#[path = "session_files/common.rs"]
mod common;
#[path = "session_files/samples_kept.rs"]
mod samples_kept;

use common::{contract, files, head, label};

/// The roots of the head note "Roots (normative)": each the source of a
/// bind mount, a folder a session cannot replace.
const ROOTS: [&str; 6] = [
    "share_dir",
    "HOME",
    "DATA_DIR/locks",
    "DATA_DIR/saves/<sandbox>",
    "DATA_DIR/saves/_shared/<game>",
    "DATA_DIR/games/<game>",
];

/// The forms of a path pattern: `<vault>` and `<copy>` each stand for two.
fn forms(path: &str) -> Vec<String> {
    if let Some(rest) = path.strip_prefix("<vault>") {
        return vec![
            format!("DATA_DIR/saves/<sandbox>/<game>{rest}"),
            format!("DATA_DIR/saves/_shared/<game>{rest}"),
        ];
    }
    if let Some(rest) = path.strip_prefix("<copy>") {
        return vec![
            format!("DATA_DIR/games/<game>/prefix.partial-<stamp>{rest}"),
            format!("HOME/<folders>/<prefix>{rest}"),
        ];
    }
    vec![path.to_owned()]
}

/// The root a path lies under: the longest root it starts with.
fn root_of(path: &str) -> Option<&'static str> {
    ROOTS
        .iter()
        .filter(|r| {
            path.strip_prefix(**r)
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|r| r.len())
        .copied()
}

#[test]
fn test_every_file_names_the_bind_it_lies_under() {
    let c = contract();
    let rule = head(&c, "Roots (normative)");
    for r in ROOTS {
        assert!(rule.contains(&format!("`{r}`")), "roots rule lacks {r}");
    }
    let mut below = 0;
    for (name, o) in files(&c) {
        let n = o.note.as_deref().unwrap();
        let path = label(n, "Path:").unwrap().split('`').nth(1).unwrap();
        let root = label(n, "Root:").unwrap_or_else(|| panic!("{name}: no Root:"));
        for form in forms(path) {
            let r = root_of(&form).unwrap_or_else(|| panic!("{name}: {form} lies under no root"));
            assert!(
                root.contains(&format!("`{r}`")),
                "{name}: Root: does not name {r}"
            );
            // A folder between the root and the file can be replaced from
            // inside the session: it is opened beneath the root.
            if form[r.len() + 1..].contains('/') {
                below += 1;
                assert!(
                    root.contains("beneath"),
                    "{name}: {form}: the folders below {r} are opened beneath it"
                );
            }
        }
    }
    assert!(below >= 20, "{below} paths with folders below their root");
}

#[test]
fn test_a_journal_keeps_map_order_and_the_limits_of_the_switch_file() {
    let c = contract();
    // The maps keyed by sandbox keep the order they were read in.
    let mut switch = samples_kept::all()
        .into_iter()
        .find(|s| s.name == "SwitchFile")
        .unwrap()
        .full;
    switch["others"] = json!({});
    let text = switch.to_string().replace(
        "\"others\":{}",
        "\"others\":{\"stream-c\":\"/c\",\"stream-b\":\"/b\"}",
    );
    let read: SwitchFile = serde_json::from_str(&text).unwrap();
    let back = serde_json::to_string(&read).unwrap();
    assert!(
        back.contains("\"others\":{\"stream-c\":\"/c\",\"stream-b\":\"/b\"}"),
        "{back}"
    );
    // A finished journal is bounded as switch.json is.
    let items = |o: &str| -> Vec<(String, u64)> {
        c.limits
            .iter()
            .filter_map(|(k, v)| {
                let rest = k.strip_prefix(o)?.strip_prefix('.')?;
                rest.ends_with(".items").then(|| (rest.to_owned(), *v))
            })
            .collect()
    };
    assert!(!items("SwitchFile").is_empty());
    assert_eq!(items("JournalFile"), items("SwitchFile"));
}

/// Without a holder record in reach, a refusal names no holder.
#[test]
fn test_a_refusal_without_a_holder_record_has_no_holder_field() {
    let c = contract();
    for o in ["RefusedFile", "SavesElsewhereRecord"] {
        assert!(!c.objects[o].fields.contains_key("holder"), "{o}");
    }
}

#[test]
fn test_each_lock_has_its_roles_and_a_wait_limit() {
    let c = contract();
    assert_eq!(c.objects["LockFile"].emitter.as_deref(), Some("service"));
    assert!(
        c.objects["VaultLockFile"]
            .readers
            .contains(&"service".into())
    );
    let backups = &c.objects["BackupsLockFile"];
    assert_eq!(backups.emitter.as_deref(), Some("service"));
    // Every lock a taker waits for has its bound.
    for key in [
        "LockFile.wait",
        "VaultLockFile.wait",
        "BackupsLockFile.wait",
        "ProtonChangeFile.wait",
    ] {
        assert!(c.limits.contains_key(key), "{key}");
    }
}
