//! The client every caller of the podstage service uses: the transport,
//! a call for every route of `contracts/client-v2.json` that takes a JSON
//! body or none and answers JSON (typed ones for the routes the surfaces
//! use, plus the preview picture), the job wait and starting the service on
//! demand. The objects sent and read are `podstage-proto` types. [`discover`]
//! finds the podstages of the network.

use std::time::Duration;

use podstage_proto::api::{Body, Media, limits::POLL_JOB_MS, limits::POLL_MISSED_MAX};
use podstage_proto::api::{ErrorBody, Job, JobState, ROUTES, Route};
use podstage_proto::{ApiError, Code};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

mod api;
pub mod discover;
pub mod mdns;
mod service;
mod socket;
mod tls;
mod transport;

pub use podstage_core::paths::Paths;
pub use podstage_core::run::{Runner, SystemRunner};
pub use service::{ensure_service, ensure_service_within};
pub use tls::Fingerprint;
pub use transport::{Download, Transport, normalize_host};

use transport::{Request, Response};

/// Why a call failed. `Api` is the service's own refusal, with its code (boxed: the error
/// body is large);
/// `Down` is no answer (nothing listens, the connection closed or went
/// quiet), which never means the thing asked about is gone; `Protocol` is an
/// answer that is not the contract's (it cannot be framed or does not
/// decode). The last two are of a pinned host, and no request reached it:
/// `OtherCert` is another certificate than the pinned one, `NoTls` a peer
/// that answers without the API over TLS.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ClientError {
    #[error("{}", .0.detail)]
    Api(Box<ApiError>),
    #[error("the service does not answer: {0}")]
    Down(String),
    #[error("the service's answer is not the contract's: {0}")]
    Protocol(String),
    #[error("the host shows another certificate than before")]
    OtherCert(Fingerprint),
    #[error("the host does not answer over TLS: {0}")]
    NoTls(String),
}

/// How long one call may take in all, from connect to the last byte.
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct Client {
    transport: Transport,
    timeout: Duration,
    poll: Duration,
}

/// What a finished job holds: its id and the route's result object.
#[derive(Debug, Clone, PartialEq)]
pub struct JobResult {
    pub id: String,
    pub result: Map<String, Value>,
}

impl JobResult {
    /// The result as the route's result object.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, ClientError> {
        serde_json::from_value(Value::Object(self.result.clone()))
            .map_err(|e| ClientError::Protocol(format!("job {}: {e}", self.id)))
    }
}

impl Client {
    pub fn new(transport: Transport) -> Client {
        Client {
            transport,
            timeout: TIMEOUT,
            poll: Duration::from_millis(POLL_JOB_MS),
        }
    }

    /// The time a whole call may take before it is `Down`; a time too long to
    /// count from now is no limit.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Client {
        self.timeout = timeout;
        self
    }

    /// This client, for the host whose certificate is `cert`
    /// ([`Transport::pinned`]); the clones made before stay as they are.
    #[must_use]
    pub fn with_pin(mut self, cert: Fingerprint) -> Client {
        self.transport = self.transport.pinned(cert);
        self
    }

    /// Pins the certificate of the host for this client and every clone of
    /// it ([`Transport::pin`]).
    pub fn pin(&self, cert: Fingerprint) {
        self.transport.pin(cert);
    }

    /// The certificate this client is pinned to; it speaks TLS only then.
    pub fn pinned(&self) -> Option<Fingerprint> {
        self.transport.pin_of()
    }

    /// The certificate the host shows, for the first contact: a TLS
    /// handshake that takes any certificate whose key signs it. No request.
    pub fn certificate(&self) -> Result<Fingerprint, ClientError> {
        self.transport.certificate(self.timeout)
    }

    /// Starts the download of `target`, an open route, without the token.
    /// Each address gets `connect` to answer, every step after it `stall`;
    /// the whole has no deadline and the body is the caller's to bound.
    pub fn download(
        &self,
        target: &str,
        connect: Duration,
        stall: Duration,
    ) -> Result<Download, ClientError> {
        self.transport.download(target, connect, stall)
    }

    /// The pause between two reads of a job in [`Client::wait_job`].
    #[must_use]
    pub fn with_poll_interval(mut self, poll: Duration) -> Client {
        self.poll = poll;
        self
    }

    /// Calls a route that has no path capture. A GET route's request is its
    /// query, the other methods send it as the JSON body.
    pub fn call<Req: Serialize, Res: DeserializeOwned>(
        &self,
        route: &Route,
        req: &Req,
    ) -> Result<Res, ClientError> {
        self.call_with(route, &[], req)
    }

    /// [`Client::call`] for a route whose path has captures; `params` fill
    /// them in order.
    pub fn call_with<Req: Serialize, Res: DeserializeOwned>(
        &self,
        route: &Route,
        params: &[&str],
        req: &Req,
    ) -> Result<Res, ClientError> {
        let raw = self.send(route, params, req)?;
        decode(&raw.body)
    }

    /// A route that answers an image: the bytes as the service sent them.
    pub(crate) fn call_bytes<Req: Serialize>(
        &self,
        id: &str,
        params: &[&str],
        req: &Req,
    ) -> Result<Vec<u8>, ClientError> {
        let route = route(id)?;
        if !matches!(route.media, Media::Png | Media::Image) {
            return Err(ClientError::Protocol(format!(
                "{id} does not answer an image"
            )));
        }
        Ok(self.send(route, params, req)?.body)
    }

    pub(crate) fn call_at<Req: Serialize, Res: DeserializeOwned>(
        &self,
        id: &str,
        params: &[&str],
        req: &Req,
    ) -> Result<Res, ClientError> {
        self.call_with(route(id)?, params, req)
    }

    fn send<Req: Serialize>(
        &self,
        route: &Route,
        params: &[&str],
        req: &Req,
    ) -> Result<Response, ClientError> {
        let mut target = target(route, params)?;
        let body = match route.body {
            Body::Json => serde_json::to_vec(req).map_err(protocol)?,
            Body::None => {
                let query = query(req)?;
                if !query.is_empty() {
                    target.push('?');
                    target.push_str(&query);
                }
                Vec::new()
            }
            Body::Image => {
                return Err(ClientError::Protocol(format!(
                    "{} takes an image body",
                    route.id
                )));
            }
        };
        let request = Request {
            method: route.method.as_str(),
            target: &target,
            content_type: (route.body == Body::Json).then_some("application/json"),
            body: &body,
        };
        self.exchange(&request)
    }

    /// One exchange; a refusal becomes `Api`.
    fn exchange(&self, request: &Request<'_>) -> Result<Response, ClientError> {
        let raw = self.transport.exchange(request, self.timeout)?;
        if (200..300).contains(&raw.status) {
            return Ok(raw);
        }
        // A request the transport cannot parse gets 400 without a body, the
        // contract's `bad_request`. Every other status without the error
        // body, 414 and 431 included, stays a protocol error that names it.
        if raw.status == Code::BadRequest.http_status() && raw.body.is_empty() {
            return Err(ClientError::Api(Box::new(ApiError::new(
                Code::BadRequest,
                "status 400 without a body",
            ))));
        }
        match serde_json::from_slice::<ErrorBody>(&raw.body) {
            Ok(body) => Err(ClientError::Api(Box::new(body.error))),
            Err(e) => Err(ClientError::Protocol(format!(
                "status {} without the contract's error body: {e}",
                raw.status
            ))),
        }
    }

    /// Reads job `id` until its state is not `running`, handing every read
    /// to `on_step`. The service keeps finished jobs in memory only: after
    /// a restart its job is forgotten and the read is `not_found`, which says
    /// nothing about how the job ended. `Done` is the result; `Failed` and `Blocked` are the
    /// job's own refusal as `Api`. A read the service does not answer is
    /// repeated up to the contract's `poll_missed_max` times in a row, then
    /// the wait ends `Down`.
    pub fn wait_job(
        &self,
        id: &str,
        on_step: &mut dyn FnMut(&Job),
    ) -> Result<JobResult, ClientError> {
        let mut missed = 0u64;
        loop {
            let job = match self.jobs_get(id) {
                Ok(job) => job,
                Err(ClientError::Down(why)) => {
                    missed += 1;
                    if missed >= POLL_MISSED_MAX {
                        return Err(ClientError::Down(why));
                    }
                    std::thread::sleep(self.poll);
                    continue;
                }
                Err(e) => return Err(e),
            };
            missed = 0;
            on_step(&job);
            match job.state {
                JobState::Running => std::thread::sleep(self.poll),
                JobState::Done => {
                    return Ok(JobResult {
                        id: job.id,
                        result: job.result.unwrap_or_default(),
                    });
                }
                // A state of a newer service is none this client can wait on.
                JobState::Failed | JobState::Blocked | JobState::Other(_) => {
                    return Err(ClientError::Api(Box::new(job_error(&job))));
                }
            }
        }
    }
}

/// The refusal a `Failed` or `Blocked` job carries; a job that names no code
/// is `internal`, a blocked one without a code `blocked`.
pub fn job_error(job: &Job) -> ApiError {
    let fallback = if job.state == JobState::Blocked {
        Code::Blocked
    } else {
        Code::Internal
    };
    ApiError {
        code: job.code.unwrap_or(fallback),
        detail: job.error.clone().unwrap_or_default(),
        blockers: (!job.blockers.is_empty()).then(|| job.blockers.clone()),
        extra: job.extra.clone(),
    }
}

fn route(id: &str) -> Result<&'static Route, ClientError> {
    ROUTES
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| ClientError::Protocol(format!("no route {id} in the contract")))
}

fn protocol(e: serde_json::Error) -> ClientError {
    ClientError::Protocol(e.to_string())
}

fn decode<Res: DeserializeOwned>(body: &[u8]) -> Result<Res, ClientError> {
    serde_json::from_slice(body).map_err(protocol)
}

/// `route.path` with its captures filled from `params`, percent-encoded.
fn target(route: &Route, params: &[&str]) -> Result<String, ClientError> {
    let mut given = params.iter();
    let mut out = String::new();
    for (i, segment) in route.path.split('/').enumerate() {
        if i > 0 {
            out.push('/');
        }
        if segment.starts_with('{') && segment.ends_with('}') {
            let value = given.next().ok_or_else(|| {
                ClientError::Protocol(format!("{} needs {segment} in its path", route.id))
            })?;
            out.push_str(&encode(value));
        } else {
            out.push_str(segment);
        }
    }
    if given.next().is_some() {
        return Err(ClientError::Protocol(format!(
            "{} has fewer captures than values given",
            route.id
        )));
    }
    Ok(out)
}

/// The fields of `req` as a query string; a null field is left out.
fn query<Req: Serialize>(req: &Req) -> Result<String, ClientError> {
    let Value::Object(fields) = serde_json::to_value(req).map_err(protocol)? else {
        return Err(ClientError::Protocol("a query is an object".to_owned()));
    };
    let mut pairs = Vec::new();
    for (name, value) in fields {
        let text = match value {
            Value::Null => continue,
            Value::String(s) => s,
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            _ => {
                return Err(ClientError::Protocol(format!(
                    "query field {name} is not a scalar"
                )));
            }
        };
        pairs.push(format!("{}={}", encode(&name), encode(&text)));
    }
    Ok(pairs.join("&"))
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for byte in s.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
