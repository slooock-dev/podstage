//! A stand-in for the service's API, for building a UI before the service
//! exists: plain blocking HTTP/1.1 on a unix socket, one request per
//! connection, answering from the recorded JSON in `fixtures/<scenario>/`.
//!
//! It answers the routes of [`ROUTES`], an unknown path with the contract's
//! error body (`not_found`) and a known path with another method with
//! `method_not_allowed`. The start is scripted: the first
//! `POST /api/v1/session/start` is refused with `blocked` and one blocker,
//! the later ones are accepted with a job id; the empty scenario has no
//! sandbox and refuses every start as an unknown sandbox. The first
//! `GET /api/v1/jobs/{job}` of the accepted job answers `running`, every
//! later one `done` with the contract's `Started`; any other id is
//! `not_found`. While the job runs `state` lists it under `jobs`; once the
//! done answer was served `state` and `sandboxes` show the session running.
//! The Sandboxes page's routes answer as the local caller (the unix socket's
//! caller may name any absolute path). `POST /sandboxes/{sid}/sizes` starts
//! the job of that sandbox (lane `maintenance`, one at a time: another start is
//! `busy` with the running job; a rerun gets a fresh id): its first poll
//! answers `running`, later ones `done`, `state` lists it meanwhile, and
//! `GET .../sizes` is `not_found` until a done answer was served. A
//! sandbox the scenario does not hold is `not_found`; a request body that is
//! no object of the route's request shape is `bad_json`.
//! Nothing listens on TCP. The files are embedded, and
//! `test_fixture_answers_match_the_contract` checks each against its
//! contract object, so a fixture cannot drift from the contract.
//!
//! The socket path is the caller's: the service creates its parent folders
//! and removes a stale socket at whatever path it is given. It refuses a
//! path that exists and is no socket, and a socket another process still
//! answers on.

mod routes;
mod sandboxes;
mod script;
mod transport;

pub use transport::{Running, parse_args, serve};

use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Mutex, MutexGuard, PoisonError};

use podstage_proto::contract::Contract;
use serde_json::{Value, json};

const CONTRACT: &str = include_str!("../../../../contracts/client-v2.json");

/// One recorded answer: the file `fixtures/<scenario>/<file>.json`, the
/// contract object it must match and the status it is sent with.
pub struct Recorded {
    pub file: &'static str,
    pub object: &'static str,
    pub status: u16,
}

/// Every file a scenario may hold. `start_blocked` is the answer of the
/// first start (`ErrorBody`, 409), `start_accepted` the later ones;
/// `start_unknown` replaces both in a scenario without a sandbox. The first
/// poll of the accepted job answers `job_running`, every later one
/// `job_done`. From the accepted start on `state` answers `state_starting`
/// (the job listed), once the done answer was served `state_after_start` and
/// `sandboxes` answers `sandboxes_after_start`, each where the scenario has
/// the file.
pub const FILES: &[Recorded] = &[
    Recorded {
        file: "hello",
        object: "Hello",
        status: 200,
    },
    Recorded {
        file: "state",
        object: "State",
        status: 200,
    },
    Recorded {
        file: "state_after_start",
        object: "State",
        status: 200,
    },
    Recorded {
        file: "state_starting",
        object: "State",
        status: 200,
    },
    Recorded {
        file: "sandboxes_after_start",
        object: "SandboxList",
        status: 200,
    },
    Recorded {
        file: "sandboxes",
        object: "SandboxList",
        status: 200,
    },
    Recorded {
        file: "games",
        object: "GameList",
        status: 200,
    },
    Recorded {
        file: "doctor",
        object: "DoctorReport",
        status: 200,
    },
    Recorded {
        file: "start_blocked",
        object: "ErrorBody",
        status: 409,
    },
    Recorded {
        file: "start_accepted",
        object: "JobStarted",
        status: 202,
    },
    Recorded {
        file: "start_unknown",
        object: "ErrorBody",
        status: 400,
    },
    Recorded {
        file: "job_running",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "job_done",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "adoptable",
        object: "AdoptableList",
        status: 200,
    },
    Recorded {
        file: "adoptable_check",
        object: "Adoptable",
        status: 200,
    },
    Recorded {
        file: "sizes_stream_a",
        object: "Sizes",
        status: 200,
    },
    Recorded {
        file: "sizes_run_stream_a",
        object: "JobStarted",
        status: 202,
    },
    Recorded {
        file: "sizes_job_running_stream_a",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "sizes_job_done_stream_a",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "sizes_stream_b",
        object: "Sizes",
        status: 200,
    },
    Recorded {
        file: "sizes_run_stream_b",
        object: "JobStarted",
        status: 202,
    },
    Recorded {
        file: "sizes_job_running_stream_b",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "sizes_job_done_stream_b",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "sizes_stream_c",
        object: "Sizes",
        status: 200,
    },
    Recorded {
        file: "sizes_run_stream_c",
        object: "JobStarted",
        status: 202,
    },
    Recorded {
        file: "sizes_job_running_stream_c",
        object: "Job",
        status: 200,
    },
    Recorded {
        file: "sizes_job_done_stream_c",
        object: "Job",
        status: 200,
    },
];

/// The routes served, as `(method, path, file)`; a `{name}` segment matches
/// any one segment. `file` is the answer's name, or `None` for the preview
/// image; the start, job, state, sandboxes and sizes routes choose their
/// file from the script (`sizes_run` and `sizes` name the stem of a per-sandbox
/// file, `sizes_run_<sid>` and `sizes_<sid>` with `-` written `_`).
pub const ROUTES: &[(&str, &str, Option<&str>)] = &[
    ("GET", "/api/v1/hello", Some("hello")),
    ("GET", "/api/v1/state", Some("state")),
    ("GET", "/api/v1/sandboxes", Some("sandboxes")),
    ("GET", "/api/v1/games", Some("games")),
    ("GET", "/api/v1/doctor", Some("doctor")),
    ("GET", "/api/v1/session/preview.png", None),
    ("POST", "/api/v1/session/start", Some("start_blocked")),
    ("GET", "/api/v1/jobs/{job}", Some("job_running")),
    ("GET", "/api/v1/sandboxes/adoptable", Some("adoptable")),
    ("POST", "/api/v1/sandboxes/{sid}/sizes", Some("sizes_run")),
    ("GET", "/api/v1/sandboxes/{sid}/sizes", Some("sizes")),
];

macro_rules! scenarios {
    ($($name:literal => [$($file:ident),+ $(,)?]),+ $(,)?) => {
        /// The scenario names.
        pub const SCENARIOS: &[&str] = &[$($name),+];

        /// The embedded text of `fixtures/<scenario>/<file>.json`, None
        /// where the scenario has no such file.
        pub fn recorded(scenario: &str, file: &str) -> Option<&'static str> {
            $($(
                if scenario == $name && file == stringify!($file) {
                    return Some(include_str!(concat!(
                        "../../fixtures/", $name, "/", stringify!($file), ".json"
                    )));
                }
            )+)+
            None
        }
    };
}

scenarios! {
    "empty" => [
        hello, state, sandboxes, games, doctor, start_unknown,
        adoptable
    ],
    "one-sandbox" => [
        hello, state, state_starting, state_after_start, sandboxes,
        sandboxes_after_start, games, doctor,
        start_blocked, start_accepted, job_running, job_done,
        adoptable, adoptable_check,
        sizes_stream_a, sizes_run_stream_a, sizes_job_running_stream_a, sizes_job_done_stream_a
    ],
    "three-sandboxes-one-running" => [
        hello, state, state_starting, state_after_start, sandboxes,
        sandboxes_after_start, games, doctor,
        start_blocked, start_accepted, job_running, job_done,
        adoptable, adoptable_check,
        sizes_stream_a, sizes_run_stream_a, sizes_job_running_stream_a, sizes_job_done_stream_a,
        sizes_stream_b, sizes_run_stream_b, sizes_job_running_stream_b, sizes_job_done_stream_b,
        sizes_stream_c, sizes_run_stream_c, sizes_job_running_stream_c, sizes_job_done_stream_c
    ],
}

/// A 1x1 PNG, the preview image of every scenario.
const PREVIEW_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// The `Allow` header of a 405.
    pub allow: Option<String>,
}

/// One scenario and the state of its script.
pub struct Scenario {
    name: &'static str,
    /// The job id the accepted start answers; None without a sandbox.
    job: Option<String>,
    starts: AtomicUsize,
    accepted: AtomicBool,
    polls: AtomicUsize,
    done_served: AtomicBool,
    /// The sizes jobs.
    moves: Mutex<script::Moves>,
    /// Checks a request body against its contract object.
    contract: Contract,
}

impl Scenario {
    pub fn new(name: &str) -> Result<Scenario, String> {
        let Some(known) = SCENARIOS.iter().find(|s| **s == name) else {
            return Err(format!(
                "unknown scenario {name:?}; the scenarios are {}",
                SCENARIOS.join(", ")
            ));
        };
        let job = recorded(known, "start_accepted")
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
            .and_then(|v| v["job"].as_str().map(str::to_owned));
        Ok(Scenario {
            name: known,
            job,
            starts: AtomicUsize::new(0),
            accepted: AtomicBool::new(false),
            polls: AtomicUsize::new(0),
            done_served: AtomicBool::new(false),
            moves: Mutex::new(script::Moves::of(known)),
            contract: Contract::load(CONTRACT).map_err(|e| format!("contract: {e}"))?,
        })
    }

    fn moves(&self) -> MutexGuard<'_, script::Moves> {
        self.moves.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A JSON answer.
pub fn reply(status: u16, value: &Value) -> Response {
    Response {
        status,
        content_type: "application/json",
        body: value.to_string().into_bytes(),
        allow: None,
    }
}

/// The contract's error body.
pub fn error(status: u16, code: &str, detail: &str, allow: Option<&[&str]>) -> Response {
    let extra = allow.map_or(Value::Null, |allow| json!({"allow": allow}));
    let mut out = error_with(status, code, detail, &extra);
    out.allow = allow.map(|a| a.join(", "));
    out
}

/// The contract's error body with the extras of its code (`extra` is an
/// object or null).
pub fn error_with(status: u16, code: &str, detail: &str, extra: &Value) -> Response {
    let mut inner = json!({"code": code, "detail": detail});
    if let (Some(inner), Some(extra)) = (inner.as_object_mut(), extra.as_object()) {
        inner.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Response {
        status,
        content_type: "application/json",
        body: json!({"error": inner}).to_string().into_bytes(),
        allow: None,
    }
}
