//! The browser stream in the stream library's terms: the page's request
//! checked against what this machine encodes, the session started or
//! joined through the session manager, and its stream handed to the
//! WebTransport server. The ports of the library's own control panel
//! (`src/ui.rs`, `start_stream` and `stream_link`), with the prepared
//! launch's app, app id and mode in place of the page's.

use futures_util::stream;
use moonshine::config::ApplicationConfig;
use moonshine::healthcheck;
use moonshine::session::browser::{
    BrowserCommand, BrowserEvent, BrowserStream, BrowserStreamRequest,
};
use moonshine::session::manager::SessionManager;
use moonshine::session::stream::audio::{AudioChannels, AudioConfig};
use moonshine::session::stream::video::{VideoFormat, video_bitrate_within};
use moonshine_ui::stream::{
    ClientEvent, ServerEvent, StreamLink, StreamParams, VideoCodec, VideoFrame,
};
use podstage_proto::api::{SCM_AV1_MAIN8, SCM_H264, SCM_HEVC};
use podstage_proto::host::{BROWSER_FPS, BROWSER_HEIGHT, BROWSER_WIDTH, Capabilities};

use super::BrowserStart;

/// Starts or joins the session for the browser of `start` with `app`
/// (the app of `start` as the library runs it); the text for the page
/// when the request does not fit this machine or the library refuses
/// (another client streams, the app did not start). A manager the gated
/// RTSP server did not build streams to no browser: its clients' streams
/// would count from any address that pings them.
pub(super) async fn stream(
    manager: &SessionManager,
    caps: Capabilities,
    fec: u8,
    app: ApplicationConfig,
    start: BrowserStart,
) -> Result<StreamLink, String> {
    if !manager.gated() {
        return Err("The session is not gated; it streams to no browser.".to_owned());
    }
    let request = library_request(caps, fec, app, &start)?;
    let stream = manager.stream_to_browser(request).await?;
    Ok(stream_link(stream, fec))
}

/// The library's request: the prepared mode, the page's codecs as far as
/// this machine encodes them (best first), its bitrate within the
/// library's bounds and its audio channels.
fn library_request(
    caps: Capabilities,
    fec: u8,
    app: ApplicationConfig,
    start: &BrowserStart,
) -> Result<BrowserStreamRequest, String> {
    let (page, mode) = (&start.page, &start.mode);
    if !BROWSER_WIDTH.contains(&mode.width) || !BROWSER_HEIGHT.contains(&mode.height) {
        return Err(format!(
            "A resolution of {}x{} is not supported.",
            mode.width, mode.height
        ));
    }
    if !BROWSER_FPS.contains(&mode.fps) {
        return Err(format!("A frame rate of {} is not supported.", mode.fps));
    }
    let audio_channels = match page.audio_channels {
        2 => AudioChannels::Stereo,
        6 => AudioChannels::Surround51,
        8 => AudioChannels::Surround71,
        n => {
            return Err(format!(
                "{n} audio channels are not supported (only 2, 6 and 8)."
            ));
        }
    };
    let codecs_10bit: Vec<VideoFormat> = [VideoCodec::Hevc, VideoCodec::Av1, VideoCodec::Pyrowave]
        .into_iter()
        .filter(|codec| page.codecs_10bit.contains(codec))
        .filter(|codec| match codec {
            VideoCodec::Hevc => caps.codecs & healthcheck::CODEC_HEVC_MAIN10 != 0,
            VideoCodec::Pyrowave => caps.pyrowave,
            _ => caps.codecs & healthcheck::CODEC_AV1_MAIN10 != 0,
        })
        .map(video_format)
        .collect();
    if page.hdr && (!caps.hdr || codecs_10bit.is_empty()) {
        return Err("HDR is not possible with this browser on this computer.".to_owned());
    }
    let codecs: Vec<VideoFormat> = [
        VideoCodec::Hevc,
        VideoCodec::H264,
        VideoCodec::Av1,
        VideoCodec::Pyrowave,
    ]
    .into_iter()
    .filter(|codec| page.codecs.contains(codec))
    .filter(|codec| match codec {
        VideoCodec::H264 => caps.codecs & SCM_H264 != 0,
        VideoCodec::Hevc => caps.codecs & SCM_HEVC != 0,
        VideoCodec::Av1 => caps.codecs & SCM_AV1_MAIN8 != 0,
        VideoCodec::Pyrowave => caps.pyrowave,
    })
    .map(video_format)
    .collect();
    if codecs.is_empty() {
        return Err("This browser can decode none of the codecs this computer encodes.".to_owned());
    }
    let kbps = usize::try_from(page.bitrate_kbps.clamp(500, 500_000)).unwrap_or(500);
    let audio =
        AudioConfig::from_channels(audio_channels, 0, audio_channels == AudioChannels::Stereo);
    let audio_bitrate = usize::try_from(audio.stream_config.bitrate).unwrap_or(0);
    Ok(BrowserStreamRequest {
        application: app,
        application_id: start.app_id,
        // Even sizes: the encoder works on 2x2 chroma blocks.
        width: mode.width & !1,
        height: mode.height & !1,
        fps: mode.fps,
        // The whole stream's bitrate, as Moonlight's: FEC and audio fit
        // within it.
        bitrate: video_bitrate_within(kbps * 1000, fec, audio_bitrate),
        codecs,
        codecs_10bit,
        hdr: page.hdr,
        yuv444: page.yuv444,
        audio_channels,
    })
}

fn video_format(codec: VideoCodec) -> VideoFormat {
    match codec {
        VideoCodec::H264 => VideoFormat::H264,
        VideoCodec::Hevc => VideoFormat::Hevc,
        VideoCodec::Av1 => VideoFormat::Av1,
        VideoCodec::Pyrowave => VideoFormat::PyroWave,
    }
}

/// The library's browser stream as the WebTransport server's link. The
/// server dropping its command sender ends the forwarding task, which
/// drops the library's sender and detaches the browser.
fn stream_link(stream: BrowserStream, fec_percent: u8) -> StreamLink {
    let BrowserStream {
        video_format,
        hdr,
        width,
        height,
        fps,
        bitrate,
        audio_layout,
        audio_sample_rate,
        video,
        audio,
        events,
        commands,
    } = stream;
    let video = stream::unfold(video, |mut video| async move {
        let frame = video.recv().await?;
        let frame = VideoFrame {
            data: frame.data,
            key_frame: frame.key_frame,
            recovery: frame.recovery,
            number: frame.frame_number,
            captured_at: frame.captured_at,
        };
        Some((frame, video))
    });
    let audio = stream::unfold(audio, |mut audio| async move {
        let packet = audio.recv().await?;
        Some((packet, audio))
    });
    let events = stream::unfold(events, |mut events| async move {
        let event = match events.recv().await? {
            BrowserEvent::Feedback(packet) => ServerEvent::Feedback(packet),
            BrowserEvent::Ended(reason) => ServerEvent::Ended(reason),
            BrowserEvent::Microphone(app) => ServerEvent::Microphone(app),
        };
        Some((event, events))
    });
    let (commands_tx, mut commands_rx) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(event) = commands_rx.recv().await {
            let Some(command) = command(event) else {
                continue;
            };
            if commands.send(command).await.is_err() {
                break;
            }
        }
    });
    let channels = audio_layout.channels as usize;
    StreamLink {
        params: StreamParams {
            codec: match video_format {
                VideoFormat::H264 => VideoCodec::H264,
                VideoFormat::Hevc => VideoCodec::Hevc,
                VideoFormat::Av1 => VideoCodec::Av1,
                VideoFormat::PyroWave => VideoCodec::Pyrowave,
            },
            hdr,
            width,
            height,
            fps,
            bitrate_kbps: u32::try_from(bitrate / 1000).unwrap_or(u32::MAX),
            fec_percent,
            audio_channels: u8::try_from(channels).unwrap_or(2),
            audio_streams: audio_layout.streams,
            audio_coupled_streams: audio_layout.coupled_streams,
            audio_mapping: audio_layout.mapping[..channels.min(8)].to_vec(),
            audio_sample_rate,
        },
        video: Box::pin(video),
        audio: Box::pin(audio),
        events: Box::pin(events),
        commands: commands_tx,
    }
}

/// The library's command for a page's event; none for an extension
/// control message. podstage's page sends none, and the library would
/// hand one to the session's bitrate control and its extensions
/// (clipboard, cursor), which the browser stream does not offer.
fn command(event: ClientEvent) -> Option<BrowserCommand> {
    Some(match event {
        ClientEvent::Start => BrowserCommand::Start,
        ClientEvent::Input(packet) => BrowserCommand::Input(packet),
        ClientEvent::RequestKeyFrame => BrowserCommand::RequestKeyFrame,
        ClientEvent::InvalidateReferenceFrames { first, last } => {
            BrowserCommand::InvalidateReferenceFrames { first, last }
        }
        ClientEvent::Microphone { sequence, data } => BrowserCommand::Microphone { sequence, data },
        ClientEvent::Stop => BrowserCommand::Stop,
        ClientEvent::Control { kind, .. } => {
            tracing::debug!("dropped the page's control message {kind:#06x}");
            return None;
        }
    })
}

#[cfg(test)]
mod tests {
    use moonshine::config::Config;
    use moonshine::gpu::GpuContext;
    use moonshine::session::manager::SessionSettings;
    use moonshine_ui::stream::StreamRequest;
    use podstage_proto::host::{AppCommand, Mode};

    use super::*;

    fn page(codecs: &str, hdr: bool) -> StreamRequest {
        serde_json::from_value(serde_json::json!({
            "application_id": 99,
            "width": 640, "height": 360, "fps": 30, "bitrate_kbps": 10,
            "codecs": serde_json::from_str::<serde_json::Value>(codecs).expect("codecs"),
            "hdr": hdr,
        }))
        .expect("page request")
    }

    fn start(page: StreamRequest) -> BrowserStart {
        BrowserStart {
            page,
            app: AppCommand {
                title: "Steam Big Picture".into(),
                command: vec!["/usr/local/bin/podstage-session-app".into()],
                steam_integration: true,
            },
            app_id: 7,
            mode: Mode {
                width: 1281,
                height: 721,
                fps: 60,
                fps_millihz: None,
            },
        }
    }

    const H264_HEVC: Capabilities = Capabilities {
        codecs: healthcheck::CODEC_H264 | healthcheck::CODEC_HEVC,
        hdr: false,
        pyrowave: false,
        fps_millihz: false,
        own_guide: false,
        sealed: false,
        beside: false,
    };

    #[test]
    fn test_the_codec_bits_are_the_engine_s() {
        podstage_testkit::covers!("F-RMT-09");
        assert_eq!(
            (SCM_H264, SCM_HEVC, SCM_AV1_MAIN8),
            (
                healthcheck::CODEC_H264,
                healthcheck::CODEC_HEVC,
                healthcheck::CODEC_AV1_MAIN8
            )
        );
    }

    /// A page's extension control message reaches no session: podstage's
    /// page sends none, and forwarded it would set the encoder's bitrate or
    /// reach the library's extensions (clipboard, cursor) beside the
    /// GameStream input.
    #[test]
    fn a_page_s_control_message_reaches_no_session() {
        podstage_testkit::covers!("F-BRS-03");
        let control = ClientEvent::Control {
            kind: 0x5501,
            body: vec![1, 2],
        };
        assert!(command(control).is_none());
        assert!(matches!(
            command(ClientEvent::Start),
            Some(BrowserCommand::Start)
        ));
        assert!(matches!(
            command(ClientEvent::Input(vec![1, 2])),
            Some(BrowserCommand::Input(packet)) if packet == [1, 2]
        ));
    }

    /// A browser stream on a manager the gated RTSP server did not build
    /// is refused before anything starts: on such a manager a client's
    /// streams count from any address that pings it (S2), silently.
    #[tokio::test]
    async fn an_ungated_manager_streams_to_no_browser() {
        podstage_testkit::covers!("F-BRS-03", "F-HST-09");
        let shutdown = async_shutdown::ShutdownManager::new();
        let manager = SessionManager::new(
            SessionSettings::from(&Config::default()),
            "127.0.0.1".to_owned(),
            "stream-b",
            GpuContext::new(),
            shutdown.clone(),
        )
        .expect("manager");
        assert!(!manager.gated());
        let request = start(page(r#"["h264"]"#, false));
        let app = ApplicationConfig::default();
        let wait = std::time::Duration::from_secs(10);
        let streamed = tokio::time::timeout(wait, stream(&manager, H264_HEVC, 20, app, request))
            .await
            .expect("an answer at once");
        assert!(
            streamed.as_ref().err().is_some_and(|e| e.contains("gated")),
            "{:?}",
            streamed.err()
        );
        let _ = shutdown.trigger_shutdown(moonshine::ShutdownReason::AppQuit);
    }

    #[test]
    fn the_prepared_mode_and_app_win_over_the_page() {
        podstage_testkit::covers!("F-BRS-03");
        let app = ApplicationConfig::default();
        let r = library_request(H264_HEVC, 20, app, &start(page(r#"["h264","av1"]"#, false)))
            .expect("request");
        assert_eq!((r.width, r.height, r.fps), (1280, 720, 60));
        assert_eq!(r.application_id, 7);
        // The page's codecs this machine encodes, best first; AV1 it does not.
        assert_eq!(r.codecs, [VideoFormat::H264]);
        // 10 kbit/s asked: the library's floor of 500 kbit/s, FEC and audio
        // inside it.
        assert!(r.bitrate > 0 && r.bitrate < 500_000, "{}", r.bitrate);
    }

    #[test]
    fn a_page_that_decodes_nothing_encoded_here_is_refused() {
        podstage_testkit::covers!("F-BRS-03");
        let none = library_request(
            H264_HEVC,
            20,
            ApplicationConfig::default(),
            &start(page(r#"["av1"]"#, false)),
        );
        assert!(none.err().is_some_and(|e| e.contains("none of the codecs")));
        let hdr = library_request(
            H264_HEVC,
            20,
            ApplicationConfig::default(),
            &start(page(r#"["hevc"]"#, true)),
        );
        assert!(hdr.err().is_some_and(|e| e.contains("HDR")));
    }
}
