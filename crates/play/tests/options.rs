//! The command line beyond the ticket: bitrate, codec, audio channels and
//! V-Sync, the connection they shape, and `--decoders`.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::process::{Command as Process, Stdio};

use podstage_play::args::{self, Command};
use podstage_play::conn::{StreamConfig, StreamOptions};
use podstage_play::events::Codec;
use podstage_play::pointer::Mode;
use podstage_play::ticket;
use podstage_proto::api::Surface;
use podstage_sdlui::controller::Controller;
use podstage_testkit::covers;

const FIXTURE: &str = include_str!("fixtures/ticket.json");
/// `VIDEO_FORMAT_*` of moonlight-common-c.
const H264: i32 = 0x0001;
const H265: i32 = 0x0100;
const AV1_MAIN8: i32 = 0x1000;
const ALL: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];

fn parse(words: &[&str]) -> Result<Command, String> {
    let words: Vec<OsString> = words.iter().map(OsString::from).collect();
    args::parse(&words)
}

fn stream(words: &[&str]) -> args::Args {
    match parse(words) {
        Ok(Command::Stream(a)) => a,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn fixture() -> ticket::NativeTicket {
    ticket::parse(FIXTURE.as_bytes()).expect("ticket")
}

/// `MAKE_AUDIO_CONFIGURATION(channels, mask)`.
fn audio(channels: i32, mask: i32) -> i32 {
    (mask << 16) | (channels << 8) | 0xCA
}

#[test]
fn test_play_options_default_to_the_ticket_stream() {
    covers!("F-PLY-10", "F-PLY-03");
    let a = stream(&["--ticket", "t.json", "--fullscreen"]);
    assert_eq!(a.options, StreamOptions::default());
    assert!(!a.vsync, "no V-Sync without --vsync");
    assert!(!a.options.adaptive_bitrate, "the bitrate holds without");
    assert!(!a.beside, "the session is this device's without --beside");
    let t = fixture();
    let c = StreamConfig::from_ticket_with(&t, &a.options, &ALL);
    assert_eq!(c, StreamConfig::from_ticket(&t));
    assert_eq!(c.bitrate_kbps, 22_000, "the default at 1280x800@60");
    assert_eq!(c.audio_config, audio(2, 0x3));
    assert_eq!(c.video_formats, H264 | H265);
}

#[test]
fn test_the_mouse_goes_as_the_flag_says_and_as_movement_without() {
    covers!("F-PLY-10", "F-PLY-13");
    let of = |words: &[&str]| stream(&[&["--ticket", "t.json"], words].concat()).pointer;
    assert_eq!(of(&[]), Mode::Games);
    assert_eq!(of(&["--absolute-mouse"]), Mode::Desktop);
    assert_eq!(of(&["--auto-mouse"]), Mode::Automatic);
}

#[test]
fn test_the_steam_button_is_one_the_client_can_set_or_none() {
    covers!("F-PLY-10", "F-PLY-14");
    let of = |words: &[&str]| parse(&[&["--ticket", "t.json"], words].concat());
    assert_eq!(stream(&["--ticket", "t.json"]).steam_button, None);
    let set = stream(&[
        "--ticket",
        "t.json",
        "--steam-button",
        "select+l4:hold=1500",
    ]);
    let set = set.steam_button.expect("a choice");
    assert_eq!(set.to_string(), "select+l4:hold=1500");
    for bad in [
        "",
        "l4",
        "l4:hold",
        "guide:press",
        "select+start+l1+r1:press",
    ] {
        let e = of(&["--steam-button", bad]).unwrap_err();
        assert!(e.contains("--steam-button"), "{bad:?}: {e}");
    }
    assert!(of(&["--steam-button"]).is_err());
}

#[test]
fn test_the_controller_is_one_of_three_and_automatic_without() {
    covers!("F-PLY-10", "F-PLY-19");
    let of = |words: &[&str]| parse(&[&["--ticket", "t.json"], words].concat());
    assert_eq!(
        stream(&["--ticket", "t.json"]).controller,
        Controller::Automatic
    );
    for (name, controller) in [
        ("automatic", Controller::Automatic),
        ("xbox", Controller::Xbox),
        ("playstation", Controller::PlayStation),
    ] {
        let set = stream(&["--ticket", "t.json", "--controller", name]);
        assert_eq!(set.controller, controller);
    }
    for bad in ["", "Xbox", "steam"] {
        let e = of(&["--controller", bad]).unwrap_err();
        assert!(e.contains("--controller"), "{bad:?}: {e}");
    }
    assert!(of(&["--controller"]).is_err());
}

#[test]
fn test_the_surface_is_one_of_two_or_unknown() {
    covers!("F-PLY-10", "F-PLY-05");
    let of = |words: &[&str]| parse(&[&["--ticket", "t.json"], words].concat());
    for (words, surface) in [
        (&[][..], None),
        (&["--surface", "bigpicture"], Some(Surface::Bigpicture)),
        (&["--surface", "podstage"], Some(Surface::Podstage)),
    ] {
        match of(words) {
            Ok(Command::Stream(a)) => assert_eq!(a.surface, surface),
            other => panic!("{words:?}: {other:?}"),
        }
    }
    for words in [&["--surface"][..], &["--surface", "desktop"]] {
        assert!(of(words).is_err(), "{words:?}");
    }
}

#[test]
fn test_play_options_shape_the_stream() {
    covers!("F-PLY-10");
    let a = stream(&[
        "--ticket",
        "t.json",
        "--bitrate",
        "50000",
        "--adaptive-bitrate",
        "--codec",
        "hevc",
        "--audio",
        "5.1",
        "--vsync",
        "--beside",
    ]);
    let expected = StreamOptions {
        bitrate_kbps: Some(50_000),
        adaptive_bitrate: true,
        codec: Some(Codec::Hevc),
        audio_channels: Some(6),
    };
    assert_eq!(a.options, expected);
    assert!(a.vsync && a.beside);
    let t = fixture();
    let c = StreamConfig::from_ticket_with(&t, &a.options, &ALL);
    assert_eq!((c.bitrate_kbps, c.adaptive_bitrate), (50_000, true));
    assert_eq!(c.video_formats, H265, "HEVC alone");
    assert_eq!(c.audio_config, audio(6, 0x3F));
    let surround = stream(&["--ticket", "t.json", "--audio", "7.1", "--codec", "h264"]);
    let c = StreamConfig::from_ticket_with(&t, &surround.options, &ALL);
    assert_eq!(c.audio_config, audio(8, 0x63F));
    assert_eq!(c.video_formats, H264);
    let stereo = stream(&["--ticket", "t.json", "--audio", "stereo", "--codec", "auto"]);
    assert_eq!(stereo.options.codec, None);
    let c = StreamConfig::from_ticket_with(&t, &stereo.options, &ALL);
    assert_eq!(c.audio_config, audio(2, 0x3));
    // A codec the host's ticket does not name is not asked: the library
    // would find no format both sides take.
    let av1 = stream(&["--ticket", "t.json", "--codec", "av1"]);
    let c = StreamConfig::from_ticket_with(&t, &av1.options, &ALL);
    assert_eq!(c.video_formats, H264 | H265);
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["codecs"] = 0x10101.into();
    let t = ticket::parse(v.to_string().as_bytes()).expect("ticket");
    let c = StreamConfig::from_ticket_with(&t, &av1.options, &ALL);
    assert_eq!(c.video_formats, AV1_MAIN8);
}

#[test]
fn test_play_asks_only_codecs_this_device_decodes() {
    covers!("F-PLY-10", "F-PLY-02");
    use Codec::{Av1, H264 as Avc, Hevc};
    let av1 = stream(&["--ticket", "t.json", "--codec", "av1"]).options;
    let hevc = stream(&["--ticket", "t.json", "--codec", "hevc"]).options;
    let auto = StreamOptions::default();
    let formats = |codecs: u32, options: &StreamOptions, decoders: &[Codec]| {
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
        v["codecs"] = codecs.into();
        let t = ticket::parse(v.to_string().as_bytes()).expect("ticket");
        StreamConfig::from_ticket_with(&t, options, decoders).video_formats
    };
    // A chosen codec without a decoder: the automatic choice.
    assert_eq!(formats(0x10101, &av1, &[Avc, Hevc]), H264 | H265);
    assert_eq!(formats(0x10101, &hevc, &[Avc, Av1]), H264);
    assert_eq!(formats(0x10101, &auto, &[Avc]), H264);
    // AV1 where it is the only codec both sides have.
    assert_eq!(formats(0x10001, &auto, &[Hevc, Av1]), H265 | AV1_MAIN8);
    let all_three = H264 | H265 | AV1_MAIN8;
    assert_eq!(formats(0x10000, &auto, &ALL), all_three);
    assert_eq!(formats(0x10000, &auto, &[Avc, Hevc]), H264 | H265);
}

#[test]
fn test_play_options_out_of_range_are_refused() {
    covers!("F-PLY-10");
    for bad in [
        &["--bitrate", "999"][..],
        &["--bitrate", "150001"],
        &["--bitrate", "fast"],
        &["--bitrate"],
        &["--codec", "vp9"],
        &["--audio", "4.0"],
        &["--vsync", "on"],
        &["--adaptive-bitrate", "on"],
    ] {
        let mut words = vec!["--ticket", "t.json"];
        words.extend_from_slice(bad);
        assert!(parse(&words).is_err(), "{words:?}");
    }
    assert!(
        stream(&["--ticket", "t.json", "--bitrate", "1000"])
            .options
            .bitrate_kbps
            == Some(1000)
    );
    assert!(parse(&["--ticket", "t.json", "--bitrate", "150000"]).is_ok());
}

#[test]
fn test_decoders_answers_one_line_without_a_ticket() {
    covers!("F-PLY-10", "F-PLY-02");
    assert_eq!(parse(&["--decoders"]), Ok(Command::Decoders));
    assert!(parse(&["--decoders", "--ticket", "t.json"]).is_err());
    let out = Process::new(env!("CARGO_BIN_EXE_podstage-play"))
        .arg("--decoders")
        .stdin(Stdio::null())
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).expect("utf-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    let line: serde_json::Value = serde_json::from_str(lines[0]).expect("json");
    assert_eq!(line["event"], "decoders", "{line}");
    let codecs = line["codecs"].as_array().expect("a list");
    // FFmpeg's own H.264 decoder is in every build of the gate.
    assert!(codecs.iter().any(|c| c == "h264"), "{line}");
    for c in codecs {
        assert!(
            ["h264", "hevc", "av1"].contains(&c.as_str().unwrap_or("")),
            "{line}"
        );
    }
}

#[test]
fn a_ticket_path_need_not_be_utf8() {
    covers!("F-PLY-01");
    let path = std::ffi::OsString::from_vec(b"/run/\xff/ticket.json".to_vec());
    let args = ["--ticket".into(), path.clone()];
    let Command::Stream(a) = podstage_play::args::parse(&args).expect("parse") else {
        panic!("a stream");
    };
    assert_eq!(a.ticket.as_os_str(), path);
}
