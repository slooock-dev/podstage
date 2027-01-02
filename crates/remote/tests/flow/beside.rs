//! A stream beside the device that plays: what it asks of the host and of
//! the player, and how it reads when it comes to none or is over.

use podstage_proto::host::{Over, Sends};
use podstage_remote::flow::Note;
use podstage_sdlui::steam_button::Choice;

use super::*;

const STREAM: &str = "/api/v1/session/stream";

/// The state of a host whose `stream-a` the tablet plays, its player to be
/// asked with `can_join`.
pub fn played(can_join: bool) -> Value {
    let mut running = session("stream-a");
    running["stream"] = json!({
        "state": "streaming", "device": "tablet", "since": 1,
        "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "hevc",
    });
    if can_join {
        running["stream"]["can_join"] = json!(true);
    }
    let mut state = state(vec![running], vec![sandbox("stream-a", true, json!([]))]);
    state["host"]["own_guide"] = json!(true);
    state["host"]["beside"] = json!(true);
    state["host"]["sealed"] = json!(true);
    state
}

/// That host, answering the ticket with `stream`.
fn host(stream: impl Fn() -> Answer + Send + Sync + 'static) -> FakeHost {
    FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/state" => ok(played(true)),
        STREAM => stream(),
        _ => plain(true)(r),
    })
}

fn beside(sends: Sends) -> Request {
    Request {
        beside: Some(sends),
        hands: Hands {
            steam: Some("l4:press".parse::<Choice>().expect("a choice")),
            ..hands()
        },
        stream: StreamSettings {
            codec: podstage_remote::stream::Codec::Av1,
            ..StreamSettings::default()
        },
        ..request(false)
    }
}

fn says(status: &Status) -> String {
    let sandbox = Sid::parse("stream-a").expect("sid");
    status_text("en", &sandbox, status).0
}

/// It asks for its own stream alone: no start, no continue, no stop, no
/// Steam button, no way to end the session, and the codec of its own choice.
#[test]
fn test_a_second_device_joins_without_touching_the_session() {
    covers!("F-BSD-05");
    for (sends, word) in [(Sends::Watch, "watch"), (Sends::Pads, "pads")] {
        let host = host(|| ok(ticket()));
        let home = Home::new(&format!(
            "echo \"$@\" > \"$dir/args\"\necho '{{\"event\":\"menu\",\"choice\":\"end_session\"}}'\n{}",
            ends("user")
        ));
        let mut ui = Script::default();
        assert_eq!(
            connect(&host, &home, &beside(sends), &mut ui),
            Outcome::Beside
        );
        let asked = Status::Beside(Note::Asked("tablet".to_owned()));
        assert_eq!(ui.seen, [asked, Status::Streaming]);
        let body = host.last(STREAM).body;
        assert_eq!(body["beside"], word, "{body}");
        assert_eq!(body["sealed"], true, "{body}");
        assert!(body.get("lets_in").is_none(), "{body}");
        assert!(body.get("own_guide").is_none(), "{body}");
        let args = home.read("args");
        assert!(args.contains("--beside"), "{args}");
        assert!(args.contains("--codec av1"), "{args}");
        assert!(!args.contains("--steam-button"), "{args}");
        for r in host.requests() {
            let reads = r.method == "GET" || r.path == STREAM;
            assert!(reads, "{} {}", r.method, r.path);
        }
    }
}

/// The player hears the question once: no answer of the host is no second
/// try.
#[test]
fn test_a_second_device_that_comes_to_none_says_why() {
    covers!("F-BSD-05");
    for (code, line) in [
        ("declined", "tablet does not let this device in."),
        ("unanswered", "tablet did not answer."),
        ("busy", "stream-a takes no second device now."),
        ("not_running", "The session ended on the host."),
    ] {
        let host = host(move || refuse(409, code, json!({})));
        let mut ui = Script::default();
        let end = connect(&host, &Home::new(""), &beside(Sends::Watch), &mut ui);
        assert_eq!(end, Outcome::Beside);
        assert_eq!(says(ui.seen.last().expect("a line")), line);
        assert_eq!(host.count(STREAM), 1, "{code}");
    }
    let host = FakeHost::start(|r: &Req| match r.path.as_str() {
        "/api/v1/state" => ok(played(false)),
        _ => plain(true)(r),
    });
    let mut ui = Script::default();
    connect(&host, &Home::new(""), &beside(Sends::Watch), &mut ui);
    assert_eq!(ui.seen, [Status::Beside(Note::NoPlace)]);
    assert_eq!(host.count(STREAM), 0, "nobody is asked");
}

/// Why its stream is over, as the player process passes the host's word on.
/// "The session ended" is said only when it did.
#[test]
fn test_the_end_of_a_second_device_s_stream_says_why() {
    covers!("F-BSD-05");
    for (why, line) in [
        (
            Some(Over::Player),
            "tablet ended the stream for this device.",
        ),
        (Some(Over::Left), "tablet no longer plays stream-a."),
        (Some(Over::Taken), "Another device plays stream-a now."),
        (Some(Over::Right), "This device may not open stream-a."),
        (Some(Over::Ended), "The session ended on the host."),
        (None, "The stream for this device ended."),
    ] {
        let word = why.map_or("another", Over::as_str);
        let over = format!("echo '{{\"event\":\"over\",\"why\":\"{word}\"}}'\n");
        let host = host(|| ok(ticket()));
        let mut ui = Script::default();
        let home = Home::new(&format!("{over}{}", ends("host")));
        let end = connect(&host, &home, &beside(Sends::Watch), &mut ui);
        let ended = why == Some(Over::Ended);
        assert_eq!(end == Outcome::Ended, ended, "{word}");
        assert_eq!(says(ui.seen.last().expect("a line")), line);
    }
}

/// The device that plays says that its player can be asked, to a host that
/// knows the word; its player process is started as ever.
#[test]
fn test_the_player_says_that_it_takes_questions() {
    covers!("F-BSD-05");
    for knows in [true, false] {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/state" => {
                let mut state = played(false);
                state["host"]["beside"] = json!(knows);
                ok(state)
            }
            _ => plain(true)(r),
        });
        let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
        connect(&host, &home, &request(false), &mut Script::default());
        let body = host.last(STREAM).body;
        assert_eq!(body.get("lets_in"), knows.then_some(&json!(true)), "{body}");
        assert!(body.get("beside").is_none(), "{body}");
        assert!(!home.read("args").contains("--beside"));
    }
}
