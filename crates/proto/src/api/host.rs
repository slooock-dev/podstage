//! The host in `GET /api/v1/state`: what it is, what it takes and its load.

use serde::{Deserialize, Serialize};

/// `load` is sampled only while a session runs. `up`: the head answers on
/// its socket, so Moonlight devices find the host; `port` is the head's
/// port base (`host.port_base`), the port a Moonlight client adds the host
/// by. `mouse_keyboard` is `host.mouse_keyboard`, which the next start
/// takes; a running session keeps its own (`SessionEntry.mouse_keyboard`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    pub name: String,
    pub load: Option<HostLoad>,
    pub up: bool,
    pub port: u16,
    pub mouse_keyboard: bool,
    /// The service takes [`StreamRequest::fps_millihz`](super::StreamRequest::fps_millihz). Absent reads as
    /// false: a service without it refuses a request that carries the key.
    #[serde(default)]
    pub fps_millihz: bool,
    /// It has `GET /api/v1/library` and takes [`StartRequest::game`](super::StartRequest::game); absent is false.
    #[serde(default)]
    pub library: bool,
    /// The service takes [`StreamRequest::own_guide`](super::StreamRequest::own_guide); absent is false.
    #[serde(default)]
    pub own_guide: bool,
    /// The service takes [`StreamRequest::sealed`](super::StreamRequest::sealed); absent is false.
    #[serde(default)]
    pub sealed: bool,
    /// The service takes [`StreamRequest::lets_in`](super::StreamRequest::lets_in) and
    /// [`StreamRequest::beside`](super::StreamRequest::beside); absent is false.
    #[serde(default)]
    pub beside: bool,
    /// It has the routes `steam.games`, `steam.order` and `steam.cancel`; absent is false.
    #[serde(default)]
    pub steam_orders: bool,
    /// `experimental.hdr` is on and the service takes
    /// [`StreamRequest::hdr`](super::StreamRequest::hdr); absent is false.
    #[serde(default)]
    pub hdr: bool,
    /// The service takes [`StreamRequest::game`](super::StreamRequest::game); absent is false.
    #[serde(default)]
    pub stream_game: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostLoad {
    pub cpu_percent: Option<f64>,
    pub ram_used_mb: Option<u64>,
    pub ram_total_mb: Option<u64>,
    pub gpu: Option<GpuLoad>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuLoad {
    pub name: String,
    pub percent: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    /// Always null: no driver counts the streamer's Vulkan encoders.
    pub encoder_sessions: Option<u32>,
}
