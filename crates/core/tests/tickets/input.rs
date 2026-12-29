//! `host.mouse_keyboard` as the native ticket names it.

use podstage_testkit::covers;
use serde_json::Value;

use crate::scene::*;
use crate::support::*;
use crate::{ask, signed_in, ticket};

/// The ticket names the value the session started with, which its streamer
/// keeps, not the one of the config at the time of the request.
#[test]
fn test_ticket_says_whether_the_session_takes_mouse_and_keyboard() {
    covers!("F-TKT-01");
    let cases = [
        (10100, "false", "true", false),
        (10200, "true", "false", true),
    ];
    for (base, at_start, later, want) in cases {
        let s = scene(base);
        proven(&s);
        s.runs();
        s.config_with("", "", &format!("\n[host]\nmouse_keyboard = {at_start}\n"));
        s.start("stream-a").unwrap();
        s.config_with("", "", &format!("\n[host]\nmouse_keyboard = {later}\n"));
        let deck = signed_in(&s, "steamdeck");
        let t = serde_json::to_value(ticket(&s, &deck, ask("stream-a")).unwrap()).unwrap();
        assert_eq!(t["mouse_keyboard"], Value::Bool(want), "started {at_start}");
    }
}
