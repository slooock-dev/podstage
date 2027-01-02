//! The save routes: the list, status, commands and the save folder candidates.

use podstage_core::ops::saves;
use podstage_proto::api::{SaveCandidatesRequest, SaveCommand};

use super::{Answer, Handler, Reply, Req};
use crate::jobs::Spec;
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("saves.list", list),
    ("saves.status", status),
    ("saves.command", command),
    ("saves.candidates", candidates),
];

fn list(shared: &Shared, req: Req) -> Answer {
    let libs = shared.libraries();
    Reply::ok(&saves::list_with(&shared.ctx, req.caller()?, libs)?)
}

fn status(shared: &Shared, req: Req) -> Answer {
    let (sid, game) = (req.sid("sid")?, req.game("game")?);
    let libs = shared.libraries();
    Reply::ok(&saves::status_with(
        &shared.ctx,
        req.caller()?,
        &sid,
        &game,
        libs,
    )?)
}

fn command(shared: &Shared, req: Req) -> Answer {
    let (sid, game) = (req.sid("sid")?, req.game("game")?);
    let ask: SaveCommand = req.json()?;
    let said = saves::command(&shared.ctx, req.caller()?, &sid, &game, ask)?;
    Reply::ok(&said)
}

fn candidates(shared: &Shared, req: Req) -> Answer {
    let (sid, game) = (req.sid("sid")?, req.game("game")?);
    let ask: SaveCandidatesRequest = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, Some(sid.clone()))?;
    let (ctx, who) = (shared.ctx.clone(), caller.clone());
    let (sid_, game_, walk) = (sid.clone(), game.clone(), ask.clone());
    let id = shared.jobs.start(
        spec,
        || saves::check_candidates(&shared.ctx, &caller, &sid, &game, &ask),
        move |_| saves::candidates(&ctx, &who, &sid_, &game_, &walk),
    )?;
    Reply::started(id)
}
