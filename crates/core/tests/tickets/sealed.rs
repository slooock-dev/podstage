//! The ticket's word on the picture's cipher, the running streamer's own,
//! and the client's that it takes no stream without.

use super::*;

/// The session's streamer decides, not the service's version: one from
/// before the cipher can still run under a new service, and a promise it
/// does not keep would end every stream.
#[test]
fn test_the_ticket_promises_the_cipher_its_streamer_offers() {
    covers!("F-TKT-01");
    let s = running(23900);
    let deck = signed_in(&s, "steamdeck");
    assert!(ticket(&s, &deck, ask("stream-a")).unwrap().sealed);

    let _older = restream(&s, |o| Options { older: true, ..o });
    assert!(!ticket(&s, &deck, ask("stream-a")).unwrap().sealed);
}

/// A client that takes encrypted streams alone: the streamer hears it with
/// the launch and with each resume, and one that does not know the key is
/// not asked. Every other client's `prepare` is the one of before.
#[test]
fn test_a_sealed_client_reaches_a_streamer_that_takes_it() {
    covers!("F-TKT-01");
    let s = running(25700);
    let deck = signed_in(&s, "steamdeck");
    let sent = |streamer: Option<&Streamer>, sealed| {
        let req = StreamRequest {
            sealed,
            ..ask("stream-a")
        };
        ticket(&s, &deck, req).unwrap();
        let prepares = streamer.map_or_else(|| prepares(&s, 0), Streamer::prepares);
        prepares.last().expect("a prepare").sealed
    };
    let said = [true, true, false].map(|sealed| sent(None, sealed));
    assert_eq!(said, [true, true, false]);

    let older = restream(&s, |o| Options { older: true, ..o });
    assert!(!sent(Some(&older), true));
}
