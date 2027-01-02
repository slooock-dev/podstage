//! The service's own unit and its end: what `settings.service` and
//! `settings.quit` read and do in the core.

use std::time::Duration;

use podstage_proto::api::ServiceQuit;
use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::podman::calls;
use crate::run::{Caller, Cmd, Ctx, Outcome, Silent};
use crate::session::{Listing, SessionInfo, lifecycle, way};
use crate::setup::unit;

/// What a question to the user manager may take.
const SYSTEMCTL_WAIT: Duration = Duration::from_secs(10);

/// The unit of this instance. `active` is None when the user manager did
/// not answer; `enabled` is then false.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitStatus {
    pub installed: bool,
    pub enabled: bool,
    pub active: Option<bool>,
}

pub fn unit_status(ctx: &Ctx, _caller: Caller) -> Result<UnitStatus> {
    let asks = |verb: &str| {
        let cmd = Cmd::new("systemctl")
            .args(["--user", verb, &ctx.paths.unit_name()])
            .timeout(SYSTEMCTL_WAIT);
        match ctx.run.run(&cmd) {
            Outcome::Ran { status, .. } => Some(status == 0),
            Outcome::NoAnswer | Outcome::NotFound => None,
        }
    };
    Ok(UnitStatus {
        installed: unit::read(&ctx.paths)?.is_some(),
        enabled: asks("is-enabled") == Some(true),
        active: asks("is-active"),
    })
}

/// What a quit of the service does with the sessions, before the service
/// ends. With `stop_sessions` every session stops first (the first failed
/// stop is the answer, and the service stays). Without it a session that
/// runs or is reserved refuses (`Code::SessionRunning`), and a listing
/// that found none without an answer refuses too (`Code::NoAnswer`): a
/// session without a state file is then not seen, and read as "none" the
/// quit would report success beside it. The session of an older install
/// does not refuse: it is never stopped from here. `Local` only.
pub fn quit(ctx: &Ctx, caller: Caller, req: ServiceQuit) -> Result<()> {
    if matches!(caller, Caller::Device(_)) {
        return Err(Error::new(Code::LocalOnly, "only a local caller quits"));
    }
    // Steam at work on orders ends with the service that drives it.
    let _way = way::first(ctx, &Silent)?;
    if req.stop_sessions {
        lifecycle::stop_all(ctx)?;
        return Ok(());
    }
    let (listed, listing) = lifecycle::listing(ctx);
    let sids: Vec<&Sid> = listed
        .iter()
        .filter(|s: &&SessionInfo| s.counts())
        .map(|s| &s.sid)
        .collect();
    if sids.is_empty() {
        return match listing {
            Listing::Answered { .. } => Ok(()),
            Listing::NoAnswer(why) => Err(Error::new(Code::NoAnswer, why)),
            Listing::NotListed => Err(Error::new(Code::NoAnswer, "the sessions are not listed")),
        };
    }
    Err(calls::session_running(sids, "stop it first"))
}
