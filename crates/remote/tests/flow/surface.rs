use serde_json::Value;

use super::*;

/// The player needs it for a Steam Deck's right trackpad.
#[test]
fn test_the_surface_reaches_the_player() {
    covers!("F-CLT-09", "F-RMT-07");
    let named = |shown: Value, own: Value| {
        let answers = plain(true);
        let host = FakeHost::start(move |r: &Req| {
            if r.path != "/api/v1/state" {
                return answers(r);
            }
            let mut entry = session("stream-a");
            entry["surface"] = shown.clone();
            let mut its = sandbox("stream-a", true, json!([]));
            its["surface"] = own.clone();
            ok(state(vec![entry], vec![its]))
        });
        let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
        connect(&host, &home, &request(false), &mut Script::default());
        let args = home.read("args");
        let mut words = args.split_whitespace().skip_while(|w| *w != "--surface");
        words.nth(1).map(str::to_owned)
    };
    let podstage = Some("podstage".to_owned());
    assert_eq!(named(json!("podstage"), json!("bigpicture")), podstage);
    assert_eq!(
        named(Value::Null, json!("podstage")),
        podstage,
        "the sandbox's"
    );
    let bigpicture = Some("bigpicture".to_owned());
    assert_eq!(named(Value::Null, json!("bigpicture")), bigpicture);
}
