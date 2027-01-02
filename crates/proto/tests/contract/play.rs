//! Full and minimal samples of the `api::play` objects (neutral test data).

use podstage_proto::api::*;
use podstage_proto::host::{Codec, Sends, StreamPhase};
use podstage_proto::session_files::LaunchState;

use super::common::{Sample, full_blocker, gid, sid};
use super::jobs::f_job_summary;

pub fn f_state() -> State {
    State {
        sessions: vec![f_session_entry()],
        sandboxes: vec![f_play_sandbox()],
        jobs: vec![f_job_summary()],
        config_rev: 7,
        limits: f_session_limits(),
        host: f_host_info(),
        old_config_present: true,
        hint: true,
        caller: CallerKind::Local,
        right: DeviceRight::Manage,
        offers: Some(vec![super::handover::f_handover_offer()]),
        wake: "02:00:5e:10:00:0f".parse().ok(),
        steam: Some(super::steam::f_steam_work()),
    }
}

pub fn m_state() -> State {
    State {
        sessions: vec![],
        sandboxes: vec![],
        jobs: vec![],
        config_rev: 7,
        limits: m_session_limits(),
        host: m_host_info(),
        old_config_present: true,
        hint: true,
        caller: CallerKind::Device,
        right: DeviceRight::Play,
        offers: None,
        wake: None,
        steam: None,
    }
}

pub fn f_session_entry() -> SessionEntry {
    SessionEntry {
        sandbox: Some(sid("stream-a")),
        container: "podstage-session-stream-a".into(),
        foreign: true,
        status: SessionStatus::Reserved,
        kind: Some(SessionKind::Library),
        login: true,
        origin: Some(Origin::Surface),
        since: Some(1797490000),
        surface: Some(Surface::Bigpicture),
        steam: Some(true),
        resolution: Some("deck".into()),
        game: Some(f_active_game()),
        perf: Some(f_perf()),
        preview: PreviewState::Off,
        desktop_steam: true,
        desktop_games: vec!["Demo Racer".into()],
        refused: vec![f_game_notice()],
        saves_elsewhere: vec![f_game_notice()],
        stream: Some(f_session_stream()),
        quality: Some(f_quality()),
        first_frame: Some(true),
        launch: Some(f_launch_hold()),
        mouse_keyboard: Some(false),
        lan: Some(true),
    }
}

pub fn m_session_entry() -> SessionEntry {
    SessionEntry {
        sandbox: None,
        container: "podstage-session-stream-a".into(),
        foreign: true,
        status: SessionStatus::Reserved,
        kind: None,
        login: false,
        origin: None,
        since: None,
        surface: None,
        steam: None,
        resolution: None,
        game: None,
        perf: None,
        preview: PreviewState::Off,
        desktop_steam: true,
        desktop_games: vec![],
        refused: vec![],
        saves_elsewhere: vec![],
        stream: None,
        quality: None,
        first_frame: None,
        launch: None,
        mouse_keyboard: None,
        lan: None,
    }
}

pub fn f_launch_hold() -> LaunchHold {
    LaunchHold {
        app: "1234".into(),
        state: LaunchState::Interstitial.into(),
        since: 1797490020,
        name: Some("Example Game".into()),
    }
}

pub fn m_launch_hold() -> LaunchHold {
    LaunchHold {
        app: "1234".into(),
        state: LaunchState::Interstitial.into(),
        since: 1797490020,
        name: None,
    }
}

pub fn f_session_stream() -> SessionStream {
    SessionStream {
        state: StreamPhase::Streaming.into(),
        device: Some("steamdeck".into()),
        since: 1797490010,
        mode: Some(m_mode()),
        codec: Some(Codec::Hevc.into()),
        beside: Some(f_session_guest()),
        can_join: true,
        hdr: true,
    }
}

fn m_mode() -> StreamMode {
    StreamMode {
        width: 1280,
        height: 800,
        fps: 60,
    }
}

fn f_session_guest() -> SessionGuest {
    SessionGuest {
        device: Some("phone".into()),
        sends: Sends::Watch.into(),
    }
}

fn m_session_guest() -> SessionGuest {
    SessionGuest {
        device: None,
        sends: Sends::Pads.into(),
    }
}

pub fn m_session_stream() -> SessionStream {
    SessionStream {
        state: StreamPhase::Idle.into(),
        device: None,
        since: 1797490010,
        mode: None,
        codec: None,
        beside: None,
        can_join: false,
        hdr: false,
    }
}

pub fn f_quality() -> Quality {
    Quality {
        fps: 60.0,
        bitrate_kbps: 20_000.0,
        encode_ms: 4.5,
        round_trip_ms: Some(3.5),
        loss_percent: Some(2.5),
        hint: Some(Hint::Network),
    }
}

pub fn m_quality() -> Quality {
    Quality {
        fps: 0.0,
        bitrate_kbps: 0.0,
        encode_ms: 0.0,
        round_trip_ms: None,
        loss_percent: None,
        hint: None,
    }
}

pub fn f_active_game() -> ActiveGame {
    ActiveGame {
        name: "Example Game".into(),
        appid: Some(480),
        game: Some(gid("example-game")),
    }
}

pub fn m_active_game() -> ActiveGame {
    ActiveGame {
        name: "Example Game".into(),
        appid: None,
        game: None,
    }
}

pub fn f_perf() -> Perf {
    Perf {
        fps: Some(59.9),
        samples: 1,
    }
}

pub fn m_perf() -> Perf {
    Perf {
        fps: None,
        samples: 1,
    }
}

pub fn f_game_notice() -> GameNotice {
    GameNotice {
        game: gid("example-game"),
        name: "Example Game".into(),
        holder: Some(sid("stream-a")),
        at: 1797490030,
    }
}

pub fn m_game_notice() -> GameNotice {
    GameNotice {
        game: gid("example-game"),
        name: "Example Game".into(),
        holder: None,
        at: 1797490030,
    }
}

pub fn f_play_sandbox() -> PlaySandbox {
    PlaySandbox {
        name: sid("stream-a"),
        steam: true,
        surface: Surface::Bigpicture,
        resolution: "deck".into(),
        dynamic_resolution: true,
        status: PlayStatus::Running,
        blockers: vec![full_blocker()],
        allowed: true,
        steam_login: true,
    }
}

pub fn m_play_sandbox() -> PlaySandbox {
    PlaySandbox {
        name: sid("stream-a"),
        steam: true,
        surface: Surface::Bigpicture,
        resolution: "deck".into(),
        dynamic_resolution: true,
        status: PlayStatus::Running,
        blockers: vec![],
        allowed: false,
        steam_login: false,
    }
}

pub fn f_session_limits() -> SessionLimits {
    SessionLimits {
        max_sessions: 3,
        running: 1,
    }
}

pub fn m_session_limits() -> SessionLimits {
    SessionLimits {
        max_sessions: 3,
        running: 1,
    }
}

pub fn f_host_info() -> HostInfo {
    HostInfo {
        library: true,
        name: "podstage".into(),
        fps_millihz: false,
        own_guide: false,
        sealed: false,
        load: Some(f_host_load()),
        up: true,
        port: 47989,
        mouse_keyboard: true,
        beside: false,
        steam_orders: false,
        hdr: false,
        stream_game: false,
    }
}

pub fn m_host_info() -> HostInfo {
    HostInfo {
        library: true,
        name: "podstage".into(),
        fps_millihz: false,
        own_guide: false,
        sealed: false,
        load: None,
        up: false,
        port: 47989,
        mouse_keyboard: false,
        beside: false,
        steam_orders: false,
        hdr: false,
        stream_game: false,
    }
}

pub fn f_host_load() -> HostLoad {
    HostLoad {
        cpu_percent: Some(12.5),
        ram_used_mb: Some(1),
        ram_total_mb: Some(1),
        gpu: Some(f_gpu_load()),
    }
}

pub fn m_host_load() -> HostLoad {
    HostLoad {
        cpu_percent: None,
        ram_used_mb: None,
        ram_total_mb: None,
        gpu: None,
    }
}

pub fn f_gpu_load() -> GpuLoad {
    GpuLoad {
        name: "GPU".into(),
        percent: Some(40.0),
        vram_used_mb: Some(1),
        vram_total_mb: Some(1),
        encoder_sessions: Some(1),
    }
}

pub fn m_gpu_load() -> GpuLoad {
    GpuLoad {
        name: "GPU".into(),
        percent: None,
        vram_used_mb: None,
        vram_total_mb: None,
        encoder_sessions: None,
    }
}

pub fn f_start_request() -> StartRequest {
    StartRequest {
        sandbox: sid("stream-a"),
        resolution: Some("1080p60".into()),
        surface: Some(Surface::Bigpicture),
        force: true,
        close_sandbox_steam: true,
        confirm_desktop_steam: true,
        always_close_desktop_steam: true,
        leave_out_taken_over: true,
        game: Some("steam:1001".into()),
    }
}

pub fn m_start_request() -> StartRequest {
    StartRequest {
        sandbox: sid("stream-a"),
        resolution: None,
        surface: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
        game: None,
    }
}

pub fn f_start_check() -> StartCheck {
    StartCheck {
        blockers: vec![full_blocker()],
    }
}

pub fn m_start_check() -> StartCheck {
    StartCheck { blockers: vec![] }
}

pub fn f_started() -> Started {
    Started {
        sandbox: sid("stream-a"),
        container: "podstage-session-stream-a".into(),
        since: 1797490000,
    }
}

pub fn m_started() -> Started {
    Started {
        sandbox: sid("stream-a"),
        container: "podstage-session-stream-a".into(),
        since: 1797490000,
    }
}

pub fn f_stop_request() -> StopRequest {
    StopRequest {
        sandbox: sid("stream-a"),
        since: Some(1797490000),
    }
}

pub fn m_stop_request() -> StopRequest {
    StopRequest {
        sandbox: sid("stream-a"),
        since: None,
    }
}

pub fn f_stopped() -> Stopped {
    Stopped {
        sandbox: sid("stream-a"),
        stopped: true,
    }
}

pub fn m_stopped() -> Stopped {
    Stopped {
        sandbox: sid("stream-a"),
        stopped: true,
    }
}

pub fn f_preview_query() -> PreviewQuery {
    PreviewQuery {
        sandbox: sid("stream-a"),
    }
}

pub fn m_preview_query() -> PreviewQuery {
    PreviewQuery {
        sandbox: sid("stream-a"),
    }
}

pub fn f_log_query() -> LogQuery {
    LogQuery {
        sandbox: Some(sid("stream-a")),
        cursor: Some("s=1".into()),
        limit: Some(200),
    }
}

pub fn m_log_query() -> LogQuery {
    LogQuery {
        sandbox: None,
        cursor: None,
        limit: None,
    }
}

pub fn f_log_page() -> LogPage {
    LogPage {
        lines: vec![f_log_line()],
        cursor: "s=1".into(),
    }
}

pub fn m_log_page() -> LogPage {
    LogPage {
        lines: vec![],
        cursor: "s=1".into(),
    }
}

pub fn f_log_line() -> LogLine {
    LogLine {
        sandbox: sid("stream-a"),
        t: "2026-12-17T10:00:00.000+01:00".into(),
        msg: "ready".into(),
    }
}

pub fn m_log_line() -> LogLine {
    LogLine {
        sandbox: sid("stream-a"),
        t: "2026-12-17T10:00:00.000+01:00".into(),
        msg: "ready".into(),
    }
}

pub fn f_library_sandbox() -> LibrarySandbox {
    LibrarySandbox {
        name: sid("stream-a"),
        direct: true,
    }
}

pub fn f_library_game() -> LibraryGame {
    LibraryGame {
        id: "steam:1001".into(),
        name: "Example Game".into(),
        source: LibrarySource::Steam,
        origin: Some(GameSource::Heroic),
        size_bytes: Some(1024),
        update: Some(LibraryUpdate::Waiting),
        sandboxes: vec![f_library_sandbox()],
    }
}

pub fn m_library_game() -> LibraryGame {
    LibraryGame {
        id: "example-game".into(),
        name: "Example Game".into(),
        source: LibrarySource::Own,
        origin: None,
        size_bytes: None,
        update: None,
        sandboxes: vec![],
    }
}

pub fn f_game_library() -> GameLibrary {
    GameLibrary {
        games: vec![f_library_game()],
    }
}

pub fn m_game_library() -> GameLibrary {
    GameLibrary { games: vec![] }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(Sample::new(
        "SessionStream",
        f_session_stream(),
        m_session_stream(),
    ));
    out.push(sample!(SessionGuest, f_session_guest(), m_session_guest()));
    out.push(Sample::new("Quality", f_quality(), m_quality()));
    out.push(Sample::new("LaunchHold", f_launch_hold(), m_launch_hold()));
    out.push(sample!(State, f_state(), m_state()));
    out.push(sample!(SessionEntry, f_session_entry(), m_session_entry()));
    out.push(sample!(ActiveGame, f_active_game(), m_active_game()));
    out.push(sample!(Perf, f_perf(), m_perf()));
    out.push(sample!(GameNotice, f_game_notice(), m_game_notice()));
    out.push(sample!(PlaySandbox, f_play_sandbox(), m_play_sandbox()));
    out.push(sample!(
        SessionLimits,
        f_session_limits(),
        m_session_limits()
    ));
    out.push(sample!(HostInfo, f_host_info(), m_host_info()));
    out.push(sample!(HostLoad, f_host_load(), m_host_load()));
    out.push(sample!(GpuLoad, f_gpu_load(), m_gpu_load()));
    out.push(sample!(StartRequest, f_start_request(), m_start_request()));
    out.push(sample!(StartCheck, f_start_check(), m_start_check()));
    out.push(sample!(GameLibrary, f_game_library(), m_game_library()));
    out.push(sample!(LibraryGame, f_library_game(), m_library_game()));
    out.push(sample!(
        LibrarySandbox,
        f_library_sandbox(),
        f_library_sandbox()
    ));
    out.push(sample!(Started, f_started(), m_started()));
    out.push(sample!(StopRequest, f_stop_request(), m_stop_request()));
    out.push(sample!(Stopped, f_stopped(), m_stopped()));
    out.push(sample!(PreviewQuery, f_preview_query(), m_preview_query()));
    out.push(sample!(LogQuery, f_log_query(), m_log_query()));
    out.push(sample!(LogPage, f_log_page(), m_log_page()));
    out.push(sample!(LogLine, f_log_line(), m_log_line()));
}
