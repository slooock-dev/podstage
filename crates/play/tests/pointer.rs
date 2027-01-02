//! The session's cursor as the client's own pointer: what is asked, what of
//! a host's answer is read, and which way the mouse goes.

use podstage_play::conn::Session;
use podstage_play::cursor::{self, ASK, Image, LEAVE, Look, Message, State};
use podstage_play::ffi::Callbacks;
use podstage_play::pointer::{ANSWER_MS, Hand, Mode, Pointer, SETTLE_MS, Shows};
use podstage_play::video::Ffmpeg;
use podstage_testkit::covers;

/// A look of `kind` with what follows its head.
fn look(version: u8, kind: u8, id: u32, rest: &[u8]) -> Vec<u8> {
    let mut b = vec![version, kind, 0, 0];
    b.extend(id.to_le_bytes());
    b.extend(rest);
    b
}

/// An image's body: size, hot spot, format 1 at 100 %, `original` from
/// version 2 on, then a clear pixel for each.
fn image(id: u32, size: (u16, u16), hot: (u16, u16), original: Option<(u16, u16)>) -> Vec<u8> {
    let mut rest = Vec::new();
    for n in [size.0, size.1, hot.0, hot.1] {
        rest.extend(n.to_le_bytes());
    }
    rest.extend([1, 0, 100, 0]);
    for n in original.iter().flat_map(|o| [o.0, o.1]) {
        rest.extend(n.to_le_bytes());
    }
    rest.resize(
        rest.len() + usize::from(size.0) * usize::from(size.1) * 4,
        0,
    );
    look(1 + u8::from(original.is_some()), 3, id, &rest)
}

fn state(flags: u8, at: (u16, u16), sequence: u32, clip: [u16; 4]) -> Vec<u8> {
    let mut b = vec![2, flags];
    b.extend(at.0.to_le_bytes());
    b.extend(at.1.to_le_bytes());
    b.extend([0, 0]);
    b.extend(sequence.to_le_bytes());
    for n in clip {
        b.extend(n.to_le_bytes());
    }
    b
}

/// The three messages, as the stream library's `Request::parse` takes the
/// first and its `CursorShapes` writes the others.
#[test]
fn test_the_request_and_every_answer_read_as_the_host_writes_them() {
    covers!("F-PLY-13");
    assert_eq!((cursor::REQUEST, ASK), (0x5540, [2, 1, 127, 0, 3]));
    assert_eq!(LEAVE, [2, 0, 0, 0, 0]);

    let read = |body: &[u8]| cursor::read(0x5541, body);
    let is = |look| Some(Message::Look(look));
    assert_eq!(read(&look(1, 0, 0, &[])), is(Look::Hidden));
    assert_eq!(read(&look(1, 1, 0, &[])), is(Look::Default));
    assert_eq!(read(&look(1, 2, 7, &[])), is(Look::Again(7)));
    let of = |size, hot, original| Image {
        id: 0x0102_0304,
        size,
        hot,
        original,
        rgba: vec![0; usize::from(size.0) * usize::from(size.1) * 4],
    };
    assert_eq!(
        read(&image(0x0102_0304, (24, 32), (3, 31), None)),
        is(Look::Image(of((24, 32), (3, 31), (24, 32))))
    );
    assert_eq!(
        read(&image(0x0102_0304, (127, 64), (0, 0), Some((254, 128)))),
        is(Look::Image(of((127, 64), (0, 0), (254, 128))))
    );
    let edge = image(1, (127, 127), (0, 0), Some((1024, 1024)));
    assert_eq!(edge.len(), cursor::MAX_BODY, "the longest body");
    assert!(read(&edge).is_some());

    let read = |body: &[u8]| cursor::read(0x5542, body);
    let seen = |visible, clip| {
        Some(Message::State(State {
            at: (300, 65535),
            visible,
            clip,
            sequence: 9,
        }))
    };
    let at = (300, 65535);
    assert_eq!(read(&state(1, at, 9, [0; 4])), seen(true, None));
    assert_eq!(read(&state(0, at, 9, [0; 4])), seen(false, None));
    let clip = [1, 2, 3, 4];
    assert_eq!(read(&state(3, at, 9, clip)), seen(true, Some(clip)));
}

#[test]
fn test_a_body_that_is_not_exactly_a_message_is_none() {
    covers!("F-PLY-13");
    let good = [
        (0x5541, look(1, 0, 0, &[])),
        (0x5541, look(1, 2, 7, &[])),
        (0x5541, image(1, (3, 2), (0, 0), None)),
        (0x5541, image(1, (3, 2), (0, 0), Some((6, 4)))),
        (0x5542, state(3, (1, 2), 3, [0; 4])),
    ];
    for (kind, body) in &good {
        assert!(cursor::read(*kind, body).is_some());
        for n in 0..body.len() {
            assert_eq!(cursor::read(*kind, &body[..n]), None, "{n} of {body:?}");
        }
        let long = [&body[..], &[0]].concat();
        assert_eq!(cursor::read(*kind, &long), None, "too long: {body:?}");
        for version in [0, 3, 255] {
            let mut other = body.clone();
            other[0] = version;
            assert_eq!(cursor::read(*kind, &other), None, "version {version}");
        }
        for other in [0x5540, 0x5543, 0] {
            assert_eq!(cursor::read(other, body), None);
        }
    }
    // Version 1 of the state is the one without a rectangle: never asked.
    assert_eq!(
        cursor::read(0x5542, &state(1, (1, 2), 3, [0; 4])[..12]),
        None
    );
    assert_eq!(cursor::read(0x5541, &look(1, 4, 0, &[])), None);
    assert_eq!(cursor::read(0x5541, &look(2, 0, 0, &[])), None);
}

#[test]
fn test_sizes_beyond_the_bounds_are_refused() {
    covers!("F-PLY-13");
    let read = |body: Vec<u8>| cursor::read(0x5541, &body);
    for (size, hot, original) in [
        ((0, 0), (0, 0), None),
        ((0, 8), (0, 0), None),
        ((128, 1), (0, 0), None),
        ((1, 128), (0, 0), Some((1, 1024))),
        ((8, 8), (8, 0), None),
        ((8, 8), (0, 8), None),
        ((8, 8), (0, 0), Some((7, 8))),
        ((8, 8), (0, 0), Some((8, 1025))),
        ((8, 8), (0, 0), Some((0, 0))),
    ] {
        let body = image(1, size, hot, original);
        assert_eq!(read(body), None, "{size:?} {hot:?} {original:?}");
    }
    // The sizes promise far more than there is: nothing is reserved for it.
    let mut lies = image(1, (1, 1), (0, 0), None);
    lies[8..12].copy_from_slice(&[0xff; 4]);
    assert_eq!(read(lies), None);
    let mut format = image(1, (1, 1), (0, 0), None);
    format[16] = 2;
    assert_eq!(read(format), None);
}

#[test]
fn test_an_image_is_as_large_as_the_picture_shows_it() {
    covers!("F-PLY-13");
    let (red, clear) = ([200, 0, 0, 255], [0, 0, 0, 0]);
    let of = |size, hot, original, rgba: Vec<[u8; 4]>| Image {
        id: 1,
        size,
        hot,
        original,
        rgba: rgba.concat(),
    };
    let two = of((2, 1), (1, 0), (2, 1), vec![red, clear]);
    let s = two.scaled(1.0);
    assert_eq!((s.size, s.hot), ((2, 1), (1, 0)));
    assert_eq!(s.rgba, two.rgba);
    let s = two.scaled(2.0);
    assert_eq!((s.size, s.hot), ((4, 2), (2, 0)));
    let row = [red, red, clear, clear].concat();
    assert_eq!(s.rgba, [&row[..], &row].concat());
    // Half covered: half the alpha, the colour stays.
    let s = two.scaled(0.5);
    assert_eq!((s.size, s.hot), ((1, 1), (0, 0)));
    assert_eq!(s.rgba, [200, 0, 0, 128]);
    // One the host shrunk comes back to its size.
    let s = of((2, 1), (1, 0), (4, 2), vec![red, red]).scaled(1.0);
    assert_eq!((s.size, s.hot), ((4, 2), (2, 0)));
    assert_eq!(s.rgba, red.repeat(8));
    // Never larger than a pointer may be, never nothing.
    let big = of((1, 2), (0, 1), (512, 1024), vec![red, red]);
    assert_eq!(big.scaled(3.0).size, (128, 256));
    assert_eq!(big.scaled(3.0).hot, (0, 128));
    assert_eq!(big.scaled(0.0).size, (1, 1));
}

const AT: (u16, u16) = (100, 200);

/// A pointer in [`Mode::Automatic`] and the host's side of it, on one clock.
struct Stream {
    p: Pointer,
    now: u64,
    sequence: u32,
}

impl Stream {
    fn new() -> Stream {
        Stream {
            p: Pointer::new(Mode::Automatic, true),
            now: 10_000,
            sequence: 0,
        }
    }

    /// The mouse moved, and the host answered with a cursor.
    fn asked() -> Stream {
        let mut s = Stream::new();
        s.mouse();
        assert_eq!(s.p.request(), Some(ASK));
        s.p.sent(Some(true));
        assert!(!s.p.free(), "movement until the answer is here");
        s.look(look(1, 1, 0, &[]));
        assert!(!s.p.free(), "a look without a state is no answer");
        s.state(1, AT);
        s
    }

    fn after(&mut self, ms: u64) {
        self.now += ms;
        self.p.turn(self.now);
    }

    fn mouse(&mut self) {
        self.p.used(true, self.now);
    }

    fn look(&mut self, body: Vec<u8>) {
        let m = cursor::read(0x5541, &body).expect("a look");
        self.p.heard(m, self.now);
    }

    fn state(&mut self, flags: u8, at: (u16, u16)) {
        self.clip(flags, at, [0; 4]);
    }

    fn clip(&mut self, flags: u8, at: (u16, u16), clip: [u16; 4]) {
        self.sequence = self.sequence.wrapping_add(1);
        let body = state(flags, at, self.sequence, clip);
        let m = cursor::read(0x5542, &body).expect("a state");
        self.p.heard(m, self.now);
    }
}

#[test]
fn test_the_rule_follows_the_cursor_and_waits_before_it_captures() {
    covers!("F-PLY-13");
    let (now, moving) = (5000, 10);
    for hand in [
        Hand::Captured,
        Hand::Free,
        Hand::Hiding(4999),
        Hand::Resting,
    ] {
        assert_eq!(hand.next(true, now, moving), Hand::Free, "at once");
    }
    assert_eq!(Hand::Captured.next(false, now, moving), Hand::Captured);
    assert_eq!(Hand::Free.next(false, now, moving), Hand::Hiding(now));
    let waits = Hand::Hiding(now);
    assert_eq!(waits.next(false, now + SETTLE_MS - 1, moving), waits);
    assert_eq!(waits.next(false, now + SETTLE_MS, moving), Hand::Captured);
    // Hidden while the mouse lay still: only a movement tells.
    assert_eq!(Hand::Free.next(false, now, 3000), Hand::Resting);
    assert_eq!(Hand::Resting.next(false, now, 60_000), Hand::Resting);
    assert_eq!(Hand::Resting.next(false, now, 0), Hand::Hiding(now));
}

#[test]
fn test_a_shown_cursor_is_pointed_with_and_a_hidden_one_captures() {
    covers!("F-PLY-13");
    let mut s = Stream::asked();
    assert!(s.p.free());
    assert_eq!(s.p.shows(), Shows::Arrow, "one without a picture");
    let place = s.p.place().expect("the cursor's place");
    assert!((place.0 - 100.0 / 65535.0).abs() < 1e-6 && place.1 > place.0);

    // A game hides it for a moment: nothing jumps.
    s.mouse();
    s.state(0, AT);
    assert_eq!(s.p.shows(), Shows::Nothing);
    s.after(SETTLE_MS - 1);
    assert!(s.p.free());
    s.state(1, AT);
    s.after(10 * SETTLE_MS);
    assert!(s.p.free());

    // It stays hidden: the mouse is captured without another movement.
    s.mouse();
    s.state(0, AT);
    s.after(SETTLE_MS);
    assert!(!s.p.free());
    // It comes back elsewhere, and the pointer starts there at once.
    s.after(5000);
    s.state(1, (65535, 0));
    assert!(s.p.free());
    assert_eq!(s.p.place(), Some((1.0, 0.0)));
    assert_eq!(s.p.request(), None, "asked once");
}

/// A locked pointer does not move and its app reads movement, whether the
/// cursor shows or not.
#[test]
fn test_a_locked_pointer_captures_and_a_confined_one_does_not() {
    covers!("F-PLY-13");
    let mut s = Stream::asked();
    s.clip(3, AT, [10, 10, 500, 500]);
    s.after(1000);
    assert!(s.p.free());
    s.mouse();
    s.clip(3, AT, [100, 200, 100, 200]);
    s.after(SETTLE_MS);
    assert!(!s.p.free());
}

/// The host hides a cursor at rest and shows it at the next movement: the
/// pointer keeps its place in between. The window may not even have it.
#[test]
fn test_a_cursor_hidden_at_rest_does_not_capture() {
    covers!("F-PLY-13");
    let mut s = Stream::asked();
    s.after(3000);
    s.state(0, AT);
    s.after(60_000);
    assert!(s.p.free());
    assert_eq!(s.p.shows(), Shows::Nothing);
    s.mouse();
    s.after(20);
    s.state(1, (101, 200));
    s.after(10 * SETTLE_MS);
    assert!(s.p.free());

    // A game hid it: the movement does not bring it back.
    s.after(3000);
    s.state(0, (101, 200));
    s.mouse();
    s.after(SETTLE_MS - 1);
    assert!(s.p.free());
    s.after(1);
    assert!(!s.p.free());
}

/// A finger, a trackpad of the session's Steam or the game moves the
/// cursor: the video shows it from there on, until the mouse moves again.
#[test]
fn test_a_cursor_something_else_moves_goes_back_into_the_video() {
    covers!("F-PLY-13");
    let mut s = Stream::asked();
    s.after(100);
    s.state(1, (102, 200));
    assert!(s.p.free(), "the mouse's own movement on its way back");
    s.after(1000);
    s.state(1, (900, 200));
    assert!(!s.p.free());
    assert_eq!((s.p.request(), s.p.shows()), (Some(LEAVE), Shows::Arrow));
    assert_eq!(s.p.place(), None);
    s.state(1, (950, 200));
    assert_eq!(s.p.request(), None);

    s.mouse();
    assert_eq!(s.p.request(), Some(ASK));
    s.p.sent(Some(true));
    s.look(look(1, 1, 0, &[]));
    s.state(1, (960, 200));
    assert!(s.p.free());

    // Also one hidden at rest that shows up elsewhere.
    s.after(3000);
    s.state(0, (960, 200));
    s.after(1000);
    s.state(1, (10, 10));
    assert_eq!((s.p.free(), s.p.request()), (false, Some(LEAVE)));
}

/// Without a mouse, with a setting of its own or in a session without a
/// mouse nothing is asked: the stream is the one before this message.
#[test]
fn test_only_a_moved_mouse_in_automatic_asks() {
    covers!("F-PLY-13");
    let mut s = Stream::new();
    s.after(60_000);
    s.p.used(false, s.now);
    assert_eq!((s.p.request(), s.p.free()), (None, false));
    for (mode, mouse, free) in [
        (Mode::Games, true, false),
        (Mode::Desktop, true, true),
        (Mode::Automatic, false, false),
    ] {
        let mut p = Pointer::new(mode, mouse);
        p.used(true, 1);
        p.turn(5000);
        assert_eq!((p.request(), p.free()), (None, free), "{mode:?}");
        assert_eq!((p.shows(), p.place()), (Shows::Arrow, None));
    }
}

#[test]
fn test_a_host_without_the_message_keeps_the_games_pointer() {
    covers!("F-PLY-13");
    let mut s = Stream::new();
    s.mouse();
    assert_eq!(s.p.request(), Some(ASK));
    s.p.sent(Some(false));
    s.after(60_000);
    s.mouse();
    assert_eq!((s.p.request(), s.p.free()), (None, false));

    // One that takes it and stays silent, or answers half: the cursor goes
    // back into the video.
    for half in [false, true] {
        let mut s = Stream::new();
        s.mouse();
        assert!(s.p.request().is_some());
        s.p.sent(Some(true));
        if half {
            s.state(1, AT);
        }
        s.after(ANSWER_MS - 1);
        assert_eq!((s.p.request(), s.p.free()), (None, false));
        s.after(1);
        assert_eq!(s.p.request(), Some(LEAVE));
        s.look(look(1, 1, 0, &[]));
        s.state(1, AT);
        s.mouse();
        assert_eq!((s.p.request(), s.p.free()), (None, false), "for good");
    }

    // Not sent, the connection was not there: the next movement asks again.
    let mut s = Stream::new();
    s.mouse();
    assert!(s.p.request().is_some());
    s.p.sent(None);
    s.mouse();
    assert_eq!(s.p.request(), Some(ASK));
}

#[test]
fn test_a_pointer_that_cannot_be_shown_is_given_back() {
    covers!("F-PLY-13");
    let mut s = Stream::asked();
    s.p.give_up();
    assert_eq!((s.p.free(), s.p.request()), (false, Some(LEAVE)));
    s.mouse();
    assert_eq!(s.p.request(), None);
}

#[test]
fn test_an_image_is_kept_for_as_long_as_the_host_takes_it_as_known() {
    covers!("F-PLY-13");
    let mut s = Stream::asked();
    let shows = |s: &Stream| match s.p.shows() {
        Shows::Image(image) => Some(image.id),
        Shows::Arrow => None,
        Shows::Nothing => panic!("a cursor"),
    };
    for id in 1..=32 {
        s.look(image(id, (2, 2), (0, 0), None));
        assert_eq!(shows(&s), Some(id));
    }
    // Shown again it is the last to go; the next image drops the second.
    s.look(look(1, 2, 1, &[]));
    assert_eq!(shows(&s), Some(1));
    s.look(image(33, (2, 2), (0, 0), None));
    for (id, known) in [(1, true), (2, false), (3, true), (33, true), (99, false)] {
        s.look(look(1, 2, id, &[]));
        assert_eq!(shows(&s), known.then_some(id), "{id}");
    }
    // The same id again is one image.
    for _ in 0..40 {
        s.look(image(33, (2, 2), (0, 0), None));
    }
    s.look(look(1, 2, 3, &[]));
    assert_eq!(shows(&s), Some(3));
    s.look(look(1, 0, 0, &[]));
    assert_eq!(s.p.shows(), Shows::Nothing);
}

#[test]
fn test_a_state_that_comes_late_is_dropped() {
    covers!("F-PLY-13");
    let mut s = Stream::new();
    s.sequence = u32::MAX - 2;
    s.mouse();
    s.p.sent(Some(true));
    s.look(look(1, 1, 0, &[]));
    s.state(1, (1, 1));
    s.state(1, (2, 2));
    let old = cursor::read(0x5542, &state(0, (1, 1), u32::MAX - 1, [0; 4]));
    s.p.heard(old.expect("a state"), s.now);
    let x = |s: &Stream| (s.p.place().expect("a place").0 * 65535.0).round();
    assert_eq!((x(&s), s.p.shows()), (2.0, Shows::Arrow));
    // Past the end of the numbers a small one is newer.
    s.state(1, (3, 3));
    assert_eq!((s.sequence, x(&s)), (0, 3.0));
}

/// What the library's thread leaves for the main loop stays small however
/// much a host sends.
#[test]
fn test_the_messages_that_wait_are_bounded() {
    covers!("F-PLY-13");
    let session = Session::new(Box::new(|| {}), false, Ffmpeg::default());
    for n in 0..1000 {
        session.extension(0x5542, &state(1, AT, n, [0; 4]));
    }
    session.extension(0x5530, &[1, 2, 3]);
    let news = session.news();
    let [Message::State(last)] = &news.cursor[..] else {
        panic!("one state: {:?}", news.cursor);
    };
    assert_eq!((last.sequence, news.cursor_unread), (999, false));

    for n in 0..1000 {
        session.extension(0x5541, &image(n, (127, 127), (0, 0), None));
    }
    session.extension(0x5542, &[2; 3]);
    let news = session.news();
    assert_eq!((news.cursor.len(), news.cursor_unread), (64, true));
    assert!(session.news().cursor.is_empty());
}
