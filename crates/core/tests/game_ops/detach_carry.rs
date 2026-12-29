//! The appid carry of a detach (R-GAM-21): run under the detach's
//! guard before the copy, its failure refuses the detach with nothing
//! moved, a resumed detach runs none. A game in the desktop's prefix moves
//! no folder in a carry; its record takes the new appid.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_core::config::PrefixMode;
use podstage_core::fsx;
use podstage_core::ops::games;
use podstage_testkit::covers;
use serde_json::{Value, json};

use crate::common::*;
use crate::copied::fail_after_guard;
use crate::desk::*;
use crate::world::{record, write_record};

/// Example Game added in place; stream-a's record names a stale appid for
/// it. The world, the desktop and the game's appid now.
fn in_place() -> (Fix, Desk, u32) {
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    let res = games::batch_add(
        &f.ctx(),
        local(),
        batch(&[(EXAMPLE_ID, "desktop")], &[]),
        &Quiet,
    )
    .unwrap();
    assert_eq!(res.added_items.len(), 1, "{res:?}");
    write_record(&f, "stream-a", &json!({"example-game": 12345}));
    let now = f.game("example-game").appid();
    (f, d, now)
}

#[test]
fn test_detach_carries_before_the_copy() {
    covers!("F-GAC-11", "R-GAM-21");
    let (f, d, now) = in_place();
    let desk = d.compatdata(EXAMPLE_ID);
    // The record as the copy, its journal begun, first walks the desktop's
    // folder.
    let seen: Rc<RefCell<Option<Value>>> = Rc::default();
    let at = f
        .home("stream-a")
        .join(".local/share/podstage/game-appids.json");
    let journal = f.game_dir("example-game").join("switch.json");
    fsx::failpoint::set_hook({
        let seen = seen.clone();
        let desk = desk.clone();
        move |name, p| {
            if name == "walk" && p.starts_with(&desk) && journal.exists() && seen.borrow().is_none()
            {
                let text = std::fs::read_to_string(&at).unwrap();
                *seen.borrow_mut() = Some(serde_json::from_str(&text).unwrap());
            }
        }
    });
    let r = games::detach(&f.ctx(), local(), &gid("example-game"), &Quiet);
    fsx::failpoint::disarm();
    r.unwrap();
    let carried = json!({"example-game": now});
    assert_eq!(seen.borrow().as_ref(), Some(&carried));
    assert_eq!(record(&f, "stream-a"), carried);
    assert_eq!(f.mode("example-game"), PrefixMode::Shared);
}

#[test]
fn test_a_failed_carry_refuses_the_detach_and_nothing_moves() {
    covers!("F-GAC-11", "R-GAM-21");
    let (f, d, _) = in_place();
    let desk = tree(&d.compatdata(EXAMPLE_ID));
    fail_after_guard(1);
    let e = games::detach(&f.ctx(), local(), &gid("example-game"), &Quiet);
    fsx::failpoint::disarm();
    let e = e.unwrap_err();
    assert!(
        e.detail.contains("did not move to its new shortcut id"),
        "{e:?}"
    );
    assert_eq!(f.mode("example-game"), PrefixMode::Desktop);
    assert!(!exists(&f.s("example-game")));
    assert!(!exists(&f.game_dir("example-game").join("switch.json")));
    assert_eq!(record(&f, "stream-a"), json!({"example-game": 12345}));
    assert_eq!(tree(&d.compatdata(EXAMPLE_ID)), desk);
}

#[test]
fn test_a_resumed_detach_carries_nothing() {
    covers!("F-GAC-11", "R-GAM-21");
    for n in 1..200 {
        let (f, _d, _) = in_place();
        fail_after_guard(n);
        let r = games::detach(&f.ctx(), local(), &gid("example-game"), &Quiet);
        let fired = !fsx::failpoint::pending();
        fsx::failpoint::disarm();
        assert!(fired, "the detach ended before its journal");
        let journal = f.game_dir("example-game").join("switch.json");
        if r.is_ok() || !exists(&journal) || f.switch_json("example-game")["step"] == "done" {
            continue;
        }
        // Stopped after its journal: the run that finishes it carries
        // nothing. A carry would write the record without the id no game
        // has any more.
        let kept = json!({"example-game": 12345, "removed-game": 777});
        write_record(&f, "stream-a", &kept);
        games::detach(&f.ctx(), local(), &gid("example-game"), &Quiet).unwrap();
        assert_eq!(f.mode("example-game"), PrefixMode::Shared);
        assert_eq!(record(&f, "stream-a"), kept);
        return;
    }
    panic!("no step after the journal");
}
