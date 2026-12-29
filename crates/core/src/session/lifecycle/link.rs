//! The start's and the stop's words with the session's streamer
//! (`hostlink`, design 6.11): a start ends at a `hello` that names this
//! build's contract and the session; one that gets no such answer stops
//! the container it started and removes its own state. A stop says `stop`
//! to a proven streamer before `podman stop`.

use std::time::Duration;

use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::locks;
use crate::podman::calls::{self, Stopped};
use crate::run::Ctx;
use crate::session::hostlink::{self, Link};

use super::super::state;
use super::STOP_GRACE_S;

/// How long a start waits for its streamer's socket after the settle.
pub const STREAMER_WAIT: Duration = Duration::from_secs(20);
/// One look for the socket per this.
const STREAMER_POLL: Duration = Duration::from_millis(250);

/// The `hello` of `owner`'s start of `sid`, whose container is
/// `container`: the socket looked for every 250 ms for [`STREAMER_WAIT`]
/// on the context's clock, then `hello` with its own answer wait. Another
/// contract (`Code::ImageMissing`), another session in the answer
/// (`Code::Internal`), a streamer whose probe found no codec
/// (`Code::GpuUnknown` with the probe's cause, [`hostlink::no_codec::refusal`]), or
/// no answer (`Code::SessionDied`): the container is stopped and the
/// start's state removed ([`abort`]), and the start fails with that
/// error; the next start probes in a new container. A session left
/// running without a streamer that answers, or one that encodes nothing,
/// would hold its sandbox and ports with nothing to stream, silently.
pub(super) fn greet(ctx: &Ctx, sid: &Sid, owner: &str, container: &str) -> Result<()> {
    let result = hello(ctx, sid);
    if let Err(e) = &result {
        log::warn!("{sid}: the start fails at its hello: {e}");
        abort(ctx, sid, owner, container);
    }
    result
}

fn hello(ctx: &Ctx, sid: &Sid) -> Result<()> {
    let share = ctx.paths.share_dir(sid);
    let deadline = ctx.clock.now() + STREAMER_WAIT;
    let mut link = loop {
        match Link::connect(&share, Duration::ZERO) {
            Ok(link) => break link,
            Err(e) if e.code == Code::NoAnswer && ctx.clock.now() < deadline => {
                ctx.clock.sleep(STREAMER_POLL);
            }
            Err(e) => return Err(silent(sid, &e)),
        }
    };
    let hello = link.hello().map_err(|e| match e.code {
        Code::ImageMissing => e,
        _ => silent(sid, &e),
    })?;
    if hello.session != *sid {
        return Err(Error::new(
            Code::Internal,
            format!(
                "the streamer in the share dir of {sid} serves the session {}",
                hello.session
            ),
        )
        .with("sandbox", sid.as_str()));
    }
    if hello.capabilities.codecs == 0 {
        return Err(hostlink::no_codec::refusal(sid, hello.probe.as_ref()));
    }
    log::info!(
        "{sid}: the streamer answers (build {}, host contract {})",
        hello.build,
        hello.contract
    );
    Ok(())
}

fn silent(sid: &Sid, e: &Error) -> Error {
    Error::new(
        Code::SessionDied,
        format!(
            "the streamer of {sid} did not answer within {} s ({}); the session is stopped, see the session log",
            STREAMER_WAIT.as_secs(),
            e.detail
        ),
    )
    .with("sandbox", sid.as_str())
}

/// Stops `container` and removes `owner`'s state of `sid`, under the
/// session lock, only while that state is still `owner`'s: a stop or
/// another start that took over meanwhile keeps what it holds. No final
/// save reconcile: no game ran, a game starts with a launch. A lock that
/// does not come free, or a podman stop that fails, is logged; the state
/// stays then, and the reap removes it once the container is gone.
fn abort(ctx: &Ctx, sid: &Sid, owner: &str, container: &str) {
    let _guard = match locks::sandbox(ctx, sid, locks::SESSION_WAIT) {
        Ok(guard) => guard,
        Err(e) => {
            log::warn!("{sid}: the container {container} of the failed start stays: {e}");
            return;
        }
    };
    match state::load(ctx, sid) {
        Ok(Some(record)) if record.owner == owner => {}
        _ => return,
    }
    match calls::stop(ctx, container, STOP_GRACE_S) {
        Stopped::Done | Stopped::Absent => {}
        other => {
            log::warn!("{sid}: podman stop of {container} did not succeed: {other:?}");
            return;
        }
    }
    if let Err(e) = state::clear(ctx, sid, Some(owner)) {
        log::warn!("{sid}: the state of the failed start stays: {e}");
    }
}

/// Says `stop` to the streamer of `sid`'s session in `container`, once it
/// is proven to be that container's (`Link::prove`). True when the
/// streamer answered: it ends, and the container ends with it. Every
/// failure (no socket, no answer, no proof) is logged and false: the stop
/// goes on with `podman stop`. The runtime session runs no streamer.
pub(super) fn farewell(ctx: &Ctx, sid: &Sid, container: &str) -> bool {
    if *sid == Sid::RUNTIME {
        return false;
    }
    let said = Link::connect(&ctx.paths.share_dir(sid), Duration::ZERO).and_then(|mut link| {
        link.hello()?;
        link.prove(ctx, container)?;
        link.stop()
    });
    match said {
        Ok(()) => true,
        Err(e) if e.code == Code::NoAnswer => {
            log::info!("{sid}: no streamer to stop: {}", e.detail);
            false
        }
        Err(e) => {
            log::warn!("{sid}: the streamer was not told to stop: {e}");
            false
        }
    }
}
