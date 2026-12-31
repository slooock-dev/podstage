//! The exact frame rate of a ticket: from the request to the streamer's
//! prepare and into the ticket, and left out for a streamer that does not
//! take it.

use super::*;

fn at(fps: u32, millihz: Option<u32>) -> StreamRequest {
    let mut req = ask("stream-a");
    req.mode.fps = fps;
    req.fps_millihz = millihz;
    req
}

/// What the last prepare and the ticket carry.
fn sent(s: &Scene, device: &Device, req: StreamRequest) -> (Option<u32>, Option<u32>) {
    let t = ticket(s, device, req).unwrap();
    let prepare = prepares(s, 0).pop().unwrap();
    assert_eq!(prepare.mode.fps, t.mode.fps);
    (prepare.mode.fps_millihz, t.fps_millihz)
}

#[test]
fn test_an_exact_rate_reaches_the_streamer_and_the_ticket() {
    covers!("F-TKT-01");
    let s = running(23000);
    let deck = signed_in(&s, "steamdeck");
    for (fps, millihz) in [(60, 59_940), (120, 119_880), (24, 23_976), (60, 60_001)] {
        let both = (Some(millihz), Some(millihz));
        assert_eq!(sent(&s, &deck, at(fps, Some(millihz))), both, "{millihz}");
    }
    // A whole rate travels as `fps` alone, asked or not.
    for (fps, millihz) in [(60, None), (60, Some(60_000)), (144, Some(144_000))] {
        assert_eq!(sent(&s, &deck, at(fps, millihz)), (None, None), "{fps}");
    }
}

#[test]
fn test_a_rate_that_is_no_exact_form_of_fps_is_refused() {
    covers!("F-TKT-07");
    let s = running(23200);
    let deck = signed_in(&s, "steamdeck");
    for (fps, millihz) in [
        (60, 0),
        (60, 59_000),
        (60, 60_500),
        (59, 59_940),
        (60, u32::MAX),
        (1, 999),
        (1000, 1_000_400),
    ] {
        let e = ticket(&s, &deck, at(fps, Some(millihz))).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{fps} {millihz}: {e}");
        assert!(e.extra["fields"]["mode"].is_string(), "{e:?}");
    }
    assert!(prepares(&s, 0).is_empty());
}

#[test]
fn test_the_page_bounds_hold_for_the_exact_rate() {
    covers!("F-BRS-05");
    let s = running(23400);
    let tablet = signed_in(&s, "tablet");
    let page = |fps, millihz| {
        let mut req = at(fps, Some(millihz));
        req.kind = StreamKind::Browser;
        play::stream_ticket(&s.ctx, Caller::Device(tablet.id.clone()), req, AT, FROM)
    };
    for (fps, millihz) in [(240, 240_400), (10, 9_600)] {
        let e = page(fps, millihz).unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{millihz}: {e}");
    }
    page(60, 59_940).expect("a fraction inside the bounds");
    // The stream page starts at whole rates: none is promised to it.
    let browsers = s.streamers.lock().unwrap()[0].browsers();
    assert_eq!(browsers[0].mode.fps_millihz, None);
}

#[test]
fn test_a_streamer_from_before_the_exact_rate_gets_whole_ones() {
    covers!("F-TKT-01");
    let s = running(23600);
    let deck = signed_in(&s, "steamdeck");
    let _streamer = restream(&s, |o| Options {
        whole_rates_only: true,
        ..o
    });
    let t = ticket(&s, &deck, at(60, Some(59_940))).unwrap();
    assert_eq!((t.mode.fps, t.fps_millihz), (60, None));
    let prepare = _streamer.prepares().pop().unwrap();
    assert_eq!((prepare.mode.fps, prepare.mode.fps_millihz), (60, None));
}
