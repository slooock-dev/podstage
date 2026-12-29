//! Requests from inside a session (0.11 design 6.10, session-files
//! contract `RequestFile`, `AnswerFile`): code in the session writes
//! `HOME/.cache/podstage/request.json`, the service runs it and writes
//! `answer.json` beside it. Only `stop` and `resolve`, only with the
//! session's own `started` stamp, `resolve` only for a game the sandbox
//! shows. No token enters the session.
//!
//! A game can write the file: everything in it is checked before anything
//! runs, and both files are reached below the HOME with no link followed.
//! A resolve checks the desktop first: code in the session cannot see a
//! desktop game that started after the session, and the engine would write
//! that game's host save folder under it, silently (R-SAV-17).

use std::ffi::OsStr;
use std::path::Path;

use podstage_proto::session_files::limits::{ANSWER_FILE_BYTES, REQUEST_FILE_BYTES};
use podstage_proto::session_files::{AnswerFile, RequestFile, RequestOp, paths};
use podstage_proto::{Code, GameId, Sid};
use serde_json::Value;

use crate::config;
use crate::error::{Error, Result};
use crate::fsx;
use crate::games::model::{self, Game, Roots};
use crate::podman::calls;
use crate::run::Ctx;
use crate::saves::host;

use super::lifecycle;
use super::state::{self, Record};

/// What a handled request was answered with, as `answer.json` holds it.
pub type Answer = AnswerFile;

/// Runs the request of `sid`'s session, if one waits: read, removed, run,
/// answered in `answer.json`; the answer. None while the session has no
/// state (the runtime session never has requests) or no request waits. A
/// request is removed before it runs, so a slow run is never started
/// twice. An error when the request or the answer cannot be reached
/// below the HOME (a link on the way, a folder that cannot be read); the
/// refusals of the request itself are answers, not errors.
pub fn handle(ctx: &Ctx, sid: &Sid) -> Result<Option<Answer>> {
    if *sid == Sid::RUNTIME {
        return Ok(None);
    }
    let Some(record) = state::load(ctx, sid)? else {
        return Ok(None);
    };
    let home = record.home.clone();
    let request = Path::new(paths::REQUEST);
    let bytes = match fsx::beneath::read(&home, request, REQUEST_FILE_BYTES) {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => return Ok(None),
        // A link, a folder or a file past the bound at the name: refused
        // as unparsable, and removed like one.
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Err(e.to_string()),
        Err(e) => return Err(Error::io("read", &home.join(request), &e)),
    };
    remove(&home, request)?;
    let answer = match bytes {
        Ok(bytes) => answer(ctx, sid, &record, &bytes),
        Err(why) => refused(None, Code::BadRequest, format!("request.json: {why}")),
    };
    let text = serde_json::to_vec(&answer)
        .map_err(|e| Error::new(Code::Internal, format!("cannot encode answer.json: {e}")))?;
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > ANSWER_FILE_BYTES {
        log::warn!("{sid}: the answer to the request is past its bound and not written");
        return Ok(Some(answer));
    }
    let to = Path::new(paths::ANSWER);
    fsx::beneath::write(&home, to, 0o644, &text)
        .map_err(|e| Error::io("write", &home.join(to), &e))?;
    Ok(Some(answer))
}

/// Removes the request below `home`; a request already gone is fine.
fn remove(home: &Path, request: &Path) -> Result<()> {
    let name = request.file_name().unwrap_or(OsStr::new(""));
    let dir = request.parent().unwrap_or(Path::new(""));
    let removed = fsx::beneath::find_dir(home, dir)
        .and_then(|found| found.map_or(Ok(false), |folder| folder.remove(name)));
    match removed {
        Ok(_) => Ok(()),
        Err(e) => Err(Error::io("remove", &home.join(request), &e)),
    }
}

/// The answer to the request `bytes` of the session `record` names.
fn answer(ctx: &Ctx, sid: &Sid, record: &Record, bytes: &[u8]) -> Answer {
    let req: RequestFile = match serde_json::from_slice(bytes) {
        Ok(req) => req,
        Err(e) => {
            // The answer repeats what reads of it; op and started null
            // when they do not.
            let loose: Option<Value> = serde_json::from_slice(bytes).ok();
            let field = |k: &str| loose.as_ref().and_then(|v| v.get(k)).cloned();
            let op = field("op").and_then(|v| serde_json::from_value::<RequestOp>(v).ok());
            let started = field("started").and_then(|v| v.as_u64());
            let mut answer = refused(None, Code::BadRequest, format!("request.json: {e}"));
            answer.op = op.filter(|_| started.is_some());
            answer.started = started.filter(|_| answer.op.is_some());
            return answer;
        }
    };
    if req.started != record.started {
        log::info!(
            "{sid}: a request names the start at {}, the session started at {}; ignored",
            req.started,
            record.started
        );
        return refused(
            Some(&req),
            Code::Invalid,
            format!(
                "the request names the session started at {}; this session started at {}",
                req.started, record.started
            ),
        );
    }
    let outcome = match req.op {
        RequestOp::Stop => stop(ctx, sid, &req),
        RequestOp::Resolve => resolve(ctx, sid, record, &req),
    };
    match outcome {
        Ok(()) => Answer {
            op: Some(req.op),
            started: Some(req.started),
            game: req.game.clone(),
            ok: true,
            code: None,
            detail: String::new(),
        },
        Err(e) => refused(Some(&req), e.code, e.detail),
    }
}

/// `play.stop` of the session with the request's stamp: the final save
/// reconcile and the stop. A game in a stop request is not read.
fn stop(ctx: &Ctx, sid: &Sid, req: &RequestFile) -> Result<()> {
    if req.keep.is_some() {
        return Err(Error::new(Code::BadRequest, "stop takes no keep"));
    }
    if lifecycle::stop(ctx, sid, Some(req.started))? {
        Ok(())
    } else {
        Err(Error::new(
            Code::NotFound,
            format!("no session of {sid} of the start at {} runs", req.started),
        ))
    }
}

/// The save resolve of the request's game in the running session: shown
/// by the sandbox, the desktop checked before anything else, then the
/// refusals of the save command, from the one function both call
/// ([`host::resolvable`]: no saves, sync off, a lock held, no open
/// conflict), the game running, then the engine in the container.
fn resolve(ctx: &Ctx, sid: &Sid, record: &Record, req: &RequestFile) -> Result<()> {
    let (Some(id), Some(keep)) = (&req.game, req.keep) else {
        return Err(Error::new(
            Code::BadRequest,
            "resolve takes a game and keep",
        ));
    };
    let cfg = config::load(ctx)?;
    let game = shown(ctx, &cfg, sid, id)?;
    host::refuse_desktop(ctx, &game)?;
    let acting = host::resolvable(ctx, &game, Some(sid))?;
    let container = container(ctx, sid, record)?;
    let mut lines =
        host::before_command(ctx, &container, &game, &acting.dir, acting.vault.as_ref())?;
    lines.extend(host::engine(
        ctx,
        &container,
        "resolve",
        &acting.dir,
        keep.as_str(),
    )?);
    for line in lines {
        log::info!("{sid}: {line}");
    }
    Ok(())
}

/// The game `id` among those `sid` shows; `Code::NotShown` otherwise.
fn shown(ctx: &Ctx, cfg: &config::Config, sid: &Sid, id: &GameId) -> Result<Game> {
    let games = model::shown(cfg, &Roots::resolve(&ctx.paths), sid)?;
    games
        .into_iter()
        .find(|g| &g.id == id)
        .ok_or_else(|| Error::new(Code::NotShown, format!("{sid} does not show the game {id}")))
}

/// The container of the session: the id its state names, else this
/// instance's own live row (never a bare name, which can be another
/// instance's).
fn container(ctx: &Ctx, sid: &Sid, record: &Record) -> Result<String> {
    if let Some(id) = &record.container {
        return Ok(id.clone());
    }
    calls::ps_sessions(ctx)?
        .into_iter()
        .find(|row| &row.sid == sid && row.live())
        .map(|row| row.id)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no container of {sid} runs")))
}

/// A refusal of `req` (None: it did not read): ok false, the code and the
/// detail for the user.
fn refused(req: Option<&RequestFile>, code: Code, detail: String) -> Answer {
    Answer {
        op: req.map(|r| r.op),
        started: req.map(|r| r.started),
        game: req.and_then(|r| r.game.clone()),
        ok: false,
        code: Some(code),
        detail,
    }
}
