//! What the host's state says of a sandbox's session and its stream.

use podstage_proto::Sid;
use podstage_proto::api::{SessionKind, SessionStatus, SessionStream, State, Surface};
use podstage_proto::host::{self, StreamPhase};

use crate::stream::Codec;

/// `true` while the session of `sandbox` runs.
pub fn runs(state: &State, sandbox: &Sid) -> bool {
    state.sessions.iter().any(|s| {
        !s.foreign
            && s.sandbox.as_ref() == Some(sandbox)
            && s.kind != Some(SessionKind::Runtime)
            && s.status != SessionStatus::Reserved
    })
}

/// What the session of `sandbox` shows, or would.
pub(super) fn surface_of(state: &State, sandbox: &Sid) -> Option<Surface> {
    let session = state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox))
        .find_map(|s| s.surface);
    session.or_else(|| {
        let own = state.sandboxes.iter().find(|s| s.name == *sandbox);
        own.map(|s| s.surface)
    })
}

/// The game that runs in the session of `sandbox` in place of `asked` (an id
/// of the host's library); none where no game runs, or that one does.
pub(super) fn other_game(state: &State, sandbox: &Sid, asked: &str) -> Option<String> {
    let running = state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox))
        .find_map(|s| s.game.as_ref())?;
    let own = running.game.as_ref().is_some_and(|id| id.as_str() == asked);
    let steam = running.appid.map(|id| format!("steam:{id}"));
    (!own && steam.as_deref() != Some(asked)).then(|| running.name.clone())
}

/// The stream of `sandbox` a ticket would resume: it keeps its mode and
/// codec, and a resume asking another codec fails at the RTSP handshake.
pub fn running_stream<'a>(state: &'a State, sandbox: &Sid) -> Option<&'a SessionStream> {
    state
        .sessions
        .iter()
        .filter(|s| !s.foreign && s.sandbox.as_ref() == Some(sandbox))
        .filter_map(|s| s.stream.as_ref())
        .find(|s| {
            matches!(
                s.state.known(),
                Some(StreamPhase::Grace | StreamPhase::Streaming)
            )
        })
}

pub(super) fn running_codec(state: &State, sandbox: &Sid) -> Option<Codec> {
    match running_stream(state, sandbox)?.codec.as_ref()?.known()? {
        host::Codec::H264 => Some(Codec::H264),
        host::Codec::Hevc => Some(Codec::Hevc),
        host::Codec::Av1 => Some(Codec::Av1),
        host::Codec::Pyrowave => None,
    }
}
