//! The stream of a podstage client does not depend on Moonlight's ports.

use podstage_core::config::{self, HEAD_PORTS};
use podstage_core::ops::host;
use podstage_core::podman::argv::Listen;
use podstage_testkit::covers;

use super::{ask, running, signed_in, ticket};

/// A podstage client streams from the session alone: with no head running
/// and Moonlight's ports closed the ticket comes, names the session's RTSP
/// port, and every port the session publishes lies in its sandbox's block,
/// none of them the head's.
#[test]
fn test_ticket_needs_no_head_and_none_of_its_ports() {
    covers!("F-TKT-01", "F-HST-33");
    let base = 58000;
    let s = running(base);
    let deck = signed_in(&s, "steamdeck");
    assert_eq!(host::listen(&s.ctx, false).unwrap(), Listen::Closed);
    let t = ticket(&s, &deck, ask("stream-a")).unwrap();
    let calls = s.podman_calls();
    assert!(
        calls
            .iter()
            .all(|c| !c.iter().any(|w| w.contains("io.podstage.head"))),
        "{calls:?}"
    );
    let run = calls.iter().find(|c| c[0] == "run").unwrap();
    let mut published: Vec<u16> = run
        .windows(2)
        .filter(|w| w[0] == "-p")
        .map(|w| w[1].split(':').next().unwrap().parse().unwrap())
        .collect();
    published.sort_unstable();
    let block = [9, 10, 11, 21, 111].map(|o| base + o);
    assert_eq!(published, block);
    assert_eq!(t.rtsp_port, base + 21);
    let cfg = config::load(&s.ctx).unwrap();
    for offset in HEAD_PORTS {
        let port = i32::from(cfg.host.port_base) + offset;
        assert!(published.iter().all(|p| i32::from(*p) != port), "{port}");
    }
}
