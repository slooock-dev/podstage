//! The dynamic range of a session: its launch sets it, and every other
//! device is refused with the other one before anything changes.

use podstage_proto::host::StreamPhase;
use podstage_testkit::covers;
use serde_json::Value;

use super::beside::{PLAYER, beside_line, code, handshake, played};
use super::harness::{Client, Harness, prepare_line};

fn hdr(line: &str) -> String {
    line.replacen(r#""hdr":false"#, r#""hdr":true"#, 1)
}

fn prepare(c: &mut Client, id: u64, device: &str, range: bool) -> Value {
    let line = prepare_line(id, device, None);
    c.ask(&if range { hdr(&line) } else { line })
}

/// The library refuses a resume of the other range only after the streamer
/// took the running one from its device, as `launch_failed`, which the
/// service answers with a cancel: the game would be gone.
#[test]
fn a_resume_of_the_other_range_leaves_the_session_as_it_is() {
    covers!("F-HDR-02");
    for range in [true, false] {
        let h = Harness::start(60);
        let mut c = h.greeted();
        assert_eq!(prepare(&mut c, 2, "tablet", range)["ok"], true);
        handshake(&h, PLAYER);
        h.stream_to_client();
        assert_eq!(h.stream().map(|s| s.hdr), Some(range));
        let refused = prepare(&mut c, 3, "tablet", !range);
        assert_eq!(code(&refused), "other_range");
        let text = refused["error"]["text"].as_str().unwrap();
        let words = if range {
            ("HDR", "SDR")
        } else {
            ("SDR", "HDR")
        };
        assert_eq!(
            text,
            format!(
                "The running session streams {}, and this client asks for {}.",
                words.0, words.1
            )
        );
        let now = h.stream().unwrap();
        assert_eq!((now.state, now.hdr), (StreamPhase::Streaming.into(), range));
        {
            let book = h.engine.book();
            assert!(book.resumes.is_empty() && book.cancels == 0);
        }
        assert_eq!(prepare(&mut c, 4, "tablet", range)["resumed"], true);
        assert_eq!(h.stream().map(|s| s.hdr), Some(range));
        // The next launch has its own.
        assert_eq!(c.ask(r#"{"type":"cancel","id":5}"#)["ok"], true);
        assert!(!h.until_phase("idle").hdr);
        assert_eq!(prepare(&mut c, 6, "tablet", !range)["resumed"], false);
        assert_eq!(h.engine.book().launches[1].hdr, !range);
    }
}

/// Another device holds the session: that is the answer, not the range.
#[test]
fn a_held_session_is_in_use_for_either_range() {
    covers!("F-HDR-02");
    let h = Harness::start(60);
    let mut c = h.greeted();
    assert_eq!(prepare(&mut c, 2, "tablet", true)["ok"], true);
    assert_eq!(code(&prepare(&mut c, 3, "phone", false)), "in_use");
}

/// The player is not asked about a device that could not show its picture,
/// and an SDR stream of an HDR picture would have wrong colours.
#[test]
fn a_second_device_of_the_other_range_is_refused_unasked() {
    covers!("F-HDR-02");
    let (h, _, mut c) = played();
    let answer = c.ask(&hdr(&beside_line(3, "phone", "watch")));
    assert_eq!(code(&answer), "other_range");
    assert!(h.engine.questions().is_empty());
    assert!(h.engine.book().joins.is_empty());

    let h = Harness::start(600);
    h.engine.book().answer = Some(true);
    let mut c = h.greeted();
    let line = prepare_line(2, "tablet", None).replacen('{', r#"{"lets_in":true,"#, 1);
    assert_eq!(c.ask(&hdr(&line))["ok"], true);
    handshake(&h, PLAYER);
    h.stream_to_client();
    let answer = c.ask(&beside_line(3, "phone", "watch"));
    assert_eq!(code(&answer), "other_range");
    assert!(h.engine.questions().is_empty());
    let answer = c.ask(&hdr(&beside_line(4, "phone", "watch")));
    assert_eq!(answer["ok"], true, "{answer}");
}
