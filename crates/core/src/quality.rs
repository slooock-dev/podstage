//! The stream's figures as the streamer writes them (`stats.json`) and the
//! one hint they give.
//!
//! The share folder is writable by the session, a game included: the file is
//! read with no link followed and nothing blocking on it, and only numbers
//! reach a caller.

use std::path::Path;

pub use podstage_proto::api::{Hint, Quality};
use podstage_proto::session_files::{StatsFile, limits, paths};

use crate::fsx::beneath;

/// A `stats.json` older than this says nothing.
const MAX_AGE_S: u64 = 6;

/// The figures in `share`'s `stats.json` for the session started at
/// `started`, seen at `now` (Unix seconds); none for a missing or unread
/// file, one older than 6 s or from before the start, and while no stream
/// is negotiated.
/// The loss is none where the file marks it unmeasured (the browser
/// stream).
pub fn read(share: &Path, started: u64, now: u64) -> Option<Quality> {
    let bytes = beneath::read(share, Path::new(paths::STATS), limits::STATS_FILE_BYTES).ok()??;
    let file: StatsFile = serde_json::from_slice(&bytes).ok()?;
    if file.at < started || now.saturating_sub(file.at) > MAX_AGE_S {
        return None;
    }
    let stream = file.stream?;
    let mut quality = Quality {
        fps: file.fps,
        bitrate_kbps: file.bitrate_kbps,
        encode_ms: file.encode_ms,
        round_trip_ms: file.round_trip_ms,
        // A loss the client does not report is none, not 0.
        loss_percent: file.loss_percent.filter(|_| !file.loss_unmeasured),
        hint: None,
    };
    quality.hint = hint(&quality, f64::from(stream.fps));
    Some(quality)
}

/// The share of the asked rate, and of the encoder's time, that counts as
/// all of it.
const FULL: f64 = 0.9;

/// The host when fewer frames than `target_fps` come and encoding takes the
/// whole time between two of them, else nothing. The encode time alone says
/// little: a GPU with a still picture lowers its clock. Lost packets give no
/// hint, the figure stands for itself. The device's own rule is the client's.
pub fn hint(quality: &Quality, target_fps: f64) -> Option<Hint> {
    let behind = quality.fps < FULL * target_fps;
    let busy = quality.encode_ms * quality.fps >= FULL * 1000.0;
    (behind && busy).then_some(Hint::Host)
}

/// The sentence of a hint, a catalog key; none for one this version does
/// not give.
pub fn sentence(hint: Hint) -> Option<&'static str> {
    match hint {
        Hint::Host => Some(crate::tr_key!("The host GPU cannot keep up.")),
        Hint::Network | Hint::Other(_) => None,
    }
}

/// The notice of a game not started because its prefix is in use: a
/// catalog key with `{game}` and `{sandbox}`.
pub const RUNS_IN: &str = crate::tr_key!("{game} runs in {sandbox}.");

/// The notice of a game that runs without save sync: a catalog key with
/// `{game}` and `{sandbox}`.
pub const SAVES_IN: &str = crate::tr_key!("Saves of {game} sync in {sandbox} only.");
