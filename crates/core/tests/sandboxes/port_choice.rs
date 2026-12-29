//! The port block a new sandbox gets without one: ports in use on this host
//! rule a block out, so it is never the one of another instance's head.

use std::sync::Arc;

use podstage_core::sys::{Port, Proto};
use podstage_testkit::FakeProcs;

use super::*;

const HEAD_PS: &[&str] = &[
    "podman",
    "ps",
    "-a",
    "--filter",
    "label=io.podstage.head",
    "--format",
    "json",
];

/// A world whose ports are those of the returned table.
fn ports_world(config: &str) -> (World, Arc<FakeProcs>) {
    let mut w = world();
    let procs = Arc::new(FakeProcs::new());
    w.ctx.procs = procs.clone();
    w.config(config);
    (w, procs)
}

fn tcp(port: u16) -> Port {
    Port {
        proto: Proto::Tcp,
        port,
    }
}

fn udp(port: u16) -> Port {
    Port {
        proto: Proto::Udp,
        port,
    }
}

fn chosen(w: &World) -> u16 {
    sandbox::add(&w.ctx, &new(json!({"name": "stream-new"})))
        .unwrap()
        .port_base
}

fn head_row(state: &str) -> String {
    let labels = json!({"io.podstage.head": "1", "io.podstage.instance": ""});
    fixtures::ps_json(&[fixtures::ps_row("aaa", "podstage-host", state, labels)])
}

#[test]
fn test_port_choice_skips_the_block_of_another_instances_head() {
    covers!("F-SBX-10", "R-SBX-05");
    let (w, procs) = ports_world("[host]\nport_base = 52000\n");
    procs.hold_port(tcp(47984));
    procs.hold_port(tcp(47989));
    assert_eq!(chosen(&w), 48289);
    w.fake.finish();
}

#[test]
fn test_port_choice_skips_a_head_on_the_own_base_that_is_not_its_own() {
    covers!("F-SBX-10", "R-SBX-05");
    let (w, procs) = ports_world("");
    procs.hold_port(tcp(47989));
    w.fake.expect(HEAD_PS, support::ran(0, "[]"));
    assert_eq!(chosen(&w), 48289);
    w.fake.finish();
}

#[test]
fn test_port_choice_keeps_the_block_the_own_running_head_shares() {
    covers!("F-SBX-10", "R-SBX-05");
    let (w, procs) = ports_world("");
    procs.hold_port(tcp(47984));
    procs.hold_port(tcp(47989));
    w.fake
        .expect(HEAD_PS, support::ran(0, &head_row("running")));
    assert_eq!(chosen(&w), 47989);
    w.fake.finish();
}

#[test]
fn test_port_choice_skips_a_block_with_any_port_bound() {
    covers!("F-SBX-10", "R-SBX-05");
    let held = [
        tcp(48010),
        udp(47998),
        udp(47999),
        udp(48000),
        udp(48100),
        udp(48200),
    ];
    for port in held {
        let (w, procs) = ports_world("");
        procs.hold_port(port);
        assert_eq!(chosen(&w), 48289, "{port:?}");
        w.fake.finish();
    }
}

#[test]
fn test_port_choice_skips_bound_and_overlapping_blocks() {
    covers!("F-SBX-10", "R-SBX-05");
    // 48100 lies in the block at 47989, 48298 in the one at 48289.
    let (w, procs) = ports_world("[[sandbox]]\nname = \"stream-a\"\nport_base = 48100\n");
    procs.hold_port(udp(48298));
    assert_eq!(chosen(&w), 48589);
    w.fake.finish();
}

#[test]
fn test_port_choice_skips_a_block_that_publishes_an_own_head_port() {
    covers!("F-SBX-10", "R-SBX-05");
    // The head is stopped: nothing is held. 48298 is the video port of the
    // block at 48289, 48310 its RTSP port.
    for base in [48298, 48310] {
        let (w, _procs) = ports_world(&format!(
            "[host]\nport_base = {base}\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n"
        ));
        assert_eq!(chosen(&w), 48589, "{base}");
        w.fake.finish();
    }
}

#[test]
fn test_port_choice_counts_the_head_ports_without_a_running_own_head() {
    covers!("F-SBX-10", "R-SBX-05");
    // podman does not answer; the own head has exited.
    let answers = [support::ran(125, ""), support::ran(0, &head_row("exited"))];
    for answer in answers {
        let (w, procs) = ports_world("");
        procs.hold_port(tcp(47989));
        w.fake.expect(HEAD_PS, answer);
        assert_eq!(chosen(&w), 48289);
        w.fake.finish();
    }
}
