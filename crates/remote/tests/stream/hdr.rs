//! The HDR row: where it shows, what it stores and what it asks for.

use super::*;

const STREAM: &str = "/api/v1/session/stream";

/// A host with a running `stream-a` that offers HDR, or not.
fn offers(hdr: bool) -> FakeHost {
    FakeHost::start(move |r: &Req| match r.path.as_str() {
        "/api/v1/state" => {
            let own = sandbox("stream-a", true, json!([]));
            let mut state = state(vec![session("stream-a")], vec![own]);
            if hdr {
                state["host"]["hdr"] = json!(true);
            }
            ok(state)
        }
        _ => plain(true)(r),
    })
}

/// A podstage-play that notes each question, shows HEVC in HDR and ends its
/// stream as the user.
fn home() -> Home {
    let home = home_decoding(r#"["h264","hevc"]"#);
    std::fs::write(
        home.run().join("hdr.sh"),
        "echo asked >> \"$run/hdr\"\necho '{\"event\":\"hdr\",\"codecs\":[\"hevc\"]}'\n",
    )
    .expect("hdr script");
    home
}

fn client(host: &FakeHost, home: &Home, screen: bool, hdr: bool) -> Client {
    let settings = StreamSettings {
        hdr,
        ..StreamSettings::default()
    };
    let mut c = client_with(host, home, settings);
    c.app.env.hdr = screen;
    c
}

/// Off by default, and no row where the screen or the host has no HDR.
#[test]
fn test_the_hdr_row_shows_where_screen_and_host_have_it() {
    covers!("F-HDR-04", "F-RMT-09");
    assert!(!StreamSettings::default().hdr);
    let rows = Field::shown(false);
    assert_eq!(rows.len() + 1, Field::ALL.len());
    assert!(!rows.contains(&Field::Hdr));
    for (screen, offered) in [(true, true), (true, false), (false, true), (false, false)] {
        let (host, home) = (offers(offered), home());
        let mut c = client(&host, &home, screen, false);
        open_stream(&mut c);
        let Page::Stream(page) = &c.app.page else {
            panic!("the Stream screen");
        };
        assert_eq!(page.hdr, screen && offered, "{screen} {offered}");
        // The rows below keep their place under the focus.
        focus(&mut c, Field::VSync);
        c.app.act(Action::Confirm);
        assert!(c.app.state.stream_of(&host.base).vsync);
        assert!(!c.app.state.stream_of(&host.base).hdr);
    }
}

#[test]
fn test_the_hdr_row_stores_its_choice() {
    covers!("F-HDR-04", "F-CLT-07");
    let (host, home) = (offers(true), home());
    let mut c = client(&host, &home, true, false);
    open_stream(&mut c);
    let shown = |c: &Client| c.app.stream_value(Field::Hdr);
    assert_eq!(shown(&c).as_deref(), Some("Off"));
    focus(&mut c, Field::Hdr);
    c.app.act(Action::Move(Dir::Right));
    assert_eq!(shown(&c).as_deref(), Some("Automatic"));
    let saved = ClientState::load(&home.dirs().state_file());
    assert!(saved.stream_of(&host.base).hdr);
    c.app.act(Action::Confirm);
    assert!(!c.app.state.stream_of(&host.base).hdr);
}

/// Who does not use HDR sends the request of a client without it, and its
/// podstage-play is not asked.
#[test]
fn test_hdr_is_asked_only_where_set_shown_and_offered() {
    covers!("F-HDR-04", "F-RMT-02");
    for (set, screen, offered) in [
        (true, true, true),
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let (host, home) = (offers(offered), home());
        connect_once(&mut client(&host, &home, screen, set));
        let body = host.last(STREAM).body;
        let all = set && screen && offered;
        let want = all.then(|| json!(["hevc"]));
        assert_eq!(body.get("hdr"), want.as_ref(), "{body}");
        assert_eq!(home.run().join("hdr").exists(), all, "the question");
        let args = home.read("args");
        assert!(!args.contains("hdr"), "the ticket says it: {args}");
    }
}
