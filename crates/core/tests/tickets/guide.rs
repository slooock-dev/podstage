//! A client with a Guide button of its own: the ticket's prepare turns the
//! Select rule off, and says nothing to a streamer that does not take it.

use super::*;

#[test]
fn test_an_own_guide_reaches_a_streamer_that_takes_it() {
    covers!("F-TKT-01");
    let s = running(23800);
    let deck = signed_in(&s, "steamdeck");
    let sent = |own_guide| {
        let req = StreamRequest {
            own_guide,
            ..ask("stream-a")
        };
        ticket(&s, &deck, req).unwrap();
        prepares(&s, 0).pop().unwrap().own_guide
    };
    // The next ticket of a device without one brings the rule back.
    assert_eq!([sent(true), sent(false)], [true, false]);

    let older = restream(&s, |o| Options { older: true, ..o });
    let req = StreamRequest {
        own_guide: true,
        ..ask("stream-a")
    };
    ticket(&s, &deck, req).unwrap();
    assert!(!older.prepares().pop().unwrap().own_guide);
}
