//! That this client takes encrypted streams alone, on its way to the host.

use super::*;

/// A host that takes the key hears it with every ticket and refuses a
/// handshake that was weakened on the way. An older one refuses the key
/// itself: it gets the request of before.
#[test]
fn test_a_host_that_takes_it_hears_that_the_client_seals() {
    covers!("F-CLT-06");
    for takes in [true, false] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/state" => {
                let mut state = state(
                    vec![session("stream-a")],
                    vec![sandbox("stream-a", true, json!([]))],
                );
                if takes {
                    state["host"]["sealed"] = json!(true);
                }
                ok(state)
            }
            _ => plain(true)(r),
        });
        let home = Home::new(&ends("user"));
        connect(&host, &home, &request(false), &mut Script::default());
        let body = host.last("/api/v1/session/stream").body;
        assert_eq!(
            body.get("sealed"),
            takes.then_some(json!(true)).as_ref(),
            "{body}"
        );
    }
}
