//! What a job is, from its route: its kind, lane, sandbox and whether
//! its route answers only on the socket.

use podstage_core::error::{Error, Result};
use podstage_proto::api::{JobKind, Route};
use podstage_proto::{Code, Sid};

/// The lane a job runs in; one running job per lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lane {
    Session(Sid),
    Maintenance,
    Checks,
}

impl Lane {
    /// `session:<sid>`, `maintenance` or `checks`, as `Job.lane` names it.
    pub fn key(&self) -> String {
        match self {
            Lane::Session(sid) => format!("session:{sid}"),
            Lane::Maintenance => "maintenance".to_owned(),
            Lane::Checks => "checks".to_owned(),
        }
    }
}

/// What a job is: its kind, lane and sandbox, and whether its route
/// answers only on the socket. Built from a route of the table only
/// ([`Spec::for_route`], given the handler's own `req.route`), so no
/// handler types a lane or a kind.
#[derive(Debug, Clone)]
pub struct Spec {
    pub(super) kind: JobKind,
    pub(super) lane: Lane,
    pub(super) sandbox: Option<Sid>,
    pub(super) local_only: bool,
}

impl Spec {
    /// The job `route` starts for a request about `sandbox`.
    ///
    /// How a job route uses it, in its handler:
    /// 1. decode the request and take its sandbox (`client_sid` for a
    ///    field a client fills: it refuses the runtime session's name);
    /// 2. `let spec = Spec::for_route(&req.route, Some(sid))?;` (`None`
    ///    for a route about no sandbox);
    /// 3. `let id = shared.jobs.start(spec, || <gates>, move |job| <work>)?;`
    ///    the gates run on the request thread after the lane check, the
    ///    work on the job's thread with `job` as its `Progress`;
    /// 4. answer `Reply::started(id)`, 202 `{"job": id}`.
    ///
    /// The kind is the route id, the lane the route's lane (`session:<sid>`
    /// keyed by `sandbox`), local-only the route's caller ([`Jobs::read`](super::Jobs::read)).
    /// A route is about a sandbox when its lane is a session lane or its
    /// path captures `{sid}`; such a route needs one, any other takes none.
    /// Refused `internal`, a defect of the table or the handler and never
    /// of the request: a route without a lane, a route id that names no
    /// job kind, a sandbox missing or given against that rule.
    pub fn for_route(route: &Route, sandbox: Option<Sid>) -> Result<Spec> {
        let Some(lane) = route.lane else {
            return Err(Error::new(
                Code::Internal,
                format!("route {} starts no job", route.id),
            ));
        };
        let kind = JobKind::ALL
            .iter()
            .copied()
            .find(|k| k.as_str() == route.id)
            .ok_or_else(|| {
                Error::new(
                    Code::Internal,
                    format!("route {} names no job kind", route.id),
                )
            })?;
        let about_sandbox =
            lane == podstage_proto::api::Lane::Session || route.path.contains("/{sid}");
        let misfit = |why: &str| Error::new(Code::Internal, format!("route {} {why}", route.id));
        let lane = match (lane, &sandbox) {
            _ if about_sandbox && sandbox.is_none() => {
                return Err(misfit("is about a sandbox and names none"));
            }
            _ if !about_sandbox && sandbox.is_some() => {
                return Err(misfit("is about no sandbox and names one"));
            }
            (podstage_proto::api::Lane::Session, Some(sid)) => Lane::Session(sid.clone()),
            (podstage_proto::api::Lane::Session, None) => {
                return Err(misfit("is about a sandbox and names none"));
            }
            (podstage_proto::api::Lane::Maintenance, _) => Lane::Maintenance,
            (podstage_proto::api::Lane::Checks, _) => Lane::Checks,
        };
        Ok(Spec {
            kind,
            lane,
            sandbox,
            local_only: route.caller.refuses_devices(),
        })
    }

    pub fn kind(&self) -> JobKind {
        self.kind
    }

    pub fn lane(&self) -> &Lane {
        &self.lane
    }

    pub fn local_only(&self) -> bool {
        self.local_only
    }
}
