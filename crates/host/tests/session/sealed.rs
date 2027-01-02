//! A client that takes encrypted streams alone.

use podstage_testkit::covers;

use super::harness::{Harness, prepare_line};

/// The launch and every resume say whether the client takes encrypted
/// streams alone: a Moonlight client that resumes asks as it likes.
#[test]
fn prepare_names_a_client_that_takes_encrypted_streams_alone() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let sealed = |id, device| {
        let line = prepare_line(id, device, None);
        line.replacen('{', r#"{"sealed":true,"#, 1)
    };
    assert_eq!(c.ask(&sealed(2, "steamdeck"))["ok"], true);
    assert_eq!(c.ask(&sealed(3, "steamdeck"))["resumed"], true);
    assert_eq!(h.prepare(&mut c, 4, "steamdeck")["resumed"], true);
    let book = h.engine.book();
    assert!(book.launches[0].sealed);
    let resumes: Vec<bool> = book.resumes.iter().map(|r| r.sealed).collect();
    assert_eq!(resumes, [true, false]);
}
