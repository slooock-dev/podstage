//! What a game in a session can reach on the host through the session
//! files, and the rules that bound it: the roots every file is opened
//! beneath, what rewrites a journal, and the locks: who creates and takes
//! them, how long a taker waits, and that a session can neither remove nor
//! replace one.

use podstage_proto::codes::Code;
use podstage_proto::session_files::{SwitchFile, paths};
use serde_json::json;

#[path = "session_files/common.rs"]
mod common;
#[path = "session_files/samples_kept.rs"]
mod samples_kept;

use common::{contract, files, head, label, note};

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
    for part in [
        "bind",
        "podman",
        "resolved once",
        "never a folder below",
        "no link",
    ] {
        assert!(rule.contains(part), "roots rule lacks {part}");
    }
    for r in ROOTS {
        assert!(rule.contains(&format!("`{r}`")), "roots rule lacks {r}");
    }
    let opening = c
        .notes
        .iter()
        .position(|n| n.starts_with("Opening (normative)"))
        .unwrap();
    assert!(
        c.notes[opening + 1].starts_with("Roots (normative)"),
        "the roots follow the opening rule"
    );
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
    let state = label(note(&c, "VaultStateFile"), "Root:").unwrap();
    assert!(
        state.contains("`DATA_DIR/saves/<sandbox>`") && state.contains("<game>"),
        "a sandbox's vault folder lies below the bound vault root: {state}"
    );
}

#[test]
fn test_journals_are_rewritten_only_by_a_root_move_and_keep_map_order() {
    let c = contract();
    let journal = note(&c, "JournalFile");
    assert!(!journal.contains("Never rewritten"), "{journal}");
    for part in ["root", "rewrites", "nothing else"] {
        assert!(journal.contains(part), "JournalFile lacks {part}");
    }
    for o in ["BackupsFile", "SwitchFile"] {
        assert!(note(&c, o).contains("nothing else"), "{o}");
    }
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

#[test]
fn test_a_session_can_neither_remove_nor_replace_a_lock() {
    let c = contract();
    let bases = head(&c, "Bases:");
    assert!(bases.contains("DATA_DIR/locks read-only"), "{bases}");
    for (o, parts) in [
        (
            "LockFile",
            &[
                "read-only",
                "fresh inode",
                "R-PLK-03",
                "creates every lock file",
                "before its start",
                "O_RDONLY",
                "flock",
                "never runs unlocked",
            ][..],
        ),
        (
            "VaultLockFile",
            &[
                "fresh inode",
                "bound over itself",
                "O_RDONLY",
                "per-sandbox",
            ][..],
        ),
        (
            "BackupsLockFile",
            &["never takes it", "bound over itself", "fresh inode"][..],
        ),
        (
            "LockHolderFile",
            &[
                "hint",
                "never decides whether a lock is free",
                "share folder",
            ][..],
        ),
    ] {
        let n = note(&c, o);
        for part in parts {
            assert!(n.contains(part), "{o} lacks {part}");
        }
    }
    let open = head(&c, "Locks, open point:");
    for part in [
        "read-only bind",
        "measure",
        "runner",
        "one bind per lock file",
        "cannot be unlinked",
        // What the fallback costs and what the service then does.
        "change the file's mode",
        "counts as held",
        "outlives the session",
        "before each start",
        // The repair works on a mode without owner read: no read-open, and
        // no fchmod on the descriptor that needs none.
        "O_PATH|O_NOFOLLOW",
        "fstat",
        "chmod on `/proc/self/fd/<N>`",
        "EBADF",
        "EACCES",
    ] {
        assert!(open.contains(part), "lock open point lacks {part}");
    }
    assert!(!open.contains("with fchmod"), "{open}");
    // Without a holder record in reach, a refusal names no holder.
    for o in ["RefusedFile", "SavesElsewhereRecord"] {
        assert!(!c.objects[o].fields.contains_key("holder"), "{o}");
    }
}

/// The sentence of `note` that starts with `start`, up to its full stop.
fn sentence<'a>(note: &'a str, start: &str) -> &'a str {
    let at = note
        .find(start)
        .unwrap_or_else(|| panic!("no sentence {start}: {note}"));
    let rest = &note[at..];
    &rest[..rest.find(". ").unwrap_or(rest.len())]
}

#[test]
fn test_each_lock_names_who_creates_it_and_who_takes_it() {
    let c = contract();
    for o in ["LockFile", "VaultLockFile", "BackupsLockFile"] {
        let spec = &c.objects[o];
        let n = note(&c, o);
        let emitter = spec.emitter.as_deref().unwrap();
        assert!(
            sentence(n, "Created by").contains(&format!("the {emitter}")),
            "{o}: emitter {emitter}"
        );
        let taken = sentence(n, "Taken by");
        for r in &spec.readers {
            assert!(taken.contains(r.as_str()), "{o}: reader {r}: {taken}");
        }
    }
    assert_eq!(c.objects["LockFile"].emitter.as_deref(), Some("service"));
    assert!(
        c.objects["VaultLockFile"]
            .readers
            .contains(&"service".into())
    );
    // Every lock a taker waits for has its bound.
    let locks = head(&c, "Locks:");
    for part in [
        "LockFile",
        "VaultLockFile",
        "BackupsLockFile",
        "the folder lock",
        "DATA_DIR/games/<game>/ itself",
        "protonpin.py:317-327",
        "never by a session",
        ".wait",
    ] {
        assert!(locks.contains(part), "Locks lacks {part}");
    }
    for key in [
        "LockFile.wait",
        "VaultLockFile.wait",
        "BackupsLockFile.wait",
        "ProtonChangeFile.wait",
    ] {
        assert!(c.limits.contains_key(key), "{key}");
    }
    // The bounds are per lock: an operation waits for each lock it takes.
    for part in [
        "the number of locks times",
        "session.py:474-476",
        "session.py:725",
        "no shorter bound",
    ] {
        assert!(locks.contains(part), "Locks lacks {part}");
    }
    // The code of each refusal of the host on a lock that does not come
    // free, a code of the client contract.
    for (text, code, why) in [
        (locks, Code::Busy, "a dismissal"),
        (
            note(&c, "VaultLockFile"),
            Code::LockBusy,
            "the pending resolution",
        ),
        (note(&c, "BackupsLockFile"), Code::BackupKept, "a deletion"),
        (
            note(&c, "BackupsLockFile"),
            Code::PrefixChangeFailed,
            "a switch's step",
        ),
    ] {
        assert!(
            text.contains(&format!("`{}`", code.as_str())),
            "{why}: no code {}",
            code.as_str()
        );
    }
    let backups = note(&c, "BackupsLockFile");
    for part in ["core/actions/games_prefix.py:336-345", "steps.py:454-465"] {
        assert!(backups.contains(part), "BackupsLockFile lacks {part}");
    }
    let vault = note(&c, "VaultLockFile");
    // A switch writes the shared vault without its lock, under its guard.
    for part in [
        "Not taken by a switch",
        "steps.py:172-216",
        "switch.py:273-286",
        "guard.py:60-72",
        "guard.py:75-91",
    ] {
        assert!(vault.contains(part), "VaultLockFile lacks {part}");
    }
    let atomic = label(note(&c, "VaultStateFile"), "Atomic:").unwrap();
    assert!(
        atomic.contains("under the vault's lock") && atomic.contains("a prefix switch"),
        "{atomic}"
    );
    // A vault lock that does not come free is the second cause of a start
    // without save sync, and has no holder record.
    let elsewhere = note(&c, "SavesElsewhereFile");
    for part in ["two causes", "save lock", "VaultLockFile.wait"] {
        assert!(elsewhere.contains(part), "SavesElsewhereFile lacks {part}");
    }
    let record = note(&c, "SavesElsewhereRecord");
    assert!(
        record.contains("its holder writes no record") && record.contains("names no holder"),
        "{record}"
    );
    for part in [
        "VaultLockFile.wait",
        "busy elsewhere",
        "SavesElsewhereFile",
        "running marker",
        // The rename concern is harmless only under this condition.
        "only while that sandbox's session is stopped",
        "session.py:803-805",
        "savesync.py:825-833",
        "carry.py:318-323",
    ] {
        assert!(vault.contains(part), "VaultLockFile lacks {part}");
    }
}

#[test]
fn test_the_service_names_a_holder_by_the_share_folder() {
    let c = contract();
    let holder = note(&c, "LockHolderFile");
    let path = label(holder, "Path:").unwrap();
    assert!(path.contains("`share_dir/app/locks/<name>.json`"), "{path}");
    let atomic = label(holder, "Atomic:").unwrap();
    assert!(atomic.contains("<name>.json.<pid>"), "{atomic}");
    assert!(holder.contains("gamerun.py:210-213"), "{holder}");
    for o in ["LockHolderFile", "RefusedFile"] {
        let n = note(&c, o);
        assert!(
            n.contains("by the sandbox whose share folder"),
            "{o}: names the holder by the share folder"
        );
    }
    assert!(holder.contains("never by the record's session text"));
    assert_eq!(
        format!(
            "share_dir/{}/{}/<name>{}",
            paths::APP_SHARE,
            paths::SHARE_LOCKS,
            paths::HOLDER_SUFFIX
        ),
        "share_dir/app/locks/<name>.json"
    );
}
