//! The routes of a handover ([`crate::handover`]), listed in the tables of
//! `auth` (what the other podstage and the devices call) and `devices` (what
//! the page and the CLI of the new host call).

use podstage_core::auth::rights::Sandboxes;
use podstage_core::ops::devices::Ask;
use podstage_core::ops::handover::{self as ops, Pick};
use podstage_proto::api::{
    Empty, HandoverCodes, HandoverDone, HandoverHosts, HandoverStart, HandoverTake,
};

use super::auth::peer_address;
use super::{Answer, Refusal, Reply, Req, invalid};
use crate::server::Shared;

/// Codes, offers and the device list never go over plain http.
pub(super) fn https_only(req: &Req, field: &str) -> Result<(), Refusal> {
    if req.tls {
        Ok(())
    } else {
        Err(invalid(field, "only over https"))
    }
}

/// `POST /api/v1/auth/handover/codes`. The address the devices are given is
/// the connected peer's.
pub fn codes(shared: &Shared, req: Req) -> Answer {
    https_only(&req, "codes")?;
    let sent: HandoverCodes = req.json()?;
    shared
        .handovers
        .accept(&shared.ctx, &peer_address(&req), &sent)?;
    Reply::ok(&Empty {})
}

/// `POST /api/v1/auth/handover/done`.
pub fn done(shared: &Shared, req: Req) -> Answer {
    https_only(&req, "id")?;
    let ask: HandoverDone = req.json()?;
    ops::done(&shared.ctx, &req.caller()?, &ask.id)?;
    Reply::ok(&Empty {})
}

/// `GET /api/v1/auth/handover/hosts`: takes as long as the search.
pub fn hosts(shared: &Shared, _: Req) -> Answer {
    Reply::ok(&HandoverHosts {
        hosts: shared.handovers.search(shared),
    })
}

/// `POST /api/v1/auth/handover`.
pub fn start(shared: &Shared, req: Req) -> Answer {
    let ask: HandoverStart = req.json()?;
    let started = shared
        .handovers
        .start(shared, &req.caller()?, &ask.address)?;
    Reply::ok(&started)
}

/// `GET /api/v1/auth/handover`.
pub fn read(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&shared.handovers.read(&shared.ctx, &req.caller()?))
}

/// `DELETE /api/v1/auth/handover`.
pub fn cancel(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    shared.handovers.cancel();
    Reply::ok(&Empty {})
}

/// `POST /api/v1/auth/handover/take`.
pub fn take(shared: &Shared, req: Req) -> Answer {
    let ask: HandoverTake = req.json()?;
    let picks = ask
        .devices
        .into_iter()
        .map(|d| Pick {
            id: d.id,
            ask: Ask {
                right: d.right,
                sandboxes: d.sandboxes.map(Sandboxes::from_listed),
            },
        })
        .collect();
    shared.handovers.take(shared, &req.caller()?, picks)?;
    Reply::ok(&Empty {})
}

/// `DELETE /api/v1/auth/handover/invites`.
pub fn withdraw(shared: &Shared, req: Req) -> Answer {
    let _: Empty = req.json()?;
    ops::withdraw(&shared.ctx)?;
    Reply::ok(&Empty {})
}
