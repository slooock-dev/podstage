//! The routes of Steam's games: what the account of a sandbox owns, and the
//! orders to install, update and remove them.

use podstage_core::ops::steam;
use podstage_proto::api::{Empty, SteamGamesQuery, SteamOrderRequest, SteamWork};

use super::{Answer, Handler, Refusal, Reply, Req, client_sid, invalid, picture};
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("steam.games", games),
    ("steam.art", art),
    ("steam.order", order),
    ("steam.cancel", cancel),
];

fn games(shared: &Shared, req: Req) -> Answer {
    let query = asked(&req)?;
    Reply::ok(&steam::games(&shared.ctx, query.sandbox.as_ref())?)
}

fn asked(req: &Req) -> Result<SteamGamesQuery, Refusal> {
    let query: SteamGamesQuery = req.query_as(&["sandbox"], &[], &[])?;
    if let Some(sid) = &query.sandbox {
        client_sid("sandbox", sid.clone())?;
    }
    Ok(query)
}

fn appid(req: &Req) -> Result<u32, Refusal> {
    let appid = req.capture("appid").and_then(|a| a.parse::<u32>().ok());
    appid.ok_or_else(|| invalid("appid", "no Steam app id"))
}

fn art(shared: &Shared, req: Req) -> Answer {
    let query = asked(&req)?;
    let served = steam::art(&shared.ctx, &query, appid(&req)?)?;
    picture(&req, served)
}

fn order(shared: &Shared, req: Req) -> Answer {
    let ask: SteamOrderRequest = req.json()?;
    if let Some(sid) = &ask.sandbox {
        client_sid("sandbox", sid.clone())?;
    }
    listed(shared, steam::order(&shared.ctx, &ask))
}

fn cancel(shared: &Shared, req: Req) -> Answer {
    let Empty {} = req.json()?;
    listed(shared, steam::cancel(&shared.ctx, appid(&req)?))
}

/// The next state is built anew: a remove is over within the age a cached
/// one may have, and a client would see neither its begin nor its end.
fn listed(shared: &Shared, work: podstage_core::error::Result<SteamWork>) -> Answer {
    let work = work?;
    shared.snapshot.invalidate();
    Reply::ok(&work)
}
