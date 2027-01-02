//! A full and a minimal sample of every object of
//! `contracts/session-files-v1.json` that has fields: the share folder and
//! the sandbox HOME. The kept 0.10 files are in `samples_kept.rs`.

use podstage_proto::Code;
use podstage_proto::api::{GameKind, PrefixMode, Side, Surface};
use podstage_proto::host::{AppCommand, Codec, Guest, Mode, Sends, StreamPhase, StreamState};
use podstage_proto::ids::{GameId, Sid};
use podstage_proto::session_files::{
    AnswerFile, BuildRecordRef, Chroma, DynamicRange, GamesFile, LaunchFile, LaunchState,
    LockHolderFile, ManifestGame, Ordered, PerfFile, PlayingFile, ReasonCode, RefusedFile,
    RequestFile, RequestOp, SavesElsewhereRecord, SessionFile, StatsFile, StreamInfo, StreamPorts,
    TextMap,
};

use crate::common::{Sample, sample};

fn sid(s: &str) -> Sid {
    Sid::parse(s).unwrap()
}

fn gid(s: &str) -> GameId {
    GameId::parse(s).unwrap()
}

/// In the order given, as games.json keeps it. The samples pass through
/// `serde_json::Value`, which sorts: give the keys in sorted order.
fn texts(pairs: &[(&str, &str)]) -> TextMap {
    Ordered(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

pub const STAMP: u64 = 981_173_106;
pub const ISO: &str = "2001-02-03T04:05:06+00:00";

fn share_dir() -> Vec<Sample> {
    let ports = StreamPorts {
        rtsp: 52026,
        video: 52014,
        control: 52015,
        audio: 52016,
        browser: Some(52216),
    };
    let app = AppCommand {
        title: "Example Game".into(),
        command: vec!["/usr/bin/podstage-session-app".into(), "--surface".into()],
        steam_integration: false,
    };
    let session = SessionFile {
        session: sid("stream-a"),
        address: Some("0.0.0.0".into()),
        ports: ports.clone(),
        stream_timeout_s: Some(60),
        fec_percentage: Some(20),
        keyboard_layout: Some("de".into()),
        keyboard_variant: Some("nodeadkeys".into()),
        guide_hold_ms: Some(2000),
        hdr: true,
        surface: Surface::Podstage.into(),
        app: app.clone(),
        started: STAMP,
        share_dir: "/run/podstage".into(),
        map_guest_addr: Some(std::net::IpAddr::from([169, 254, 1, 2])),
        browser_origins: vec!["https://appassets.androidplatform.net".into()],
        preview_interval_s: Some(10),
    };
    let session_min = SessionFile {
        address: None,
        ports: StreamPorts {
            browser: None,
            ..ports.clone()
        },
        stream_timeout_s: None,
        fec_percentage: None,
        keyboard_layout: None,
        keyboard_variant: None,
        guide_hold_ms: None,
        hdr: false,
        surface: Surface::Bigpicture.into(),
        map_guest_addr: None,
        browser_origins: Vec::new(),
        preview_interval_s: None,
        ..session.clone()
    };
    let mode = Mode {
        width: 1920,
        height: 1080,
        fps: 60,
        fps_millihz: None,
    };
    let guest = Guest {
        device: "cd".repeat(8),
        sends: Sends::Pads.into(),
    };
    let stream = StreamState {
        state: StreamPhase::Grace.into(),
        device: Some("ab".repeat(32)),
        app_id: Some(1_234_567),
        since: STAMP,
        mode: Some(mode.clone()),
        codec: Some(Codec::Av1.into()),
        lets_in: true,
        hdr: true,
        beside: Some(guest.clone()),
    };
    let stream_min = StreamState {
        state: StreamPhase::Idle.into(),
        device: None,
        app_id: None,
        since: STAMP,
        mode: None,
        codec: None,
        lets_in: false,
        hdr: false,
        beside: None,
    };
    let info = StreamInfo {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate: 20_000_000,
        codec: Codec::H264.into(),
        dynamic_range: DynamicRange::Sdr.into(),
        chroma: Chroma::Yuv420.into(),
    };
    let stats = StatsFile {
        at: STAMP,
        fps: 59.9,
        bitrate_kbps: 18_500.5,
        encode_ms: 3.25,
        gpu_encode_ms: Some(1.5),
        frames_total: 3600,
        key_frames_total: 2,
        round_trip_ms: Some(4.0),
        loss_percent: Some(0.5),
        stream: Some(info.clone()),
        loss_unmeasured: true,
    };
    let stats_min = StatsFile {
        gpu_encode_ms: None,
        round_trip_ms: None,
        loss_percent: None,
        stream: None,
        loss_unmeasured: false,
        ..stats.clone()
    };
    let perf = PerfFile {
        schema: 1,
        source: "ferriscope".into(),
        ts: STAMP,
        app_id: 7,
        samples: 120,
        fps: Some(59.9),
    };
    let perf_min = PerfFile {
        samples: 0,
        fps: None,
        ..perf.clone()
    };
    let launch = LaunchFile {
        app: "1234567".into(),
        state: LaunchState::Interstitial.into(),
        since: STAMP,
    };
    vec![
        sample("SessionFile", session, session_min),
        sample(
            "StreamPorts",
            ports.clone(),
            StreamPorts {
                browser: None,
                ..ports
            },
        ),
        sample(
            "AppCommand",
            app.clone(),
            AppCommand {
                command: vec![],
                ..app
            },
        ),
        sample("StreamFile", stream, stream_min),
        sample("Guest", guest.clone(), guest),
        sample(
            "Mode",
            Mode {
                fps_millihz: Some(59_940),
                ..mode.clone()
            },
            mode,
        ),
        sample("StatsFile", stats, stats_min),
        sample("StreamInfo", info.clone(), info),
        sample("PerfFile", perf, perf_min),
        sample("LaunchFile", launch.clone(), launch),
    ]
}

fn manifest_game() -> ManifestGame {
    ManifestGame {
        id: "example-game".into(),
        name: "Example Game".into(),
        kind: GameKind::Proton,
        source: "manual".into(),
        prefix_kind: PrefixMode::Shared,
        argv: vec![
            "/srv/games/Example Game/game.exe".into(),
            "-windowed".into(),
        ],
        cwd: "/srv/games/Example Game".into(),
        env: texts(&[("DXVK_HUD", "fps"), ("WINEDEBUG", "-all")]),
        pv_rw: vec!["/data/games/example-game".into(), "/data/locks".into()],
        pv_ro: vec!["/srv/games/Example Game".into()],
        compat_dir: "/data/games/example-game/prefix".into(),
        compat_external: true,
        proton: "/home/player/.local/share/Steam/compatibilitytools.d/GE-Proton9-20".into(),
        proton_name: "GE-Proton9-20".into(),
        proton_pinned: true,
        gameid: "podstage-example-game".into(),
        lock: "/data/locks/292634db5db1cd75.lock".into(),
        vault: "/data/saves/_shared/example-game".into(),
        build_record: Some(BuildRecordRef {
            path: "/data/games/example-game/proton-build".into(),
            sandbox: sid("stream-a"),
            tool: "proton_experimental".into(),
        }),
        art: texts(&[("grid", "art/example-game-grid.png")]),
        startable: false,
        startable_nosteam: false,
        reason: "Proton GE-Proton9-20 is not installed on the host".into(),
        reason_code: ReasonCode::ProtonMissing,
        reason_args: texts(&[("tool", "GE-Proton9-20")]),
    }
}

fn home() -> Vec<Sample> {
    let game = manifest_game();
    let game_min = ManifestGame {
        build_record: None,
        reason_code: ReasonCode::None,
        ..game.clone()
    };
    let games = GamesFile {
        version: 1,
        sandbox: sid("stream-a"),
        started: STAMP,
        language: "de".into(),
        guide_hold_ms: 2000,
        autostart: "example-game".into(),
        games: vec![game.clone()],
    };
    let build = game.build_record.clone().unwrap();
    let playing = PlayingFile {
        id: gid("example-game"),
        name: "Example Game".into(),
        since: ISO.into(),
        pid: 4242,
        pid_start: Some(777_000),
        started: STAMP,
    };
    let request = RequestFile {
        op: RequestOp::Resolve,
        started: STAMP,
        game: Some(gid("example-game")),
        keep: Some(Side::Sandbox),
    };
    let request_min = RequestFile {
        op: RequestOp::Stop,
        game: None,
        keep: None,
        ..request.clone()
    };
    let answer = AnswerFile {
        op: Some(RequestOp::Resolve),
        started: Some(STAMP),
        game: Some(gid("example-game")),
        ok: false,
        code: Some(Code::HostLock),
        detail: "Example Game runs on the desktop".into(),
    };
    // The answer to a request.json that did not read.
    let answer_min = AnswerFile {
        op: None,
        started: None,
        game: None,
        ok: false,
        code: Some(Code::BadRequest),
        detail: "request.json does not read".into(),
    };
    let refused = RefusedFile {
        game: gid("example-game"),
        since: STAMP,
    };
    let elsewhere = SavesElsewhereRecord {
        since: STAMP,
        started: STAMP - 60,
    };
    let holder = LockHolderFile {
        game: "example-game".into(),
        session: "stream-b".into(),
        since: "2001-02-03T04:05:06+0000".into(),
        pid: 4242,
    };
    let holder_min = LockHolderFile {
        session: String::new(),
        ..holder.clone()
    };
    vec![
        sample(
            "GamesFile",
            games.clone(),
            GamesFile {
                games: vec![],
                autostart: String::new(),
                ..games
            },
        ),
        sample("ManifestGame", game, game_min),
        sample("BuildRecordRef", build.clone(), build),
        sample(
            "PlayingFile",
            playing.clone(),
            PlayingFile {
                pid_start: None,
                ..playing
            },
        ),
        sample("RequestFile", request, request_min),
        sample("AnswerFile", answer, answer_min),
        sample("RefusedFile", refused.clone(), refused),
        sample("SavesElsewhereRecord", elsewhere.clone(), elsewhere),
        sample("LockHolderFile", holder, holder_min),
    ]
}

pub fn all() -> Vec<Sample> {
    let mut out = share_dir();
    out.extend(home());
    out
}
