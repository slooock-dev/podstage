//! The sentences of the journal rule (R-PFX-07) the first port of it
//! settled: what a deletion does with an entry it cannot check, the alone
//! rule against another game's aside name, P(n) computed in every mode,
//! the set-aside that keeps a key, the resumed move, the two KeptWhy types
//! and the port's own cases of a file that gives no entry.

#[path = "session_files/common.rs"]
mod common;

use common::{contract, journal_row as row, journal_table as table, label, note};

#[test]
fn test_an_unchecked_backup_is_dropped_only_once_its_path_is_absent() {
    let (prose, _) = table();
    let backups = prose.split("Backups:").nth(1).unwrap();
    let backups = backups.split("Reach:").next().unwrap();
    for part in [
        "shown as not checked, never as not found",
        "removes no folder",
        "beneath a root of the config (a sandbox HOME, `DATA_DIR/games/<game>`, \
         `DATA_DIR/saves/_shared`) with no link followed",
        "drops the entry only when the path is absent there",
        "stays listed and the deletion answers `backup_kept`",
        "a path under no such root is junk and is dropped",
        "skipped or not checked, never under left out",
    ] {
        assert!(backups.contains(part), "backups lack {part}");
    }
    assert!(!backups.contains("shows as not found"), "{backups}");
    assert!(!backups.contains("touches no folder"), "{backups}");
    let c = contract();
    let guard = label(note(&c, "BackupsFile"), "Guard:").unwrap();
    for part in [
        "not checked",
        "no link followed, is absent",
        "`backup_kept`",
        "junk",
    ] {
        assert!(
            guard.contains(part),
            "BackupsFile guard lacks {part}: {guard}"
        );
    }
}

#[test]
fn test_the_alone_rule_counts_every_folder_another_game_computes() {
    let (prose, _) = table();
    let reach = prose.split("Reach:").nth(1).unwrap();
    for part in [
        "`podstage-<other id>.backup-<stamp>`",
        "an aside name of that other game's P(n)",
        "a device can set GAMEID",
    ] {
        assert!(reach.contains(part), "reach lacks {part}");
    }
    let computed = prose.split("Computed:").nth(1).unwrap();
    assert!(
        computed
            .contains("computes that folder as its P(n), its U(n) or an aside name of its P(n)"),
        "{computed}"
    );
}

#[test]
fn test_p_of_n_is_computed_whether_or_not_the_game_runs_per_sandbox() {
    let (prose, _) = table();
    let computed = prose.split("Computed:").nth(1).unwrap();
    assert!(
        computed.contains(
            "P(n): the game's own prefix folder in sandbox n, below that sandbox's \
             HOME, computed whether or not the game runs per sandbox now"
        ),
        "{computed}"
    );
    assert!(!computed.contains("in sandbox n when it runs per sandbox"));
}

#[test]
fn test_the_backups_step_of_a_set_aside_keeps_a_key_it_did_not_rename() {
    let (_, rows) = table();
    let (_, used) = row(&rows, "aside");
    for part in [
        "keeps it at the key when the move did not rename the key",
        "drops it only when neither folder is there",
        "is not renamed",
        "stays listed there",
    ] {
        assert!(used.contains(part), "aside lacks {part}: {used}");
    }
}

#[test]
fn test_a_resumed_move_that_already_happened_skips_the_source_checks() {
    let (_, rows) = table();
    let (_, used) = row(&rows, "source");
    for part in [
        "a resumed move whose source is absent while S exists finished its rename",
        "these checks are skipped then",
        "steps.py:77-82",
    ] {
        assert!(used.contains(part), "source lacks {part}: {used}");
    }
}

#[test]
fn test_the_two_kept_why_types_keep_their_names() {
    let c = contract();
    let entry = note(&c, "BackupEntry");
    assert!(
        entry.contains("podman::image::KeptWhy") && entry.contains("neither is renamed"),
        "{entry}"
    );
}

#[test]
fn test_the_ports_own_cases_of_a_file_that_gives_no_entry_are_named() {
    let (prose, _) = table();
    let finished = prose.split("Finished:").nth(1).unwrap();
    let finished = finished.split("Backups:").next().unwrap();
    for part in [
        "as in the reference for the first two",
        "over its size limit",
        "the opening rule refuses",
        "the port's own cases",
    ] {
        assert!(finished.contains(part), "finished lacks {part}");
    }
}
