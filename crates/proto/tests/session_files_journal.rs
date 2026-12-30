//! The journal rule (R-PFX-07): a path in switch.json or a finished journal
//! is a claim. The head note states it as a table, one row per field: what
//! the host computes and how the file's value is used. The values of the
//! rows are compared with the types in `session_files_journal_values.rs`; the
//! behaviour is tested in `crates/core/tests/prefix/`.

use std::collections::BTreeSet;

#[path = "session_files/common.rs"]
mod common;

use common::{contract, journal_table as table};

#[test]
fn test_the_journal_rule_has_a_row_for_every_field() {
    let c = contract();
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

/// A game left out by an unfinished switch carries text, no reason code.
#[test]
fn test_the_reason_codes_are_the_ones_0_10_writes() {
    assert_eq!(
        contract().enums["ReasonCode"],
        ["", "bad_args", "proton_missing", "needs_big_picture"]
    );
}
