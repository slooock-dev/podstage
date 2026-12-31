//! The jobs route: a client reads a job it started until its state is not
//! `running`.

use podstage_proto::Code;

use super::{Answer, Handler, Refusal, Reply, Req};
use crate::server::Shared;

pub static HANDLERS: &[(&str, Handler)] = &[("jobs.get", get)];

/// `GET /api/v1/jobs/{job}`: `not_found` once the job is forgotten, after
/// `JOBS_KEPT` later jobs ended or a restart, and for a device that only
/// plays also where the job is not its own. A job of a local-only route
/// gives its result to the socket caller only.
pub fn get(shared: &Shared, req: Req) -> Answer {
    let id = req.capture("job").unwrap_or_default();
    match shared.jobs.read(id, req.caller.as_ref())? {
        Some(job) => Reply::ok(&job),
        None => Err(Refusal::new(Code::NotFound, format!("no job {id}"))),
    }
}
