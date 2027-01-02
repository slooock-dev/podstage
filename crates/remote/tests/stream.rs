//! The stream settings: what they store per host, what they offer, and how
//! they reach the host's stream request and podstage-play's arguments.

#[path = "stream/hdr.rs"]
mod hdr;
mod support;

use std::sync::{Arc, Mutex};

use podstage_proto::api::StreamMode;
use podstage_remote::args::StartMode;
use podstage_remote::flow::Status;
use podstage_remote::screens::{App, Overlay, Page};
use podstage_remote::state::ClientState;
use podstage_remote::stream::{
    Audio, Codec, Field, FrameRate, Resolution, Shift, StreamSettings, offered_codecs,
};
use podstage_sdlui::{Action, Dir};
use podstage_testkit::covers;
use serde_json::json;
use support::client::*;
use support::*;

const HOST_A: &str = "http://192.168.1.50:47800";
const HOST_B: &str = "http://192.168.1.50:47900";
/// The ticket fixture's codecs: H.264 and HEVC.
const H264_HEVC: u32 = 0x101;
/// H.264, HEVC and AV1, 8-bit each.
const ALL_THREE: u32 = 0x10101;

fn mode(width: u32, height: u32, fps: u32) -> StreamMode {
    StreamMode { width, height, fps }
}

fn device() -> StreamMode {
    mode(1280, 800, 60)
}

/// A signed-in client of `host` with `settings` stored for it.
fn client_with(host: &FakeHost, home: &Home, settings: StreamSettings) -> Client {
    let mut state = signed_in(&host.base);
    state.stream.insert(host.base.clone(), settings);
    let app = App::new(home.env(), state, StartMode::Tiles, "", "");
    Client { app, now: 0 }
}

/// Connects `stream-a` from its session screen and waits for the stream's
/// end (the stand-in ends it as the user).
fn connect_once(c: &mut Client) {
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    c.until("the end of the stream", |a| {
        !a.streaming()
            && a.host()
                .local
                .get(&sid("stream-a"))
                .is_some_and(|l| l.returned)
    });
}

/// The Stream screen, opened from the tiles' menu.
fn open_stream(c: &mut Client) {
    c.until("the tiles", |a| !a.shown().is_empty());
    c.app.act(Action::Menu);
    assert!(matches!(c.app.overlay, Some(Overlay::Menu(_))));
    c.app.act(Action::Move(Dir::Down));
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Stream(_)), "the Stream screen");
}

/// Moves the focus of the Stream screen to `field`.
fn focus(c: &mut Client, field: Field) {
    for _ in 0..Field::ALL.len() {
        c.app.act(Action::Move(Dir::Up));
    }
    let hdr = matches!(&c.app.page, Page::Stream(page) if page.hdr);
    let at = Field::shown(hdr)
        .iter()
        .position(|f| *f == field)
        .expect("a field");
    for _ in 0..at {
        c.app.act(Action::Move(Dir::Down));
    }
}

#[test]
fn test_stream_settings_default_to_the_device_and_a_bitrate_that_gives_way() {
    covers!("F-RMT-09");
    let s = StreamSettings::default();
    assert_eq!(s.mode(&device()), device());
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 22);
    assert_eq!(s.play_args(), ["--adaptive-bitrate"]);
    // The client.json of an older client has no settings.
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("client.json");
    let old = json!({"host": HOST_A, "token": "t", "device": "tablet"});
    std::fs::write(&file, old.to_string()).expect("write");
    let loaded = ClientState::load(&file);
    assert_eq!(loaded.token, "t");
    assert_eq!(loaded.stream_of(HOST_A), StreamSettings::default());
    // A client whose screen was never opened: the device's mode, and no
    // setting beyond the bitrate that gives way and the default Steam button.
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    let mut c = Client::new(&host, &home);
    connect_once(&mut c);
    let args = home.read("args");
    let words: Vec<&str> = args.split_whitespace().collect();
    assert_eq!(words[0], "--ticket", "{args}");
    assert_eq!(
        words[2..],
        [
            "--surface",
            "bigpicture",
            "--fullscreen",
            "--adaptive-bitrate",
            "--auto-mouse",
            "--steam-button",
            "select:hold=2000"
        ]
    );
    let stream = host.last("/api/v1/session/stream");
    assert_eq!(
        stream.body["mode"],
        json!({"width": 1280, "height": 800, "fps": 60})
    );
}

#[test]
fn test_stream_settings_are_kept_per_host() {
    covers!("F-RMT-09");
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("client.json");
    let mut st = ClientState {
        host: HOST_A.to_owned(),
        token: "t".to_owned(),
        ..ClientState::default()
    };
    st.stream_mut(HOST_A).bitrate_mbps = Some(50);
    st.stream_mut(HOST_A).resolution = Resolution::P1080;
    st.stream_mut(HOST_B).codec = Codec::H264;
    st.stream_mut(HOST_B).audio = Audio::Surround71;
    st.save(&file).expect("save");
    let back = ClientState::load(&file);
    assert_eq!(back, st, "a file of this version round-trips");
    assert_eq!(back.stream_of(HOST_A).bitrate_mbps, Some(50));
    assert_eq!(back.stream_of(HOST_A).codec, Codec::Auto);
    assert_eq!(back.stream_of(HOST_B).bitrate_mbps, None);
    assert_eq!(back.stream_of(HOST_B).audio, Audio::Surround71);
    let other = "http://192.168.1.50:47950";
    assert_eq!(back.stream_of(other), StreamSettings::default());
    // A damaged entry costs its own host's settings, never the sign-in; a
    // key of a newer client is passed over.
    let damaged = json!({
        "host": HOST_A, "token": "t",
        "stream": {
            HOST_A: {"bitrate_mbps": "lots"},
            HOST_B: {"codec": "hevc", "hdr": true},
        },
    });
    std::fs::write(&file, damaged.to_string()).expect("write");
    let loaded = ClientState::load(&file);
    assert_eq!(loaded.token, "t");
    assert_eq!(loaded.stream_of(HOST_A), StreamSettings::default());
    assert_eq!(loaded.stream_of(HOST_B).codec, Codec::Hevc);
    // The connect uses the signed-in host's settings only.
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    let mut state = signed_in(&host.base);
    state.stream_mut(HOST_B).vsync = true;
    state.stream_mut(&host.base).audio = Audio::Surround51;
    let app = App::new(home.env(), state, StartMode::Tiles, "", "");
    let mut c = Client { app, now: 0 };
    connect_once(&mut c);
    let args = home.read("args");
    assert!(args.contains("--audio 5.1"), "{args}");
    assert!(!args.contains("--vsync"), "{args}");
}

#[test]
fn test_auto_bitrate_follows_resolution_and_rate() {
    covers!("F-RMT-09");
    let mut s = StreamSettings::default();
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 22);
    assert_eq!(s.bitrate_mbps_for(&s.mode(&mode(1920, 1080, 60))), 40);
    s.resolution = Resolution::P1080;
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 40);
    s.fps = FrameRate::F30;
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 20);
    s.resolution = Resolution::P720;
    s.fps = FrameRate::F60;
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 20);
    s.resolution = Resolution::P2160;
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 80);
    // Above 60 fps the rate grows with the square root.
    s.resolution = Resolution::Auto;
    s.fps = FrameRate::F120;
    assert_eq!(s.bitrate_mbps_for(&s.mode(&device())), 31);
    // Automatic adds no argument: podstage-play asks the same default for
    // the mode the ticket names.
    assert!(!s.play_args().contains(&"--bitrate".to_owned()));
    // A chosen bitrate holds at every mode.
    s.bitrate_mbps = Some(50);
    assert_eq!(s.bitrate_mbps_for(&s.mode(&mode(3840, 2160, 120))), 50);
    assert_eq!(s.play_args(), ["--bitrate", "50000", "--adaptive-bitrate"]);
}

#[test]
fn test_bitrate_steps_by_one_below_ten_and_by_five_above() {
    covers!("F-RMT-09");
    let mut s = StreamSettings::default();
    let codecs = [Codec::Auto];
    let shift = |s: &mut StreamSettings, by| {
        s.shift(Field::Bitrate, by, &device(), &codecs);
        s.bitrate_mbps
    };
    assert_eq!(shift(&mut s, Shift::Back), None, "nothing below Automatic");
    // Out of Automatic at its value: the stream does not change yet.
    assert_eq!(shift(&mut s, Shift::On), Some(22));
    assert_eq!(shift(&mut s, Shift::On), Some(25));
    assert_eq!(shift(&mut s, Shift::Back), Some(20));
    assert_eq!(shift(&mut s, Shift::Back), Some(15));
    assert_eq!(shift(&mut s, Shift::Back), Some(10));
    assert_eq!(shift(&mut s, Shift::Back), Some(9));
    assert_eq!(shift(&mut s, Shift::On), Some(10));
    s.bitrate_mbps = Some(2);
    assert_eq!(shift(&mut s, Shift::Back), Some(1));
    assert_eq!(shift(&mut s, Shift::Back), None, "below 1 lies Automatic");
    s.bitrate_mbps = Some(148);
    assert_eq!(shift(&mut s, Shift::On), Some(150));
    assert_eq!(shift(&mut s, Shift::On), Some(150), "150 is the top");
    assert_eq!(
        shift(&mut s, Shift::Press),
        None,
        "Confirm returns to Automatic"
    );
}

#[test]
fn test_unsupported_codec_is_not_offered() {
    covers!("F-RMT-09");
    use Codec::{Auto, Av1, H264, Hevc};
    let all = [H264, Hevc, Av1];
    assert_eq!(offered_codecs(&all, H264_HEVC), [Auto, H264, Hevc]);
    assert_eq!(offered_codecs(&[H264, Hevc], ALL_THREE), [Auto, H264, Hevc]);
    assert_eq!(offered_codecs(&[H264], ALL_THREE), [Auto, H264]);
    // HEVC Main10 alone is no 8-bit HEVC.
    assert_eq!(offered_codecs(&all, 0x201), [Auto, H264]);
    // The host's codecs are known from its first ticket on.
    assert_eq!(offered_codecs(&all, 0), [Auto]);
    // A podstage-play that names no decoders: missing or older.
    assert_eq!(offered_codecs(&[], ALL_THREE), [Auto]);
    // A step walks the offered codecs only.
    let mut s = StreamSettings::default();
    s.shift(Field::Codec, Shift::On, &device(), &[Auto, H264]);
    assert_eq!(s.codec, H264);
    s.shift(Field::Codec, Shift::On, &device(), &[Auto, H264]);
    assert_eq!(s.codec, H264);
    s.shift(Field::Codec, Shift::Press, &device(), &[Auto, H264]);
    assert_eq!(s.codec, Auto);
    // On the screen: podstage-play decodes H.264 and HEVC, the host's
    // last ticket named all three, so AV1 never comes up.
    let host = FakeHost::start(plain(false));
    let home = Home::new("");
    std::fs::write(
        home.run().join("decoders.sh"),
        "echo '{\"event\":\"decoders\",\"codecs\":[\"h264\",\"hevc\"]}'\n",
    )
    .expect("decoders script");
    let stored = StreamSettings {
        host_codecs: ALL_THREE,
        ..StreamSettings::default()
    };
    let mut c = client_with(&host, &home, stored);
    open_stream(&mut c);
    c.until(
        "the decoders",
        |a| matches!(&a.page, Page::Stream(p) if p.decoders.is_some()),
    );
    focus(&mut c, Field::Codec);
    let mut seen = Vec::new();
    for _ in 0..4 {
        c.app.act(Action::Confirm);
        seen.push(c.app.state.stream_of(&host.base).codec);
    }
    assert_eq!(seen, [H264, Hevc, Auto, H264]);
}

#[test]
fn test_chosen_settings_reach_podstage_play() {
    covers!("F-RMT-09", "F-RMT-01");
    let host = FakeHost::start(plain(true));
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    let chosen = StreamSettings {
        resolution: Resolution::P1080,
        fps: FrameRate::F120,
        bitrate_mbps: Some(50),
        adaptive_bitrate: true,
        codec: Codec::Hevc,
        audio: Audio::Surround51,
        vsync: true,
        hdr: false,
        host_codecs: 0,
    };
    let mut c = client_with(&host, &home, chosen);
    connect_once(&mut c);
    let stream = host.last("/api/v1/session/stream");
    assert_eq!(
        stream.body["mode"],
        json!({"width": 1920, "height": 1080, "fps": 120})
    );
    let args = home.read("args");
    let words: Vec<&str> = args.split_whitespace().collect();
    assert_eq!(words[0], "--ticket", "{args}");
    assert_eq!(
        words[2..],
        [
            "--surface",
            "bigpicture",
            "--fullscreen",
            "--bitrate",
            "50000",
            "--adaptive-bitrate",
            "--codec",
            "hevc",
            "--audio",
            "5.1",
            "--vsync",
            "--auto-mouse",
            "--steam-button",
            "select:hold=2000"
        ]
    );
    // The ticket named the host's codecs: kept for the codec choice.
    assert_eq!(c.app.state.stream_of(&host.base).host_codecs, H264_HEVC);
    let saved = ClientState::load(&home.dirs().state_file());
    assert_eq!(saved.stream_of(&host.base).host_codecs, H264_HEVC);
}

#[test]
fn test_stream_screen_keeps_a_moved_bitrate() {
    covers!("F-RMT-09", "F-CLT-07");
    let host = FakeHost::start(plain(false));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    open_stream(&mut c);
    focus(&mut c, Field::Bitrate);
    c.app.act(Action::Move(Dir::Right));
    c.app.act(Action::Move(Dir::Right));
    c.app.act(Action::Move(Dir::Left));
    c.app.act(Action::Back);
    assert!(
        matches!(c.app.page, Page::Tiles(_)),
        "Back leaves for the tiles"
    );
    assert_eq!(c.app.state.stream_of(&host.base).bitrate_mbps, Some(20));
    let saved = ClientState::load(&home.dirs().state_file());
    assert_eq!(saved.stream_of(&host.base).bitrate_mbps, Some(20));
    assert_eq!(saved.stream_of(&host.base).resolution, Resolution::Auto);
}

/// The switch beside the bitrate: on until it is moved, kept for its host,
/// and the bitrate stays what it is.
#[test]
fn test_the_switch_for_a_bad_network_is_on_until_it_is_moved() {
    covers!("F-RMT-09", "F-CLT-07");
    let host = FakeHost::start(plain(false));
    let home = Home::new("");
    let mut c = Client::new(&host, &home);
    open_stream(&mut c);
    let shown = |c: &Client| c.app.stream_value(Field::AdaptiveBitrate);
    assert_eq!(shown(&c).as_deref(), Some("On"));
    let at = |field| Field::ALL.iter().position(|f| *f == field);
    assert_eq!(
        at(Field::AdaptiveBitrate),
        at(Field::Bitrate).map(|n| n + 1),
        "beside the bitrate"
    );
    focus(&mut c, Field::AdaptiveBitrate);
    c.app.act(Action::Confirm);
    assert_eq!(shown(&c).as_deref(), Some("Off"));
    c.app.act(Action::Back);
    let saved = ClientState::load(&home.dirs().state_file());
    assert!(!saved.stream_of(&host.base).adaptive_bitrate);
    assert_eq!(saved.stream_of(&host.base).bitrate_mbps, None);
    assert!(saved.stream_of(HOST_B).adaptive_bitrate);
}

/// A home whose podstage-play decodes `codecs` (a JSON list) and records
/// the arguments of a stream.
fn home_decoding(codecs: &str) -> Home {
    let home = Home::new(&format!("echo \"$@\" > \"$dir/args\"\n{}", ends("user")));
    let line = format!("echo '{{\"event\":\"decoders\",\"codecs\":{codecs}}}'\n");
    std::fs::write(home.run().join("decoders.sh"), line).expect("decoders script");
    home
}

/// The Stream screen of a client with AV1 stored, once the decoders
/// answered.
fn stream_screen_with_av1(host: &FakeHost, home: &Home, host_codecs: u32) -> Client {
    let stored = StreamSettings {
        codec: Codec::Av1,
        host_codecs,
        ..StreamSettings::default()
    };
    let mut c = client_with(host, home, stored);
    open_stream(&mut c);
    c.until(
        "the decoders",
        |a| matches!(&a.page, Page::Stream(p) if p.decoders.is_some()),
    );
    c
}

#[test]
fn test_stream_screen_shows_the_codec_that_will_be_used() {
    covers!("F-RMT-09");
    let host = FakeHost::start(plain(false));
    // The device has no AV1 decoder, or the host no longer offers AV1.
    for (codecs, host_codecs) in [
        (r#"["h264","hevc"]"#, ALL_THREE),
        (r#"["h264","hevc","av1"]"#, H264_HEVC),
    ] {
        let home = home_decoding(codecs);
        let mut c = stream_screen_with_av1(&host, &home, host_codecs);
        let shown = c.app.stream_value(Field::Codec);
        assert_eq!(shown.as_deref(), Some("HEVC"), "{codecs}");
        // A step that moves nothing keeps the stored choice.
        focus(&mut c, Field::Codec);
        c.app.act(Action::Move(Dir::Right));
        assert_eq!(c.app.state.stream_of(&host.base).codec, Codec::Av1);
        // A step from the shown value is a new choice.
        c.app.act(Action::Move(Dir::Left));
        assert_eq!(c.app.state.stream_of(&host.base).codec, Codec::H264);
    }
}

#[test]
fn test_stream_screen_says_that_no_codec_is_common() {
    covers!("F-RMT-09");
    let host = FakeHost::start(plain(false));
    let home = home_decoding(r#"["av1"]"#);
    let c = stream_screen_with_av1(&host, &home, H264_HEVC);
    let warning = c.app.stream_warning().unwrap_or_default();
    assert!(warning.contains("none of the codecs"), "{warning}");
}

#[test]
fn test_stream_screen_names_what_only_steam_reads() {
    covers!("F-RMT-09", "F-CLT-09");
    let host = FakeHost::start(plain(false));
    let home = home_decoding(r#"["h264"]"#);
    let mut c = stream_screen_with_av1(&host, &home, H264_HEVC);
    assert_eq!(c.app.stream_note(), None);
    c.app.env.steams_pad = true;
    let note = c.app.stream_note().unwrap_or_default();
    assert!(note.contains("Steam Input off"), "{note}");
    c.app.act(Action::Back);
    assert_eq!(c.app.stream_note(), None, "on this screen alone");
}

#[test]
fn test_no_common_codec_starts_no_stream() {
    covers!("F-RMT-09", "F-RMT-01");
    let host = FakeHost::start(plain(true));
    // The ticket names H.264 and HEVC.
    let home = home_decoding(r#"["av1"]"#);
    let mut c = Client::new(&host, &home);
    c.open_first_tile();
    c.until("the running session", |a| {
        a.rows(&sid("stream-a")).len() > 2
    });
    c.app.act(Action::Confirm);
    c.until("the end of the connect", |a| {
        a.host().local.get(&sid("stream-a")).is_some_and(|l| {
            l.status
                .as_ref()
                .is_some_and(|s| !matches!(s, Status::Connecting | Status::Streaming))
        })
    });
    let text = c.text();
    assert!(text.contains("none of the codecs"), "{text}");
    assert_eq!(home.read("args"), "", "podstage-play was not started");
}

#[test]
fn test_stream_screen_keeps_the_stored_codec_without_a_decoder_list() {
    covers!("F-RMT-09");
    let host = FakeHost::start(plain(false));
    // `--decoders` fails: the connect passes the stored codec on.
    let home = Home::new("");
    let c = stream_screen_with_av1(&host, &home, ALL_THREE);
    let shown = c.app.stream_value(Field::Codec);
    assert_eq!(shown.as_deref(), Some("AV1"));
}

#[test]
fn test_the_decoders_are_asked_before_the_ticket() {
    covers!("F-RMT-09", "F-RMT-01");
    let home = home_decoding(r#"["h264"]"#);
    let asked = home.run().join("asked");
    let script = home.run().join("decoders.sh");
    let answer = std::fs::read_to_string(&script).expect("decoders script");
    std::fs::write(&script, format!(": > \"$run/asked\"\n{answer}")).expect("decoders script");
    // Whether the decoders were asked when the ticket was.
    let order = Arc::new(Mutex::new(Vec::new()));
    let (seen, routes) = (order.clone(), plain(true));
    let host = FakeHost::start(move |r| {
        if r.path == "/api/v1/session/stream" {
            seen.lock().expect("order").push(asked.exists());
        }
        routes(r)
    });
    let mut c = Client::new(&host, &home);
    connect_once(&mut c);
    assert_eq!(*order.lock().expect("order"), [true]);
}

#[test]
fn test_auto_bitrate_shows_the_mode_of_a_resumed_stream() {
    covers!("F-RMT-09");
    // A stream in grace resumes with its own mode, whatever is asked: the
    // ticket names that mode and podstage-play takes its default for it.
    let host = FakeHost::start(|r| match r.path.as_str() {
        "/api/v1/state" => {
            let mut entry = session("stream-a");
            entry["stream"] = json!({
                "state": "grace", "device": "tablet", "since": 1,
                "mode": {"width": 1280, "height": 800, "fps": 60}, "codec": "h264",
            });
            ok(state(
                vec![entry],
                vec![sandbox("stream-a", true, json!([]))],
            ))
        }
        _ => plain(true)(r),
    });
    let home = Home::new("");
    let chosen = StreamSettings {
        resolution: Resolution::P1080,
        ..StreamSettings::default()
    };
    let mut c = client_with(&host, &home, chosen);
    open_stream(&mut c);
    // The words of the web UI for a value the device gives.
    assert_eq!(
        c.app.stream_value(Field::FrameRate).as_deref(),
        Some("Automatic (from the device)")
    );
    let rate = |c: &Client| c.app.stream_value(Field::Bitrate);
    assert_eq!(rate(&c).as_deref(), Some("Automatic (22 Mbit/s)"));
    // Out of Automatic at the figure shown.
    focus(&mut c, Field::Bitrate);
    c.app.act(Action::Move(Dir::Right));
    assert_eq!(c.app.state.stream_of(&host.base).bitrate_mbps, Some(22));
}

#[test]
fn test_unknown_setting_value_drops_only_its_field() {
    covers!("F-RMT-09");
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("client.json");
    let whole = json!({
        "resolution": "1080p", "fps": "120", "codec": "hevc", "audio": "5.1",
        "bitrate_mbps": 50, "adaptive_bitrate": true, "vsync": true, "hdr": true,
    });
    let kept = StreamSettings {
        resolution: Resolution::P1080,
        fps: FrameRate::F120,
        bitrate_mbps: Some(50),
        adaptive_bitrate: true,
        codec: Codec::Hevc,
        audio: Audio::Surround51,
        vsync: true,
        hdr: true,
        host_codecs: 0,
    };
    for field in ["resolution", "fps", "codec", "audio"] {
        let mut settings = whole.clone();
        settings[field] = json!("from-a-newer-version");
        let data = json!({"host": HOST_A, "token": "t", "stream": {HOST_A: settings}});
        std::fs::write(&file, data.to_string()).expect("write");
        let mut want = kept.clone();
        match field {
            "resolution" => want.resolution = Resolution::Auto,
            "fps" => want.fps = FrameRate::Auto,
            "codec" => want.codec = Codec::Auto,
            _ => want.audio = Audio::Stereo,
        }
        assert_eq!(ClientState::load(&file).stream_of(HOST_A), want, "{field}");
    }
}
