//! The checks of a `prepare` request and the answer lines of the
//! streamer's session messages.

use podstage_proto::host::{ErrorAnswer, HostCode, PrepareRequest};
use podstage_proto::stream::exact_fps;
use serde::Serialize;

use crate::engine::{Failed, Keys};

/// The keys of a `prepare`, after the checks of its fields; the error text
/// names the field.
pub(super) fn checked(req: &PrepareRequest) -> Result<Keys, String> {
    let key = parse_key(&req.keys.key).ok_or("keys.key is not 32 hex digits")?;
    if ![2, 6, 8].contains(&req.audio.channels) {
        return Err(format!(
            "audio.channels {} is not 2, 6 or 8",
            req.audio.channels
        ));
    }
    if req.mode.width == 0 || req.mode.height == 0 || req.mode.fps == 0 {
        return Err("mode needs a width, a height and fps above 0".to_owned());
    }
    let mode = &req.mode;
    if mode
        .fps_millihz
        .is_some_and(|m| !exact_fps(mode.fps, m, u32::MAX))
    {
        return Err("mode.fps_millihz does not round to mode.fps".to_owned());
    }
    if req.app.as_ref().is_some_and(|a| a.command.is_empty()) {
        return Err("app.command is empty".to_owned());
    }
    Ok(Keys {
        key,
        key_id: req.keys.key_id,
    })
}

fn parse_key(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

pub(super) fn answer(value: &impl Serialize) -> serde_json::Result<String> {
    serde_json::to_string(value)
}

pub(super) fn refuse(
    id: u64,
    code: HostCode,
    text: impl Into<String>,
) -> serde_json::Result<String> {
    answer(&ErrorAnswer::new(id, code, text))
}

/// `launch_failed` for a launch or resume a `cancel` ended.
pub(super) fn cancelled(id: u64) -> serde_json::Result<String> {
    tracing::info!("a cancel ended the launch under way");
    refuse(id, HostCode::LaunchFailed, "a cancel ended this launch")
}

/// `launch_failed` with the status of the failed launch.
pub(super) fn launch_failed(id: u64, failed: Failed) -> serde_json::Result<String> {
    tracing::warn!(status = failed.status, "launch failed: {}", failed.text);
    let mut e = ErrorAnswer::new(id, HostCode::LaunchFailed, failed.text);
    e.error.status = failed.status;
    answer(&e)
}
