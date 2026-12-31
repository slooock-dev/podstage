//! Two devices that only play and open the same sandbox: they share its
//! session and take turns in its stream.

use podstage_core::auth::devices::{self, Device};
use podstage_core::auth::rights::{self, Sandboxes};
use podstage_core::monitor::Monitor;
use podstage_core::ops::play;
use podstage_core::run::Caller;
use podstage_core::session::lifecycle;
use podstage_proto::api::StopRequest;
use podstage_proto::{Code, Sid};
use podstage_testkit::{Lines, covers};

use super::scene::*;
use super::support::*;
use super::{ask, restream, signed_in, ticket};

/// The sandboxes with a session, as `caller` reads the state.
fn sessions(s: &Scene, caller: Caller) -> Vec<Sid> {
    let access = rights::access(&s.ctx, &caller).unwrap();
    let mut monitor = Monitor::at(&s.root());
    let mut state = play::state_with(&s.ctx, caller, Vec::new(), &mut monitor).unwrap();
    play::reader::state(&mut state, &access);
    state
        .sessions
        .into_iter()
        .filter_map(|e| e.sandbox)
        .collect()
}

#[test]
fn test_two_devices_of_play_share_the_session_of_a_sandbox() {
    covers!("F-DEV-16", "F-DEV-18", "F-TKT-06");
    let s = scene(22600);
    proven(&s);
    s.runs();
    let by = |d: &Device| Caller::Device(d.id.clone());
    let (tablet, phone) = (signed_in(&s, "tablet"), signed_in(&s, "phone"));
    for d in [&tablet, &phone] {
        let own = Sandboxes::Only(vec![sid("stream-a")]);
        devices::set_sandboxes(&s.ctx, d.id.as_str(), own).unwrap();
        assert!(sessions(&s, by(d)).is_empty());
    }
    let lines = Lines::default();
    lifecycle::start_on(&s.ctx, by(&tablet), &req("stream-a"), &lines, &s.host).unwrap();
    // Both see the session, whoever started it.
    for d in [&tablet, &phone] {
        assert_eq!(sessions(&s, by(d)), [sid("stream-a")]);
    }
    // While one streams, the other is told which device to disconnect.
    ticket(&s, &tablet, ask("stream-a")).unwrap();
    let e = ticket(&s, &phone, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::Busy, "{e}");
    assert_eq!(e.extra["in_use_by"], "tablet", "{e:?}");
    // The one that streams resumes its own.
    ticket(&s, &tablet, ask("stream-a")).unwrap();
    // Its stream over, the session waits for either of them.
    let _streamer = restream(&s, |o| o);
    ticket(&s, &phone, ask("stream-a")).unwrap();
    let e = ticket(&s, &tablet, ask("stream-a")).unwrap_err();
    assert_eq!(e.extra["in_use_by"], "phone", "{e:?}");
    // The second device ends what the first one started.
    let req = StopRequest {
        sandbox: sid("stream-a"),
        since: None,
    };
    assert!(play::stop(&s.ctx, by(&phone), req).unwrap().stopped);
    assert!(sessions(&s, by(&tablet)).is_empty());
}
