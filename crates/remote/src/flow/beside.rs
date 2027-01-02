//! A stream beside the device that plays a session: its player is asked
//! first. Nothing is started, continued or ended here; the session is the
//! other device's.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use podstage_client::{Client, ClientError};
use podstage_proto::Code;
use podstage_proto::host::{Over, Sends};

use super::ticket::{ask, hdr_codecs, other_range, refusal};
use super::{Outcome, Request, Status, Ui, running_stream, surface_of};
use crate::play::{End, Event, Hands, Player};
use crate::stream::no_common_codec;

/// What the ticket may take: the host answers it once the player did, or
/// its time for that is over.
const ASK_WAIT: Duration = Duration::from_secs(70);

/// What becomes of it; each names the device that plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// Its player is asked.
    Asked(String),
    Declined(String),
    Unanswered(String),
    /// Nobody can be asked now: somebody else is there already, or the
    /// player left.
    NoPlace,
    /// The session streams HDR, and this device does not.
    Hdr,
    /// The stream is over, and why where the host said it.
    Over(Option<Over>, String),
}

/// Streams beside the device that plays `req.sandbox`, sending `sends`,
/// until one of them ends it.
pub(super) fn join(
    client: &Client,
    player: &Player,
    req: &Request,
    sends: Sends,
    ui: &mut dyn Ui,
    quit: &AtomicBool,
) -> Result<Outcome, ClientError> {
    let decoders = player.decoders();
    let state = client.play_state()?;
    let joins = running_stream(&state, &req.sandbox).filter(|s| s.can_join);
    let Some(device) = joins.and_then(|s| s.device.clone()) else {
        ui.status(Status::Beside(Note::NoPlace));
        return Ok(Outcome::Beside);
    };
    ui.status(Status::Beside(Note::Asked(device.clone())));
    let hdr = hdr_codecs(player, req, &state.host, joins, req.stream.codec);
    // Once: another try would ask the player again.
    let asking = client.clone().with_timeout(ASK_WAIT);
    let ticket = match asking.play_stream(&ask(req, &state.host, Some(sends), hdr)) {
        Ok(ticket) => ticket,
        Err(e) => {
            let status = refused(&e, device).ok_or(e)?;
            ui.status(status);
            return Ok(Outcome::Beside);
        }
    };
    if ui.cancelled() {
        return Ok(Outcome::Cancelled);
    }
    ui.host_codecs(ticket.codecs);
    if no_common_codec(&decoders, ticket.codecs) {
        ui.status(Status::NoCodec);
        return Ok(Outcome::Beside);
    }
    ui.status(Status::Streaming);
    // No button of this one opens Steam over the player's game.
    let hands = Hands {
        steam: None,
        ..req.hands
    };
    let surface = surface_of(&state, &req.sandbox);
    let mut why = None;
    let on_event = &mut |e| match e {
        Event::Stats { decode_ms, .. } => ui.decode_ms(decode_ms),
        Event::Over(over) => why = Some(over),
        Event::Connected => {}
    };
    let player = player.clone().beside();
    let end = player.play(&ticket, hands, surface, &req.stream, quit, on_event);
    match end {
        End::Host if why == Some(Over::Ended) => {
            ui.status(Status::SessionEnded);
            return Ok(Outcome::Ended);
        }
        End::Host => ui.status(Status::Beside(Note::Over(why, device))),
        End::Failed { exit, detail } => ui.status(Status::PlayFailed { exit, detail }),
        End::Stopped => return Ok(Outcome::Cancelled),
        End::Disconnected | End::EndSession => {}
    }
    Ok(Outcome::Beside)
}

/// Why the host gave no ticket; None for an error the caller words.
fn refused(e: &ClientError, device: String) -> Option<Status> {
    let refused = refusal(e)?;
    Some(match refused.code {
        Code::Declined => Status::Beside(Note::Declined(device)),
        Code::Unanswered => Status::Beside(Note::Unanswered(device)),
        Code::Busy => Status::Beside(Note::NoPlace),
        Code::NotRunning => Status::SessionEnded,
        _ if other_range(refused) => Status::Beside(Note::Hdr),
        _ => Status::Refused(refused.detail.clone()),
    })
}
