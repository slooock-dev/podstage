//! Rights after the launch: a device revoked or narrowed while it streams
//! loses that stream (the session runs on), a rights read that fails
//! during a launch cancels it, and Moonlight's quit goes on through every
//! sandbox when one fails.

use std::fs;

use podstage_core::auth::devices;
use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::idle::{self, Due, IdleWatch, Why};
use podstage_core::ops::play;
use podstage_proto::Code;
use podstage_proto::Sid;
use podstage_proto::host::{HeadCancel, StreamPhase, StreamState};
use podstage_testkit::covers;

use super::scene::*;
use super::support::*;

fn stream(s: &Scene, name: &str, phase: StreamPhase, device: Option<&str>) {
    let state = StreamState {
        state: phase.into(),
        device: device.map(str::to_owned),
        app_id: None,
        since: 1,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    let path = s.ctx.paths.share_dir(&sid(name)).join("stream.json");
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
}

fn none(_: &Sid) -> bool {
    false
}

fn revoked(s: &Scene, name: &str) -> Due {
    Due {
        sid: sid(name),
        started: s.record(name).unwrap().started,
        why: Why::Revoked(SHA_A.to_owned()),
    }
}

#[test]
fn test_revoke_during_a_stream_ends_it() {
    covers!("F-HST-15", "F-HST-31");
    let s = scene(47000);
    proven(&s);
    s.runs();
    let device = deck(&s);
    s.start("stream-a").unwrap();
    s.start("stream-b").unwrap();
    stream(&s, "stream-a", StreamPhase::Streaming, Some(SHA_A));
    stream(&s, "stream-b", StreamPhase::Grace, Some(SHA_A));
    let mut w = IdleWatch::default();
    assert!(w.look(&s.ctx, &none).is_empty(), "it may open both");

    // Narrowed to stream-b: only the stream on stream-a ends.
    devices::set_sandboxes(
        &s.ctx,
        device.id.as_str(),
        Sandboxes::Only(vec![sid("stream-b")]),
    )
    .unwrap();
    let due = w.look(&s.ctx, &none);
    assert_eq!(due, [revoked(&s, "stream-a")]);
    idle::act(&s.ctx, &due[0]).unwrap();
    assert_eq!(s.streamer_requests(0), ["hello", "hello", "cancel"]);
    assert_eq!(s.streamer_requests(1), ["hello"]);
    assert!(s.record("stream-a").is_some(), "the session runs on");
    stream(&s, "stream-a", StreamPhase::Idle, None);

    // Revoked: the stream on stream-b ends too.
    devices::revoke(&s.ctx, &device.id).unwrap();
    let due = w.look(&s.ctx, &none);
    assert_eq!(due, [revoked(&s, "stream-b")]);
    // Paired again before the act: the rights are read again, nothing ends.
    let again = devices::add_moonlight(&s.ctx, "steamdeck", CERT_A).unwrap();
    idle::act(&s.ctx, &due[0]).unwrap();
    assert_eq!(s.streamer_requests(1), ["hello"]);
    devices::revoke(&s.ctx, &again.id).unwrap();
    idle::act(&s.ctx, &due[0]).unwrap();
    assert_eq!(s.streamer_requests(1), ["hello", "hello", "cancel"]);
    assert!(s.record("stream-b").is_some());
}

#[test]
fn test_cancel_goes_on_past_a_failing_sandbox() {
    covers!("F-HST-18");
    let s = scene(47600);
    proven(&s);
    s.runs();
    let device = deck(&s);
    play::device_launch_on(&s.ctx, &device, launch_of("stream-a"), &s.host).unwrap();
    play::device_launch_on(&s.ctx, &device, launch_of("stream-b"), &s.host).unwrap();
    stream(&s, "stream-a", StreamPhase::Streaming, Some(SHA_A));
    stream(&s, "stream-b", StreamPhase::Streaming, Some(SHA_A));
    // stream-a's init moved to another pid namespace: its streamer is no
    // longer proven, its cancel fails at once.
    let other = 4_343_434;
    s.procs.add_complete(other, "init").ns(4_026_532_998);
    s.pod
        .set_pid(&s.ctx.paths.container_name(&sid("stream-a")), other);
    let call = HeadCancel {
        id: 3,
        device: SHA_A.to_owned(),
    };
    let e = play::device_cancel(&s.ctx, &call).unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{e}");
    assert!(e.detail.starts_with("stream-a: "), "{e}");
    assert!(!e.detail.contains("stream-b"), "{e}");
    // stream-b: cancelled and stopped all the same.
    let b = s.streamer_requests(1);
    assert!(b.contains(&"cancel".to_owned()), "{b:?}");
    assert!(s.record("stream-b").is_none());
}

#[test]
fn test_an_unread_rights_check_cancels_the_launch() {
    covers!("F-HST-15");
    let s = scene(48200);
    proven(&s);
    // The register stops reading while the sandbox starts.
    let register = s.ctx.paths.state_dir().join("web").join("devices.json");
    s.runs_with(move |_| fs::write(&register, b"{").unwrap());
    let device = deck(&s);
    let e = play::device_launch_on(&s.ctx, &device, launch_of("stream-a"), &s.host).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid, "{e}");
    // Prepared, then cancelled: no port for rights that were not read.
    assert_eq!(
        s.streamer_requests(0),
        ["hello", "hello", "prepare", "cancel"]
    );
    assert_eq!(play::failure(&e, "en").status, e.code.http_status());
}
