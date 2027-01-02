//! A device that streams beside the one that plays, on the stream library:
//! its stream, and the control messages between the streamer and the client
//! that plays. Their words are the streamer's
//! ([`podstage_proto::host::beside`]); the library carries the bodies.

use moonshine::session::manager::{GuestRequest, SessionManager};
use moonshine::session::stream::control::GuestPermission;
use podstage_proto::host::Sends;

use super::{Keys, library_keys};

/// A device that streams beside the one that plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Join {
    pub device: String,
    pub keys: Keys,
    pub sends: Sends,
    /// The client takes picture and sound encrypted alone.
    pub sealed: bool,
}

/// A device beside the one that plays, and whether its control stream is
/// connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    pub device: String,
    pub connected: bool,
}

pub(super) fn request(join: Join) -> GuestRequest {
    GuestRequest {
        // For the library's log: no id in full.
        name: join.device.chars().take(8).collect(),
        device: join.device,
        keys: library_keys(&join.keys, join.sealed),
        permission: match join.sends {
            Sends::Watch => GuestPermission::View,
            Sends::Pads => GuestPermission::Controller,
        },
    }
}

pub(super) async fn join(manager: &SessionManager, join: Join) -> Result<(), String> {
    let joined = manager.join_beside(request(join)).await;
    joined.map_err(|refusal| format!("the stream takes no second device now ({refusal:?})"))
}

pub(super) async fn joined(manager: &SessionManager) -> Vec<Joined> {
    let beside = manager.beside().await.into_iter();
    beside
        .map(|guest| Joined {
            device: guest.device,
            connected: guest.connected,
        })
        .collect()
}
