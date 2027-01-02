//! An HDR ticket: what the player asks the host for, on which path alone,
//! and that an SDR ticket asks for none of it. No GPU is needed.

use std::ffi::OsString;
use std::process::{Command as Process, Stdio};
use std::time::Duration;

use podstage_play::args::{self, Command};
use podstage_play::conn::{StreamConfig, StreamOptions};
use podstage_play::events::{Codec, End, Event, Exit};
use podstage_play::ffi::AvDecoder;
use podstage_play::hdr::{self, Color};
use podstage_play::present::{Decoded, Path, Plan, Route};
use podstage_play::video::{Chain, Decode, Failure, Ffmpeg, Kind, Open};
use podstage_play::{stats, ticket};
use podstage_testkit::covers;

const FIXTURE: &str = include_str!("fixtures/ticket.json");
/// `VIDEO_FORMAT_*` and `SCM_*` of moonlight-common-c.
const H265_MAIN10: i32 = 0x0200;
const AV1_MAIN10: i32 = 0x2000;
const MASK_10BIT: i32 = 0xAA00;
const SCM_8BIT: u32 = 0x1_0101;
const SCM_HEVC_MAIN10: u32 = 0x200;
const SCM_AV1_MAIN10: u32 = 0x2_0000;
const SCM_ALL: u32 = SCM_8BIT | SCM_HEVC_MAIN10 | SCM_AV1_MAIN10;
const BOTH: [Codec; 2] = [Codec::Av1, Codec::Hevc];

fn with(hdr: bool, codecs: u32) -> ticket::NativeTicket {
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["hdr"] = hdr.into();
    v["codecs"] = codecs.into();
    ticket::parse(v.to_string().as_bytes()).expect("ticket")
}

fn formats(t: &ticket::NativeTicket, codec: Option<Codec>, able: &[Codec]) -> i32 {
    let options = StreamOptions {
        codec,
        ..StreamOptions::default()
    };
    StreamConfig::from_ticket_with(t, &options, able).video_formats
}

/// The host reads the picture of an HDR session as sRGB for an 8 bit
/// stream: wrong colours without an error.
#[test]
fn an_hdr_ticket_asks_for_10_bit_alone() {
    covers!("F-HDR-03", "F-PLY-03");
    let t = with(true, SCM_ALL);
    assert_eq!(formats(&t, None, &BOTH), AV1_MAIN10 | H265_MAIN10);
    assert_eq!(formats(&t, Some(Codec::Hevc), &BOTH), H265_MAIN10);
    assert_eq!(formats(&t, Some(Codec::Av1), &BOTH), AV1_MAIN10);
    // What one side lacks is not asked; a chosen codec falls back.
    assert_eq!(formats(&t, Some(Codec::Av1), &[Codec::Hevc]), H265_MAIN10);
    assert_eq!(
        formats(&t, Some(Codec::H264), &BOTH),
        AV1_MAIN10 | H265_MAIN10
    );
    let hevc = with(true, SCM_8BIT | SCM_HEVC_MAIN10);
    assert_eq!(formats(&hevc, None, &BOTH), H265_MAIN10);
    assert_eq!(formats(&hevc, Some(Codec::Av1), &BOTH), H265_MAIN10);
    // Nothing in common: no stream, and no 8 bit one in its place.
    assert_eq!(formats(&hevc, None, &[Codec::Av1]), 0);
    assert_eq!(formats(&with(true, SCM_8BIT), None, &BOTH), 0);
    assert_eq!(formats(&t, None, &[]), 0);
}

/// Who does not use HDR asks for what the client without it asked for,
/// whatever the host could do.
#[test]
fn an_sdr_ticket_asks_for_no_10_bit() {
    covers!("F-HDR-03", "F-PLY-03");
    let all = [Codec::H264, Codec::Hevc, Codec::Av1];
    for codec in [None, Some(Codec::H264), Some(Codec::Hevc), Some(Codec::Av1)] {
        let asked = formats(&with(false, SCM_ALL), codec, &all);
        assert_eq!(asked & MASK_10BIT, 0, "{codec:?}");
        assert_eq!(asked, formats(&with(false, SCM_8BIT), codec, &all));
    }
}

/// Any of the other renderers and decoders shows wrong colours or none.
#[test]
fn hdr_has_one_path() {
    covers!("F-HDR-03", "F-PLY-04", "F-PLY-09");
    assert_eq!(Plan::Hdr.zero_copy(), Some(Path::Vulkan));
    let open = Ffmpeg {
        hdr: true,
        ..Ffmpeg::default()
    };
    for kind in [Kind::Vaapi, Kind::Software] {
        assert!(open.open(Codec::Hevc, kind).is_err(), "{kind:?}");
    }
    assert!(open.share().hdr, "the stream's decoders");
    assert!(Ffmpeg::default().open(Codec::H264, Kind::Software).is_ok());
    let route = Route::new(Some(Path::Vulkan));
    assert!(!route.failed());
    route.fail();
    assert!(route.failed(), "the stream ends, no copy stands in");
}

/// A decoder that shows pictures of `takes` alone, on `kind` alone.
struct Takes(Kind, &'static [Codec]);

struct Shows(bool);

impl Decode for Shows {
    type Picture = ();
    fn decode(&mut self, _: &mut Vec<u8>, idr: bool) -> Result<Option<()>, Failure> {
        assert!(idr, "a key frame");
        match self.0 {
            true => Ok(Some(())),
            false => Err(Failure::send_packet(-38)),
        }
    }
}

impl Open for Takes {
    type Decoder = Shows;
    fn open(&self, codec: Codec, kind: Kind) -> Result<Shows, String> {
        match kind == self.0 {
            true => Ok(Shows(self.1.contains(&codec))),
            false => Err("no device".to_owned()),
        }
    }
}

#[test]
fn a_codec_counts_once_vulkan_decoded_its_picture() {
    covers!("F-HDR-03", "F-PLY-04");
    assert_eq!(hdr::codecs(&Takes(Kind::Vulkan, &BOTH)), BOTH);
    let hevc = Takes(Kind::Vulkan, &[Codec::Hevc]);
    assert_eq!(hdr::codecs(&hevc), [Codec::Hevc]);
    for kind in [Kind::Vaapi, Kind::Software] {
        assert!(hdr::codecs(&Takes(kind, &BOTH)).is_empty(), "{kind:?}");
    }
}

/// The built-in pictures are 10 bit ones that come out at once: a decoder
/// that waits for the next unit would count as none.
#[test]
fn the_trial_pictures_decode_at_once() {
    covers!("F-HDR-03", "F-PLY-04");
    for (codec, data) in [
        (Codec::Hevc, hdr::HEVC_PICTURE),
        (Codec::Av1, hdr::AV1_PICTURE),
    ] {
        let mut software = AvDecoder::open(codec, Kind::Software, None).expect("a decoder");
        let picture = software.decode(&mut data.to_vec(), true);
        let picture = picture.ok().flatten();
        let picture = picture.unwrap_or_else(|| panic!("no picture of {codec:?}"));
        assert_eq!(picture.size(), (256, 256), "{codec:?}");
        assert!(picture.color().pq, "{codec:?}");
    }
}

#[test]
fn a_stream_whose_decoder_is_gone_has_no_other() {
    covers!("F-HDR-03", "F-PLY-04");
    let open = Ffmpeg {
        hdr: true,
        ..Ffmpeg::default()
    };
    // No Vulkan device in the gate: nothing opens, software does not help.
    if open.open(Codec::Hevc, Kind::Vulkan).is_err() {
        assert!(Chain::new(open, Codec::Hevc).is_none());
    }
}

#[test]
fn the_peak_is_the_lower_figure_the_host_gives() {
    covers!("F-HDR-03");
    assert_eq!(hdr::peak(0, 0), 1000, "nothing said");
    assert_eq!(hdr::peak(0, 600), 600);
    assert_eq!(hdr::peak(4000, 0), 4000);
    assert_eq!(hdr::peak(4000, 1000), 1000);
    assert_eq!(hdr::peak(800, 4000), 800);
    // No darker than the white of SDR content, no brighter than PQ.
    assert_eq!(hdr::peak(80, 0), 203);
    assert_eq!(hdr::peak(0, u16::MAX), 10_000);
    assert!((hdr::headroom(203) - 1.0).abs() < f32::EPSILON);
}

/// The proof for the player that HDR arrives; an SDR stream's line stays.
#[test]
fn the_line_names_what_an_hdr_stream_shows() {
    covers!("F-HDR-03");
    let figures = Event::Stats {
        fps: 60.0,
        decode_ms: 1.5,
        rtt_ms: 3,
        loss_pct: 0.0,
    };
    let plain = "60 fps, decode 1.5 ms, round trip 3 ms, loss 0.0 %";
    let line = |lang, color| stats::line(lang, &figures, color);
    let color = |pq| Some(Color { ten_bit: true, pq });
    assert_eq!(line("en", None), plain);
    assert_eq!(line("en", color(true)), format!("{plain}, HDR"));
    assert_eq!(line("en", color(false)), format!("{plain}, 10 bit"));
    assert!(line("de", color(false)).ends_with(", 10 Bit"));
}

#[test]
fn the_end_of_an_hdr_stream_has_its_own_code() {
    covers!("F-HDR-03", "F-PLY-02");
    let end = End::hdr("the window takes no HDR picture");
    assert_eq!((end.exit, end.exit as i32), (Exit::Hdr, 6));
}

/// Where the environment names a renderer, or there is no GPU, the answer
/// is one line with no codec.
#[test]
fn the_question_answers_one_line() {
    covers!("F-HDR-03", "F-PLY-10");
    let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(args::parse(&words(&["--hdr"])), Ok(Command::Hdr));
    assert!(args::parse(&words(&["--hdr", "--ticket", "t.json"])).is_err());
    let out = Process::new(env!("CARGO_BIN_EXE_podstage-play"))
        .arg("--hdr")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_RENDER_DRIVER", "software")
        .stdin(Stdio::null())
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "{\"event\":\"hdr\",\"codecs\":[]}\n"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("no HDR: SDL_RENDER_DRIVER"));
}

/// An HDR ticket on a device that does not show it ends with its own code
/// before a connection: nothing shows the session in SDR colours.
#[test]
fn an_hdr_ticket_without_hdr_ends_before_it_connects() {
    covers!("F-HDR-03", "F-PLY-02");
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("ticket.json");
    let host = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    host.set_nonblocking(true).expect("nonblocking");
    let mut v: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
    v["hdr"] = true.into();
    v["codecs"] = SCM_ALL.into();
    v["address"] = "127.0.0.1".into();
    v["rtsp_port"] = host.local_addr().expect("address").port().into();
    std::fs::write(&path, v.to_string()).expect("ticket");
    let started = std::time::Instant::now();
    let out = Process::new(env!("CARGO_BIN_EXE_podstage-play"))
        .arg("--ticket")
        .arg(&path)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_RENDER_DRIVER", "software")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .stdin(Stdio::null())
        .output()
        .expect("run");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(6), "{text}");
    assert!(text.contains("\"reason\":\"error\""), "{text}");
    assert!(!text.contains("connecting"), "{text}");
    assert!(host.accept().is_err(), "no connection to the host");
    assert!(!path.exists(), "the keys are gone");
    assert!(started.elapsed() < Duration::from_secs(60));
}
