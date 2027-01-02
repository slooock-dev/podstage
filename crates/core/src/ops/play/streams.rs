//! The stream of every running session, for a surface that watches them
//! without building the state.

use std::collections::BTreeMap;

use podstage_proto::Sid;
use podstage_proto::api::SessionStream;

use super::view::session_stream;
use crate::error::Result;
use crate::run::Ctx;
use crate::session::state;

/// Per sandbox with a started session: its stream as `stream.json` says it.
///
/// A read without an answer is no news: read as "no stream", a watcher
/// would announce the running stream as a new one at the next good read and
/// lose a drop in between. So a listing that fails is an error, and a
/// session whose state or stream file does not read keeps what `last` (the
/// previous answer) holds for it. Blocks: reads files.
pub fn streams(
    ctx: &Ctx,
    last: &BTreeMap<Sid, SessionStream>,
) -> Result<BTreeMap<Sid, SessionStream>> {
    Ok(state::sids(ctx)?
        .into_iter()
        .filter_map(|sid| {
            let kept = || last.get(&sid).cloned();
            let stream = match state::load_session(ctx, &sid) {
                Ok(Some(record)) if record.container.is_some() => {
                    // A stream from before this start is another session's.
                    session_stream(ctx, &sid, Some(record.started))
                        .or_else(|| kept().filter(|s| s.since >= record.started))
                }
                Ok(_) => None,
                Err(_) => kept(),
            };
            Some((sid, stream?))
        })
        .collect())
}
