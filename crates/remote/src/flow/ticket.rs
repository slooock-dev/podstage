//! The ticket of a running session, and how the host's refusals of it and of
//! a start read to the user.

use std::thread;
use std::time::Duration;

use podstage_client::{Client, ClientError};
use podstage_proto::api::{HostInfo, NativeTicket, SessionStream, StreamKind, StreamRequest};
use podstage_proto::host::Sends;
use podstage_proto::stream::PlayCodec;
use podstage_proto::{ApiError, Code};

use super::begin::blocked;
use super::{Outcome, Request, Status, Ui};
use crate::play::Player;
use crate::stream::Codec;

/// Extra tries of a ticket request the host does not answer.
pub const STREAM_RETRIES: u32 = 5;
/// The pause between two of them.
pub const RETRY_PAUSE: Duration = Duration::from_secs(2);
/// Fixed parts of the streamer's refusal of another dynamic range.
const RANGE_REFUSED: [&str; 2] = ["The running session streams", "and this client asks for"];

/// Why there is no ticket.
pub(super) enum NoTicket {
    /// The running stream does not fit this client, and why.
    Unfit(Status),
    End(Outcome),
}

/// Refused with a code, as the API words it.
pub(super) fn refusal(e: &ClientError) -> Option<&ApiError> {
    match e {
        ClientError::Api(e) if e.code != Code::Unauthorized => Some(e),
        _ => None,
    }
}

/// The session streams HDR, and SDR was asked; an older host says so in the
/// text alone ([`RANGE_REFUSED`]).
pub(super) fn other_range(e: &ApiError) -> bool {
    let fields = e.extra.fields.as_ref();
    e.code == Code::Invalid && fields.is_some_and(|f| f.contains_key("hdr"))
}

/// Words a refusal of a job or its submit.
pub(super) fn failed_job(ui: &mut dyn Ui, e: ClientError) -> Result<Outcome, ClientError> {
    let Some(refused) = refusal(&e) else {
        return Err(e);
    };
    match refused.blockers.as_ref().and_then(|b| b.first()) {
        Some(first) => ui.status(blocked(first)),
        None => ui.status(Status::StartFailed(refused.detail.clone())),
    }
    Ok(Outcome::Blocked)
}

/// The ticket request of `req` to `host`, which refuses a key it does not
/// know: with `beside` for a stream beside the device that plays. Without,
/// this device plays, and its player can be asked about another one. `hdr`:
/// [`hdr_codecs`].
pub(super) fn ask(
    req: &Request,
    host: &HostInfo,
    beside: Option<Sends>,
    hdr: Vec<PlayCodec>,
) -> StreamRequest {
    StreamRequest {
        sandbox: req.sandbox.clone(),
        fps_millihz: req.fps_millihz.filter(|_| host.fps_millihz),
        own_guide: host.own_guide && beside.is_none(),
        sealed: host.sealed,
        kind: StreamKind::Native,
        mode: req.mode.clone(),
        lets_in: host.beside && beside.is_none(),
        beside,
        hdr,
        game: None,
    }
}

/// The codecs this device shows in HDR, `codec` alone where it is not
/// Automatic; none asks for SDR, which a stream that `runs` in SDR stays.
/// `podstage-play` is asked only where HDR is set, the screen has it on and
/// the host offers it.
pub(super) fn hdr_codecs(
    player: &Player,
    req: &Request,
    host: &HostInfo,
    runs: Option<&SessionStream>,
    codec: Codec,
) -> Vec<PlayCodec> {
    if !req.hdr || !host.hdr || runs.is_some_and(|s| !s.hdr) {
        return Vec::new();
    }
    let shown = player.hdr();
    log::info!("this device shows HDR in {shown:?}");
    shown
        .into_iter()
        .filter(|c| codec == Codec::Auto || codec == *c)
        .filter_map(Codec::fixed)
        .collect()
}

/// The ticket `ask` asks for of the running session, or why there is none.
pub(super) fn ticket(
    client: &Client,
    req: &Request,
    ui: &mut dyn Ui,
    ask: &StreamRequest,
) -> Result<Result<NativeTicket, NoTicket>, ClientError> {
    let mut tries = 0;
    loop {
        match client.play_stream(ask) {
            Ok(ticket) => return Ok(Ok(ticket)),
            Err(ClientError::Down(_)) if tries < STREAM_RETRIES && !ui.cancelled() => {
                tries += 1;
                thread::sleep(req.retry_pause);
            }
            Err(e) => {
                let Some(refused) = refusal(&e) else {
                    return Err(e);
                };
                // Empty when the host does not know the holder.
                let holder = refused.extra.in_use_by.clone().filter(|n| !n.is_empty());
                let end = match (refused.code, holder) {
                    (Code::Busy, Some(name)) => {
                        ui.status(Status::InUse(name));
                        Outcome::Blocked
                    }
                    (Code::Busy, None) => {
                        ui.status(Status::Blocked(Code::Busy));
                        Outcome::Blocked
                    }
                    (Code::NotRunning, _) => {
                        ui.status(Status::SessionEnded);
                        Outcome::Ended
                    }
                    _ if other_range(refused) => {
                        return Ok(Err(NoTicket::Unfit(Status::OtherRange)));
                    }
                    _ if RANGE_REFUSED.iter().all(|p| refused.detail.contains(p)) => {
                        return Ok(Err(NoTicket::Unfit(Status::ResumeRefused)));
                    }
                    _ => {
                        ui.status(Status::Refused(refused.detail.clone()));
                        Outcome::Failed
                    }
                };
                return Ok(Err(NoTicket::End(end)));
            }
        }
    }
}
