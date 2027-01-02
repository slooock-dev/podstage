//! HDR: who gets it, and that a running session keeps its dynamic range for
//! every other device, its game untouched.

use podstage_core::config;
use podstage_core::ops::play::reader;
use podstage_proto::api::{SCM_AV1_MAIN10, SCM_H264, SCM_HEVC, SCM_HEVC_MAIN10};
use podstage_proto::host::{HeadResume, PrepareAnswer, Sends};
use podstage_proto::stream::PlayCodec;

use super::*;

const TEN_BIT: u32 = SCM_H264 | SCM_HEVC | SCM_HEVC_MAIN10;

fn allowed(s: &Scene, on: bool) {
    config::update(&s.ctx, |cfg| {
        if on {
            cfg.experimental.insert("hdr".to_owned());
        } else {
            cfg.experimental.remove("hdr");
        }
        Ok(())
    })
    .unwrap();
}

/// stream-a runs in HDR-capable form on a host that allows HDR.
fn able(base: u16) -> (Scene, Streamer) {
    let s = running(base);
    allowed(&s, true);
    let streamer = restream(&s, |o| Options {
        codecs: TEN_BIT,
        hdr: true,
        ..o
    });
    (s, streamer)
}

fn shows(codecs: &[PlayCodec]) -> StreamRequest {
    StreamRequest {
        hdr: codecs.to_vec(),
        ..ask("stream-a")
    }
}

#[test]
fn test_a_ticket_is_hdr_only_where_every_part_does_it() {
    covers!("F-HDR-01");
    let s = running(31000);
    let deck = signed_in(&s, "steamdeck");
    use PlayCodec::{Av1, H264, Hevc};
    let cases: [(bool, bool, u32, &[PlayCodec], bool); 8] = [
        (true, true, TEN_BIT, &[Hevc], true),
        (true, true, SCM_H264 | SCM_AV1_MAIN10, &[Hevc, Av1], true),
        // Who does not ask, a host without the switch, a session that
        // started without it, and no codec both have at 10 bit.
        (true, true, TEN_BIT, &[], false),
        (false, true, TEN_BIT, &[Hevc], false),
        (true, false, TEN_BIT, &[Hevc], false),
        (true, true, TEN_BIT, &[Av1], false),
        (true, true, SCM_H264 | SCM_HEVC, &[Hevc], false),
        (true, true, TEN_BIT, &[H264], false),
    ];
    for (i, (switch, session, codecs, asked, hdr)) in cases.into_iter().enumerate() {
        allowed(&s, switch);
        let streamer = restream(&s, |o| Options {
            codecs,
            hdr: session,
            ..o
        });
        let t = ticket(&s, &deck, shows(asked)).unwrap();
        let sent = streamer.prepares().pop().unwrap().hdr;
        assert_eq!((t.hdr, sent), (hdr, hdr), "case {i}");
        assert_eq!(t.codecs, codecs, "case {i}");
    }
}

/// A request without the key gets today's ticket, also on a host and from a
/// session that do HDR: the same bytes but for the keys.
#[test]
fn test_who_does_not_ask_for_hdr_gets_the_same_ticket() {
    covers!("F-HDR-01");
    let s = running(31080);
    let deck = signed_in(&s, "steamdeck");
    let given = |hdr| {
        allowed(&s, hdr);
        let codecs = TEN_BIT;
        let streamer = restream(&s, |o| Options { codecs, hdr, ..o });
        let t = ticket(&s, &deck, ask("stream-a")).unwrap();
        let sent = streamer.prepares().pop().unwrap();
        let (mut t, mut sent) = (
            serde_json::to_value(t).unwrap(),
            serde_json::to_value(sent).unwrap(),
        );
        t["keys"] = Value::Null;
        (sent["keys"], sent["id"]) = (Value::Null, Value::Null);
        let state = fs::read(s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json"));
        let state: Value = serde_json::from_slice(&state.unwrap()).unwrap();
        assert!(state.get("hdr").is_none(), "{state}");
        (t, sent)
    };
    assert_eq!(given(true), given(false));
}

/// What `stream.json` of stream-a says.
fn stream(s: &Scene) -> StreamState {
    let path = s.ctx.paths.share_dir(&sid("stream-a")).join("stream.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// A cancel would end the session, and the game in it, before its user is
/// asked anything.
#[test]
fn test_an_hdr_session_keeps_its_range_and_its_game() {
    covers!("F-HDR-02");
    let (s, streamer) = able(31160);
    let deck = signed_in(&s, "steamdeck");
    let hevc = || shows(&[PlayCodec::Hevc]);
    assert!(ticket(&s, &deck, hevc()).unwrap().hdr);
    let before = stream(&s);
    assert!(before.hdr);
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.extra["fields"]["hdr"].is_string(), "{e:?}");
    assert_eq!(stream(&s), before, "the session runs on");
    assert!(streamer.cancels().is_empty());
    // HDR again: the way back in.
    assert!(ticket(&s, &deck, hevc()).unwrap().hdr);
}

/// A device that shows HDR shows SDR too: it gets the running session as it
/// is, and a ticket that says so.
#[test]
fn test_an_hdr_device_takes_a_running_sdr_session_in_sdr() {
    covers!("F-HDR-02");
    let (s, streamer) = able(31480);
    let deck = signed_in(&s, "steamdeck");
    ticket(&s, &deck, ask("stream-a")).unwrap();
    let t = ticket(&s, &deck, shows(&[PlayCodec::Hevc])).unwrap();
    let sent = streamer.prepares().pop().unwrap();
    assert_eq!((t.hdr, sent.hdr, stream(&s).hdr), (false, false, false));
    assert_eq!(sent.keys.key, t.keys.key, "the keys the streamer took");
    assert!(streamer.cancels().is_empty());
    // The next session is HDR.
    play::cancel_stream(&s.ctx, &sid("stream-a"), &container(&s), None).unwrap();
    assert!(ticket(&s, &deck, shows(&[PlayCodec::Hevc])).unwrap().hdr);
}

/// A streamer from before `other_range` answers the other range
/// `launch_failed`, which a cancel follows: it is never asked for HDR.
#[test]
fn test_a_streamer_of_an_older_build_is_not_asked_for_hdr() {
    covers!("F-HDR-02");
    let (s, _) = able(31560);
    let streamer = restream(&s, |o| Options {
        codecs: TEN_BIT,
        hdr: true,
        older: true,
        ..o
    });
    let deck = signed_in(&s, "steamdeck");
    assert!(!ticket(&s, &deck, shows(&[PlayCodec::Hevc])).unwrap().hdr);
    play::cancel_stream(&s.ctx, &sid("stream-a"), &container(&s), None).unwrap();
    let device = super::deck(&s);
    play::device_launch(&s.ctx, &device, launch_of("stream-a")).unwrap();
    assert!(resume(&s, &device, true).unwrap().resumed);
    let sent = streamer.prepares();
    assert!(sent.len() == 3 && sent.iter().all(|p| !p.hdr), "{sent:?}");
}

/// A resume from Moonlight, its HDR setting on or off.
fn resume(s: &Scene, device: &Device, hdr: bool) -> Result<PrepareAnswer> {
    let call = HeadResume {
        id: 9,
        device: SHA_A.to_owned(),
        app_id: apps::app_id(&sid("stream-a")),
        keys: launch_of("stream-a").keys,
        audio: launch_of("stream-a").audio,
        hdr,
        peer: MOONLIGHT,
    };
    play::device_resume(&s.ctx, device, call)
}

fn container(s: &Scene) -> String {
    s.record("stream-a").unwrap().container.unwrap()
}

/// The device beside the player gets the picture of the one range the
/// session has: SDR on every screen, HDR on one that shows it or none.
#[test]
fn test_a_second_device_gets_the_range_that_runs_or_none() {
    covers!("F-HDR-02");
    let (s, streamer) = able(31240);
    let (tablet, phone) = (signed_in(&s, "tablet"), signed_in(&s, "phone"));
    let plays = |codecs: &[PlayCodec]| StreamRequest {
        lets_in: true,
        ..shows(codecs)
    };
    let beside = |codecs: &[PlayCodec]| StreamRequest {
        beside: Some(Sends::Watch),
        sealed: true,
        ..shows(codecs)
    };
    let hevc = [PlayCodec::Hevc];
    ticket(&s, &tablet, plays(&hevc)).unwrap();
    let e = ticket(&s, &phone, beside(&[])).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e}");
    assert!(e.extra["fields"]["hdr"].is_string(), "{e:?}");
    assert!(ticket(&s, &phone, beside(&hevc)).unwrap().hdr);

    play::cancel_stream(&s.ctx, &sid("stream-a"), &container(&s), None).unwrap();
    ticket(&s, &tablet, plays(&[])).unwrap();
    assert!(!ticket(&s, &phone, beside(&hevc)).unwrap().hdr);
    let sent = streamer.prepares().pop().unwrap();
    assert!(sent.beside.is_some() && !sent.hdr);
}

/// The client tells this refusal by its field, a device that only plays
/// gets it uncut.
#[test]
fn test_a_device_that_only_plays_reads_why() {
    covers!("F-HDR-02");
    let (s, _streamer) = able(31320);
    let deck = signed_in(&s, "steamdeck");
    ticket(&s, &deck, shows(&[PlayCodec::Hevc])).unwrap();
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    let mut read = podstage_proto::ApiError::from(e);
    let said = read.detail.clone();
    let access = podstage_core::auth::rights::access(&s.ctx, &Caller::Device(deck.id)).unwrap();
    assert!(access.plays_only());
    reader::refusal(&mut read, &access);
    assert!(read.extra.fields.unwrap().contains_key("hdr"));
    assert_eq!(read.detail, said, "what the streamer says");
}

/// A Moonlight client comes back to its HDR session with its HDR setting,
/// and reads why one with the other setting does not. The same for HDR on a
/// running SDR session: with its HDR on, Moonlight asks for 10 bit whatever
/// the answer says, and the stream library refuses that.
#[test]
fn test_moonlight_resumes_in_hdr() {
    covers!("F-HDR-02");
    let (s, streamer) = able(31400);
    let device = deck(&s);
    let launch = podstage_proto::host::HeadLaunch {
        hdr: true,
        ..launch_of("stream-a")
    };
    play::device_launch(&s.ctx, &device, launch).unwrap();
    let resume = |hdr| resume(&s, &device, hdr);
    assert!(resume(true).unwrap().resumed);
    let e = resume(false).unwrap_err();
    assert_eq!(
        play::failure(&e, "en").text,
        "stream-a runs with the other HDR setting. Change HDR in Moonlight, or end the session first."
    );
    assert!(streamer.cancels().is_empty());

    play::cancel_stream(&s.ctx, &sid("stream-a"), &container(&s), None).unwrap();
    play::device_launch(&s.ctx, &device, launch_of("stream-a")).unwrap();
    let ended = streamer.cancels().len();
    let e = resume(true).unwrap_err();
    assert!(play::failure(&e, "en").text.contains("other HDR setting"));
    assert!(!stream(&s).hdr, "the session runs on");
    assert_eq!(streamer.cancels().len(), ended);
}
