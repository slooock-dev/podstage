//! This device's own Steam button on its way into the stream.

use super::*;

/// `podstage-play` gets the choice from every host. That Select held is no
/// Guide by the host's own rule is asked with and without one, but only of a
/// host that takes the key: another one refuses the ticket.
#[test]
fn test_the_steam_button_goes_to_the_player_and_to_a_host_that_takes_it() {
    covers!("F-RMT-10");
    for (takes, choice) in [
        (true, Some("l4:hold=1500")),
        (false, Some("l4:hold=1500")),
        (true, None),
        (false, None),
    ] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/state" => {
                let mut state = state(
                    vec![session("stream-a")],
                    vec![sandbox("stream-a", true, json!([]))],
                );
                if takes {
                    state["host"]["own_guide"] = json!(true);
                }
                ok(state)
            }
            _ => plain(true)(r),
        });
        let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
        let mut req = request(false);
        req.hands.steam = choice.map(|c| c.parse().expect("a choice"));
        connect(&host, &home, &req, &mut Script::default());
        let body = host.last("/api/v1/session/stream").body;
        let want = takes.then_some(json!(true));
        assert_eq!(body.get("own_guide"), want.as_ref(), "{body}");
        let args = home.read("args");
        assert_eq!(
            args.trim_end().ends_with(" --steam-button l4:hold=1500"),
            choice.is_some(),
            "{args}"
        );
        assert_eq!(args.contains("--steam-button"), choice.is_some(), "{args}");
    }
}
