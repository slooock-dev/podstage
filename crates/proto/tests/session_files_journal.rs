//! The journal rule (R-PFX-07): a path in switch.json or a finished journal
//! is a claim. The head note states it as a table, one row per field: what
//! the host computes and how the file's value is used. The values of the
//! rows are compared with the types in `session_files_journal_values.rs`.

use std::collections::BTreeSet;

#[path = "session_files/common.rs"]
mod common;

use common::{contract, journal_row as row, journal_table as table, label, note};

/// Where the task that ports the pin reads it.
const MAPPING: &str = "The host's own reading of the sandbox Steam's tool mapping is input a \
                       session writes: only a name of that form is taken from it.";

#[test]
fn test_the_journal_rule_has_a_row_for_every_field() {
    let c = contract();
    let at = c
        .notes
        .iter()
        .position(|n| n.starts_with(common::JOURNAL_RULE))
        .unwrap();
    assert!(c.notes[at - 1].starts_with("Roots (normative)"));
    let (_, rows) = table();
    let fields: BTreeSet<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(fields.len(), rows.len(), "a field has one row");
    let want: BTreeSet<&str> = c.objects["SwitchFile"]
        .fields
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(fields, want);
}

#[test]
fn test_the_host_computes_one_folder_per_game_and_sandbox() {
    let (prose, rows) = table();
    for part in [
        "from the config as it is when the step runs",
        "nothing else",
        "the game's own prefix folder in sandbox n",
        "`Games/umu/podstage-<game>` for umu",
        "never the whole `Games/umu`",
        "U(n): for a game of kind umu",
        "one folder directly in `Games/umu`",
        "none of U(n)",
        "`DATA_DIR/games/<game>/prefix`",
        "`DATA_DIR/saves/<n>/<game>`",
        "`DATA_DIR/saves/_shared/<game>`",
        "`DATA_DIR/own/<n>/<game>`",
        "not below `Games/umu`",
        "for a detach only",
        "the desktop folder the config names",
        ".backup-T",
        "prefix.replaced-T",
        "<game>.replaced-T",
        "shown there or hidden",
    ] {
        assert!(prose.contains(part), "computed folders lack {part}");
    }
    assert!(!prose.contains("each sandbox's Games/umu"), "{prose}");
    let (computed, used) = row(&rows, "own");
    assert!(computed.contains("O(n)"), "{computed}");
    assert!(
        used.contains("directly in") && used.contains("one level deep"),
        "{used}"
    );
    let (computed, used) = row(&rows, "source");
    assert!(
        computed.contains("P(sandbox)") && computed.contains("detach: D"),
        "{computed}"
    );
    // The survey's checks are the move's of a to_shared; a detach has its
    // own, and its source is never moved.
    for part in [
        "to_shared",
        "switch.py:60-100, 31-45",
        "switch.py:210-212",
        "switch.py:615-621",
        "only read",
        "to_parallel, carry: absent",
    ] {
        assert!(used.contains(part), "source lacks {part}: {used}");
    }
    let (_, used) = row(&rows, "method");
    for part in [
        "detach: copy or empty only",
        "rename refuses the file",
        "switch.py:634",
        "steps.py:74-89",
    ] {
        assert!(used.contains(part), "method lacks {part}: {used}");
    }
    let (computed, used) = row(&rows, "copier");
    assert!(computed.contains("prefix.partial-") && computed.contains("one level deep"));
    assert!(used.contains("no process is signalled"), "{used}");
}

#[test]
fn test_a_path_must_equal_a_computed_folder_its_row_admits() {
    let (prose, rows) = table();
    for part in [
        "8 digits, T, 6 digits, Z",
        "any other stamp refuses the file",
        "`..`",
        "refused before any comparison",
        "equals, as text",
        "its row admits",
        "in the host's spelling of that folder",
        "D as the plan resolves it (switch.py:615, 633)",
        "No path read from the file is resolved",
        "how deep",
        "no link followed",
    ] {
        assert!(prose.contains(part), "the comparison lacks {part}");
    }
    // No check of the home's spelling before the comparison: D is written
    // resolved, in the spelling the host's own folders may not have.
    assert!(!prose.contains("spells the home the other way"), "{prose}");
    for field in [
        "source",
        "replaced",
        "vault_replaced",
        "others",
        "kept",
        "vaults",
        "roots",
        "new_root",
        "aside",
    ] {
        let (_, used) = row(&rows, field);
        assert!(used.contains("equal"), "{field}: {used}");
    }
    let (computed, used) = row(&rows, "game");
    assert!(computed.contains("folder the file lies in") && used.contains("refused"));
    for field in ["sandbox", "state_from"] {
        let (_, used) = row(&rows, field);
        assert!(used.contains("refuses the file"), "{field}: {used}");
    }
    let (_, used) = row(&rows, "sandbox");
    assert!(used.contains("a sandbox of the config"), "{used}");
}

#[test]
fn test_the_fields_that_are_no_paths_are_no_claims() {
    let (_, rows) = table();
    let (computed, used) = row(&rows, "own_files");
    assert!(computed.contains("not read from the journal"), "{computed}");
    assert!(
        used.contains("entry as it is then") && used.contains("no comparison"),
        "{used}"
    );
    let (_, used) = row(&rows, "save_sync");
    assert!(
        used.contains("choice") && used.contains("typed") && used.contains("no claim"),
        "{used}"
    );
    let (computed, used) = row(&rows, "pin");
    assert!(
        computed.contains("never compared with a recomputation"),
        "{computed}"
    );
    for part in [
        "tool name",
        "no `/`",
        "`..`",
        "compat_tool at use",
        "steps.py:225-243",
        "`<pin>/version`",
        "steps.py:365-366",
        // A to_parallel, the one journal a session can plant, sets no tool.
        "a to_parallel's commit reads none",
        MAPPING,
    ] {
        assert!(used.contains(part), "pin lacks {part}");
    }
    assert!(!used.contains("at the commit,"), "{used}");
}

#[test]
fn test_the_check_runs_at_use_and_moves_wait_for_the_sessions() {
    let (prose, _) = table();
    for part in [
        "When: a field is compared when a step or a reader uses it",
        "not only when the file is read",
        "only while no session runs that binds a folder it touches",
        "and no sandbox Steam is open on the desktop",
        "session.py:152-157",
        "The reference's guard is stronger",
        "guard.py:60-72",
        "switch.py:220-233",
        "switch.py:273-286",
    ] {
        assert!(prose.contains(part), "When lacks {part}");
    }
    // The open Steam is part of the rule, not only of the reference's guard.
    let rule = prose
        .split("The reference's guard is stronger")
        .next()
        .unwrap();
    assert!(rule.contains("no sandbox Steam is open on the desktop"));
}

#[test]
fn test_only_an_unfinished_switch_leaves_the_game_out() {
    let (prose, _) = table();
    for part in [
        "Unfinished:",
        "nothing is moved",
        "kept as it is",
        "left-out reason",
        "first field that failed",
        "until a person repairs or removes the file",
        // A switch goes on only from the prefix kind it starts from.
        "switch.py:201-212",
        "only a to_parallel goes on",
        "Finished:",
        "at commit whose change the config already holds",
        "journal.py:351-370",
        "proves nothing",
        "logs it",
        "journal.py:146-154",
        "never left out for it",
    ] {
        assert!(prose.contains(part), "lacks {part}");
    }
    let c = contract();
    // What carries the left-out reason to a person: text, no code.
    for part in [
        "text without a code",
        "`reason` of the game's record in games.json",
        "startable false",
        "empty reason_code",
        "sessionfiles.py:123-126",
        "session.py:265-267",
        "`left_out`",
        "GameAppearance",
    ] {
        assert!(prose.contains(part), "the reason's carrier lacks {part}");
    }
    let game = note(&c, "ManifestGame");
    assert!(
        game.contains("left out") && game.contains("empty reason_code"),
        "{game}"
    );
    assert_eq!(
        c.enums["ReasonCode"],
        ["", "bad_args", "proton_missing", "needs_big_picture"],
        "no code the reference does not write"
    );
    let unparsable = label(note(&c, "JournalFile"), "Unparsable:").unwrap();
    assert!(
        unparsable.contains("skipped") && unparsable.contains("proves nothing"),
        "{unparsable}"
    );
    assert!(!unparsable.contains("may not be deleted"), "{unparsable}");
}

#[test]
fn test_backups_are_acted_on_only_in_the_games_own_parents() {
    let (prose, _) = table();
    for part in [
        "acted on (sized, set aside, deleted) only when",
        "equals, as text, P(n) or U(n) of a sandbox of the config",
        "T being any stamp of the form",
        "cleanup.py:105-110",
        "directly in one of their parents",
        // Nothing no writer lists.
        "S and SV themselves are no backup",
        // What the reference does with an entry, and how one leaves the list.
        "dropped from the list by its deletion",
        "cleanup.py:147-148, 212-215",
        "stays listed",
        "shown as not checked, never as not found",
        "never sized, never deleted",
        "drops the entry only when the path is absent there",
        "`backup_kept`",
        "is junk and is dropped",
        "never under left out",
        "former appid",
        "A sandbox rename keeps the HOME",
        "core/actions/sandboxes.py:365",
        "sandbox removed",
        "left the config",
        "cleanup.py:132-218",
    ] {
        assert!(prose.contains(part), "backups lack {part}");
    }
    let backups = prose.split("Backups:").nth(1).unwrap();
    let backups = backups.split("Reach:").next().unwrap();
    assert!(!backups.contains("P(n), S or SV"), "{backups}");
    assert!(!backups.contains("kept in the list"), "{backups}");
    let c = contract();
    let guard = label(note(&c, "BackupsFile"), "Guard:").unwrap_or("");
    for part in ["R-PFX-07", "P(n) or U(n)", "not checked", "drops it"] {
        assert!(
            guard.contains(part),
            "BackupsFile guard lacks {part}: {guard}"
        );
    }
    assert!(!guard.contains("kept in the list"), "{guard}");
}

#[test]
fn test_a_reader_that_only_protects_takes_every_entry() {
    let (prose, rows) = table();
    let finished = prose.split("Finished:").nth(1).unwrap();
    let finished = finished.split("Backups:").next().unwrap();
    for part in [
        // Who acts.
        "Readers that act",
        "cleanup.py:114-121",
        "carry.py:234-235",
        "only when it passes its row",
        // A sandbox rename keeps the HOME: the proof holds by value.
        "for any sandbox of the config",
        "the sandbox key is not compared",
        "core/actions/sandboxes.py:365",
        // Who only protects, and from which entries.
        "Readers that only protect",
        "the taken set",
        "every path of every other game's backups.json",
        "journal.py:260-278",
        "the kept set",
        "journal.py:336-348",
        "seed.py:130-133",
        "carry.py:271-273",
        "every text value at those places counts",
        "journal.py:157-160",
        "a failing entry never frees a folder",
        // How both files are read for them: also a journal the checks refuse.
        "of a journal the checks above refuse",
        "entry by entry and not through its type",
        "every text value of `others` and `kept`",
        "journal.py:225-229",
        "protects nothing and is logged",
    ] {
        assert!(finished.contains(part), "readers lack {part}");
    }
    for (field, parts) in [
        ("source", &["taken set", "any sandbox of the config"][..]),
        ("others", &["taken set", "any sandbox of the config"][..]),
        ("kept", &["kept set", "any value counts"][..]),
    ] {
        let (_, used) = row(&rows, field);
        for part in parts {
            assert!(used.contains(part), "{field} lacks {part}: {used}");
        }
    }
    let c = contract();
    let journal = label(note(&c, "JournalFile"), "Guard:").unwrap();
    assert!(
        journal.contains("only protects") && journal.contains("every text value"),
        "{journal}"
    );
}

#[test]
fn test_no_field_reaches_another_games_folders() {
    let (prose, rows) = table();
    let reach = prose.split("Reach:").nth(1).unwrap();
    let reach = format!("Reach:{reach}");
    for part in [
        "Reach:",
        "no field names a vault or an own copy of another game",
        "could not name",
        // The folders two games compute, and what protects the other game.
        "one shortcut appid",
        "games.py:16-35",
        "journal.py:261-262",
        "the same GAMEID",
        "umu-default",
        "`podstage-<other id>`",
        "gamepaths.py:281-284",
        "switch.py:31-45, 60-100",
        "cleanup.py:199-204, 73-91",
        "U(n) moves only while the game is alone in it",
        "P(n) is renamed only while no other game of the config runs in it",
        "U(n) only while the game is alone in it",
        // What no rule knows, said aloud.
        "umu-run started in the sandbox without podstage",
        "cleanup.py:99-101",
        "keeps a folder where it is and nothing more",
    ] {
        assert!(reach.contains(part), "reach lacks {part}");
    }
    assert!(
        !reach.contains("The one folder two games can share"),
        "{reach}"
    );
    // The config does not say which umu game holds a prefix in umu-run's
    // default folder: the rule that protects it asks no mark.
    let computed = prose.split("Computed:").nth(1).unwrap();
    let computed = computed.split("Checks:").next().unwrap();
    for part in [
        "U(n) is not this game's alone",
        "0.10.5 design 6.13",
        "A game is alone in U(n) when no other game of the config, shown or hidden, \
         computes that folder as its P(n), its U(n) or an aside name of its P(n), and no other \
         game of the config runs in it",
        "the kind a row names is the entry's kind in the config",
    ] {
        assert!(computed.contains(part), "computed lacks {part}");
    }
    let (_, used) = row(&rows, "source");
    assert!(
        used.contains("for U(sandbox) the game is alone in it"),
        "{used}"
    );
    let backups = prose.split("Backups:").nth(1).unwrap();
    assert!(
        backups.contains("for U(n) the game is alone in it"),
        "{backups}"
    );
    // A set-aside never renames a folder another game runs in.
    let (_, used) = row(&rows, "aside");
    for part in ["cleanup.py:73-91", "is not renamed", "stays listed there"] {
        assert!(used.contains(part), "aside lacks {part}: {used}");
    }
}

#[test]
fn test_the_port_reads_the_rule_where_it_ports() {
    let c = contract();
    for o in ["SwitchFile", "JournalFile"] {
        let guard = label(note(&c, o), "Guard:").unwrap_or("");
        assert!(
            guard.contains("R-PFX-07") && guard.contains("claim"),
            "{o}: {guard}"
        );
    }
    let guard = label(note(&c, "SwitchFile"), "Guard:").unwrap();
    assert!(guard.contains(MAPPING), "{guard}");
    let rust = include_str!("../src/session_files/prefix.rs");
    let doc: String = rust
        .split("pub struct SwitchFile")
        .next()
        .unwrap()
        .rsplit("/// `switch.json`")
        .next()
        .unwrap()
        .into();
    assert!(
        doc.contains("`sandbox`") && doc.contains("`state_from`"),
        "{doc}"
    );
    assert!(
        rust.replace("\n    /// ", " ").contains(MAPPING),
        "the pin field's doc"
    );
    // The entry the prefix move port's tests cite with covers!.
    let features = include_str!("../../../contracts/features.toml");
    let entry = features
        .split("[[feature]]")
        .find(|e| e.contains("id = \"R-PFX-07\""))
        .expect("R-PFX-07 in contracts/features.toml");
    assert!(entry.contains("task = \"C13\"") && entry.contains("status = \"done\""));
}
