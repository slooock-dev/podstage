//! A batch's copy of a desktop prefix that fails or is refused after the
//! in-place write (R-GAM-24): a refusal before the copy began withdraws
//! the entry, a failure keeps it in place with `prefix_not_copied`.

use std::cell::Cell;
use std::rc::Rc;

use podstage_core::config::PrefixMode;
use podstage_core::fsx;
use podstage_core::ops::games;
use podstage_proto::api::{BatchResult, NoteCode};
use podstage_testkit::covers;

use super::common::*;
use super::desk::*;

/// Fails the `n`-th write step after the first prefix guard of this
/// thread: the copy's own steps, the batch's write before it untouched.
pub fn fail_after_guard(n: u32) {
    let armed = Rc::new(Cell::new(false));
    fsx::failpoint::set_hook(move |name, _| {
        if name == "prefix global" && !armed.get() {
            armed.set(true);
            fsx::failpoint::arm(n);
        }
    });
}

/// A desktop with Example Game started, its copy failed at the `n`-th
/// step: the world, the desktop, the result, whether the failure fired.
fn failed_copy(n: u32) -> (Fix, Desk, BatchResult, bool) {
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    fail_after_guard(n);
    let req = batch(&[(EXAMPLE_ID, "shared")], &[]);
    let res = games::batch_add(&f.ctx(), local(), req, &Quiet);
    let fired = !fsx::failpoint::pending();
    fsx::failpoint::disarm();
    (f, d, res.unwrap(), fired)
}

/// The copy of example-game began and did not finish: its journal is
/// there, not done.
fn begun(f: &Fix) -> bool {
    exists(&f.game_dir("example-game").join("switch.json"))
        && f.switch_json("example-game")["step"] != "done"
}

/// The entry stayed in place with the note, and Detach finishes the copy.
fn kept_and_finished(f: &Fix, d: &Desk, res: &BatchResult, n: u32) {
    assert_eq!(res.added_items.len(), 1, "step {n}: {res:?}");
    assert!(res.skipped.is_empty(), "step {n}: {res:?}");
    let note = res
        .notes
        .iter()
        .find(|x| x.code == NoteCode::PrefixNotCopied)
        .unwrap_or_else(|| panic!("step {n}: {res:?}"));
    assert!(note.detail.contains("run Detach again"), "{note:?}");
    // One sentence with its values: the reader never splits it at ';'.
    let worded = note.note.as_ref().expect("a note");
    assert_eq!(
        worded.key,
        "added in place as '{id}'; prefix not copied: {why}; run Detach again"
    );
    assert_eq!(worded.params["id"], "example-game");
    let g = raw(f, "example-game");
    assert_eq!(g.desktop_appid, EXAMPLE_ID);
    let id = gid("example-game");
    games::detach(&f.ctx(), local(), &id, &Quiet).unwrap();
    assert_eq!(f.mode("example-game"), PrefixMode::Shared, "step {n}");
    assert_eq!(marker(&f.s("example-game")).as_deref(), Some("desktop"));
    assert_eq!(
        marker(&d.compatdata(EXAMPLE_ID)).as_deref(),
        Some("desktop")
    );
    assert!(!begun(f), "step {n}: the journal stayed open");
}

#[test]
fn test_a_copy_that_fails_after_its_journal_keeps_the_entry() {
    covers!("R-GAM-24", "T-GAM-35");
    for n in 1..200 {
        let (f, d, res, fired) = failed_copy(n);
        assert!(fired, "the copy ended before any step after its journal");
        if !begun(&f) {
            continue;
        }
        kept_and_finished(&f, &d, &res, n);
        return;
    }
    panic!("no step after the journal");
}

#[test]
fn test_a_failure_before_the_journal_keeps_the_entry() {
    covers!("R-GAM-24");
    // Each write step from the guard to the journal: the appid carry's
    // record, the journal itself. A failure is no refusal: the entry stays.
    let mut seen = 0;
    for n in 1..200 {
        let (f, d, res, fired) = failed_copy(n);
        assert!(fired, "the copy ended before its journal");
        if begun(&f) {
            break;
        }
        kept_and_finished(&f, &d, &res, n);
        seen += 1;
    }
    assert!(seen > 0, "no step before the journal");
}

#[test]
fn test_a_refusal_after_the_copy_began_keeps_the_entry() {
    covers!("R-GAM-24", "T-GAM-35");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    // Under the copy's guard a stopped change of the game turns up: the
    // copy is refused (`move_unfinished`) with a journal that names it.
    let journal = f.game_dir("example-game").join("switch.json");
    fsx::failpoint::set_hook({
        let journal = journal.clone();
        move |name, _| {
            if name == "prefix global" && !journal.exists() {
                std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
                std::fs::write(&journal, "{not json").unwrap();
            }
        }
    });
    let req = batch(&[(EXAMPLE_ID, "shared")], &[]);
    let res = games::batch_add(&f.ctx(), local(), req, &Quiet).unwrap();
    fsx::failpoint::disarm();
    assert!(exists(&journal), "the hook never ran");
    // Withdrawn, the entry would be gone while its journal still names it.
    assert_eq!(res.added_items.len(), 1, "{res:?}");
    assert!(res.skipped.is_empty(), "{res:?}");
    assert!(
        res.notes
            .iter()
            .any(|x| x.code == NoteCode::PrefixNotCopied),
        "{res:?}"
    );
    assert_eq!(raw(&f, "example-game").prefix_mode, PrefixMode::Desktop);
}
