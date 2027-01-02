//! A client with a Guide button of its own.

use podstage_testkit::covers;

use super::harness::{Harness, prepare_line};

/// The launch and every resume say whether the client has a Guide button of
/// its own: a Moonlight client that resumes gets the Select rule back.
#[test]
fn prepare_names_a_client_with_its_own_guide() {
    covers!("F-HST-08");
    let h = Harness::start(60);
    let mut c = h.greeted();
    let own = |id, device| {
        let line = prepare_line(id, device, None);
        line.replacen('{', r#"{"own_guide":true,"#, 1)
    };
    assert_eq!(c.ask(&own(2, "steamdeck"))["ok"], true);
    assert_eq!(c.ask(&own(3, "steamdeck"))["resumed"], true);
    assert_eq!(h.prepare(&mut c, 4, "steamdeck")["resumed"], true);
    let book = h.engine.book();
    assert!(book.launches[0].own_guide);
    let resumes: Vec<bool> = book.resumes.iter().map(|r| r.own_guide).collect();
    assert_eq!(resumes, [true, false]);
}
