//! The game routes: library, sources, prefixes, backups, artwork, own
//! copies and the folder browser. Each decodes, calls one `ops` function
//! and encodes; the rules live in the core.

use hyper::StatusCode;
use hyper::header::{CACHE_CONTROL, ETAG, HeaderValue, IF_NONE_MATCH};
use podstage_core::ops::{fs, game_files, games};
use podstage_proto::api::{
    ArtQuery, BackupDelete, BackupQuery, BatchAdd, Empty, FsQuery, GameDelete, GameMembership,
    GameNew, GamePatch, Mo2Query, OwnAdd, OwnPath, OwnWrite, PrefixChange, SourceApply, SourceScan,
};
use podstage_proto::{Code, Sid};

use super::{Answer, Body, Handler, Refusal, Reply, Req, client_sid, invalid};
use crate::jobs::Spec;
use crate::server::Shared;
use crate::static_files::matches_etag;

pub static HANDLERS: &[(&str, Handler)] = &[
    ("games.list", list),
    ("games.add", add),
    ("games.leftover", leftover),
    ("games.save", save),
    ("games.delete", delete),
    ("games.status", status),
    ("games.proton_change_clear", proton_change_clear),
    ("games.membership", membership),
    ("games.sources", sources),
    ("games.batch", batch),
    ("games.prefix", prefix),
    ("games.detach", detach),
    ("games.source_check", source_check),
    ("games.source_apply", source_apply),
    ("games.backups", backups),
    ("games.backup_delete", backup_delete),
    ("games.art", art),
    ("games.art_store", art_store),
    ("games.art_discard", art_discard),
    ("games.mo2", mo2),
    ("games.own_add", own_add),
    ("games.own_reset", own_reset),
    ("games.own_read", own_read),
    ("games.own_write", own_write),
    ("games.fs", browse),
];

/// Refuses `_runtime` in a sandbox list of the request.
fn client_sids(field: &str, sids: Option<&[Sid]>) -> Result<(), Refusal> {
    for sid in sids.unwrap_or_default() {
        client_sid(field, sid.clone())?;
    }
    Ok(())
}

fn list(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&games::list(&shared.ctx, req.caller()?)?)
}

fn add(shared: &Shared, req: Req) -> Answer {
    let new: GameNew = req.json()?;
    client_sids("appears_in", new.appears_in.as_deref())?;
    let saved = games::add(&shared.ctx, req.caller()?, new)?;
    Reply::json(StatusCode::CREATED, &saved)
}

fn leftover(shared: &Shared, req: Req) -> Answer {
    Reply::ok(&games::leftover(&shared.ctx, req.caller()?)?)
}

fn save(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let patch: GamePatch = req.json()?;
    client_sids("appears_in", patch.appears_in.as_deref())?;
    Reply::ok(&games::save(&shared.ctx, req.caller()?, &game, patch)?)
}

fn delete(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let ask: GameDelete = req.json()?;
    Reply::ok(&games::delete(&shared.ctx, req.caller()?, &game, ask)?)
}

fn status(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let libs = shared.libraries();
    Reply::ok(&games::status_with(
        &shared.ctx,
        req.caller()?,
        &game,
        libs,
    )?)
}

fn proton_change_clear(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let _: Empty = req.json()?;
    games::clear_proton_change(&shared.ctx, req.caller()?, &game)?;
    Reply::ok(&Empty {})
}

fn membership(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let game = req.game("game")?;
    let ask: GameMembership = req.json()?;
    let saved = games::set_membership(&shared.ctx, req.caller()?, &sid, &game, ask)?;
    Reply::ok(&saved)
}

fn sources(shared: &Shared, req: Req) -> Answer {
    let name = req.capture("source").unwrap_or_default().to_owned();
    let ask: SourceScan = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let (ctx, who) = (shared.ctx.clone(), caller.clone());
    let id = shared.jobs.start(
        spec,
        || games::check_source_rows(&shared.ctx, caller, &name, &ask),
        {
            let (name, ask) = (name.clone(), ask.clone());
            move |_| games::source_rows(&ctx, who, &name, ask)
        },
    )?;
    Reply::started(id)
}

fn batch(shared: &Shared, req: Req) -> Answer {
    let ask: BatchAdd = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let (ctx, who, items) = (shared.ctx.clone(), caller.clone(), ask.clone());
    let id = shared.jobs.start(
        spec,
        || games::check_batch(&shared.ctx, caller, &ask),
        move |job| games::batch_add(&ctx, who, items, job),
    )?;
    Reply::started(id)
}

fn prefix(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let ask: PrefixChange = req.json()?;
    if let Some(from) = &ask.from_sandbox {
        client_sid("from_sandbox", from.clone())?;
    }
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let (ctx, who, id_, change) = (
        shared.ctx.clone(),
        caller.clone(),
        game.clone(),
        ask.clone(),
    );
    let id = shared.jobs.start(
        spec,
        || games::check_set_prefix(&shared.ctx, caller, &game, &ask),
        move |job| games::set_prefix(&ctx, who, &id_, change, job),
    )?;
    Reply::started(id)
}

fn detach(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let _: Empty = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let (ctx, who, id_) = (shared.ctx.clone(), caller.clone(), game.clone());
    let id = shared.jobs.start(
        spec,
        || games::check_detach(&shared.ctx, caller, &game),
        move |job| games::detach(&ctx, who, &id_, job),
    )?;
    Reply::started(id)
}

fn source_check(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let _: Empty = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let (ctx, who, id_) = (shared.ctx.clone(), caller.clone(), game.clone());
    let id = shared.jobs.start(
        spec,
        || games::check_update_from_source(&shared.ctx, caller, &game),
        move |_| games::update_from_source(&ctx, who, &id_, None),
    )?;
    Reply::started(id)
}

fn source_apply(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let ask: SourceApply = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let (ctx, who, id_, apply) = (
        shared.ctx.clone(),
        caller.clone(),
        game.clone(),
        ask.clone(),
    );
    let id = shared.jobs.start(
        spec,
        || {
            games::confirm_codes(ask.confirm.as_deref().unwrap_or_default())?;
            games::check_update_from_source(&shared.ctx, caller, &game)
        },
        move |_| games::update_from_source(&ctx, who, &id_, Some(apply)),
    )?;
    Reply::started(id)
}

fn backups(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let ask: BackupQuery = req.query_as(&["measure"], &[], &["measure"])?;
    Reply::ok(&games::backups(&shared.ctx, req.caller()?, &game, ask)?)
}

fn backup_delete(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let index: u32 = req
        .capture("index")
        .and_then(|i| i.parse().ok())
        .ok_or_else(|| invalid("index", "must be a number"))?;
    let ask: BackupDelete = req.json()?;
    let caller = req.caller()?;
    let spec = Spec::for_route(&req.route, None)?;
    let ctx = shared.ctx.clone();
    let id = shared.jobs.start(
        spec,
        || Ok(()),
        move |_| games::delete_backup(&ctx, caller, &game, index, ask),
    )?;
    Reply::started(id)
}

/// The picture, revalidated on every use (`private, no-cache`): a signed-in
/// device's picture must never sit in a shared cache.
fn art(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let slot = req.capture("slot").unwrap_or_default();
    let ask: ArtQuery = req.query_as(&["v"], &[], &[])?;
    let served = game_files::art(&shared.ctx, req.caller()?, &game, slot, ask)?;
    let fresh = req
        .headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| matches_etag(v, &served.etag));
    let reply = if fresh {
        let mut reply = Reply::bytes(StatusCode::NOT_MODIFIED, served.mime, "");
        reply.body = Body::Bytes(None);
        reply
    } else {
        Reply::bytes(StatusCode::OK, served.mime, served.data)
    };
    let etag = HeaderValue::from_str(&served.etag)
        .map_err(|_| Refusal::new(Code::Internal, "the ETag is no header value"))?;
    Ok(reply
        .header(ETAG, etag)
        .header(CACHE_CONTROL, HeaderValue::from_static("private, no-cache")))
}

fn art_store(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let slot = req.capture("slot").unwrap_or_default();
    let super::ReqBody::Image(data) = &req.body else {
        return Err(Refusal::new(Code::Internal, "the route takes a picture"));
    };
    let stored = game_files::art_store(&shared.ctx, req.caller()?, &game, slot, data)?;
    Reply::ok(&stored)
}

fn art_discard(shared: &Shared, req: Req) -> Answer {
    let game = req.game("game")?;
    let ask: Empty = req.json()?;
    Reply::ok(&game_files::art_discard(
        &shared.ctx,
        req.caller()?,
        &game,
        ask,
    )?)
}

fn mo2(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let ask: Mo2Query = req.query_as(&["target", "args"], &[], &[])?;
    Reply::ok(&game_files::mo2_starts(
        &shared.ctx,
        req.caller()?,
        &sid,
        ask,
    )?)
}

fn own_add(shared: &Shared, req: Req) -> Answer {
    let sid = req.sid("sid")?;
    let ask: OwnAdd = req.json()?;
    client_sids("game.appears_in", ask.game.appears_in.as_deref())?;
    Reply::ok(&game_files::own_add(&shared.ctx, req.caller()?, &sid, ask)?)
}

fn own_reset(shared: &Shared, req: Req) -> Answer {
    let (sid, game) = (req.sid("sid")?, req.game("game")?);
    let ask: OwnPath = req.json()?;
    let file = game_files::own_reset(&shared.ctx, req.caller()?, &sid, &game, ask)?;
    Reply::ok(&file)
}

fn own_read(shared: &Shared, req: Req) -> Answer {
    let (sid, game) = (req.sid("sid")?, req.game("game")?);
    let ask: OwnPath = req.query_as(&["path"], &[], &[])?;
    let text = game_files::own_read(&shared.ctx, req.caller()?, &sid, &game, ask)?;
    Reply::ok(&text)
}

fn own_write(shared: &Shared, req: Req) -> Answer {
    let (sid, game) = (req.sid("sid")?, req.game("game")?);
    let ask: OwnWrite = req.json()?;
    let file = game_files::own_write(&shared.ctx, req.caller()?, &sid, &game, ask)?;
    Reply::ok(&file)
}

fn browse(shared: &Shared, req: Req) -> Answer {
    let ask: FsQuery = req.query_as(&["path", "kind"], &[], &[])?;
    Reply::ok(&fs::list(&shared.ctx, req.caller()?, ask)?)
}
