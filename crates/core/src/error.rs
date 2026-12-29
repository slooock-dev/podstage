//! The one error type of the core: a stable code from `podstage-proto`, an
//! English detail, and code-specific extras; the API passes on those the
//! contract names for the code.

use std::io;
use std::path::Path;

use podstage_proto::codes::{ErrorExtra, ExtraMisfit, MisfitKind};
use podstage_proto::{ApiError, Blocker, Code};
use serde::Deserialize;
use serde_json::Value;

/// Code-specific extras (`lock`, `sandbox`, `path`, ...).
pub type Map = serde_json::Map<String, Value>;

/// The extra that holds the blockers of a `blocked` refusal.
const BLOCKERS: &str = "blockers";

/// A refusal or failure. Every error a core function returns carries a
/// code; a front end decides on the code, never on the detail text.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: Code,
    pub detail: String,
    pub extra: Map,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: Code, detail: impl Into<String>) -> Error {
        Error {
            code,
            detail: detail.into(),
            extra: Map::new(),
        }
    }

    /// Adds one extra; a second value for the same key replaces the first.
    /// An extra reaches a client only with a code the contract names for its
    /// key ([`Code::extras`]).
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Error {
        self.extra.insert(key.to_owned(), value.into());
        self
    }

    /// Adds `blockers` as the extra `blockers`, which becomes
    /// `ApiError.blockers` with the code `blocked`.
    pub fn blockers(self, blockers: Vec<Blocker>) -> Error {
        // A Blocker always serialises; were it ever to fail, null under
        // `blockers` makes a `blocked` error malformed (see the API bridge).
        let value = serde_json::to_value(blockers).unwrap_or(Value::Null);
        self.with(BLOCKERS, value)
    }

    /// `Code::Internal` for a failed file operation: "cannot <what> <path>:
    /// <error>", the path also as the extra `path`.
    pub fn io(what: &str, path: &Path, err: &io::Error) -> Error {
        Error::new(
            Code::Internal,
            format!("cannot {what} {}: {err}", path.display()),
        )
        .with("path", path.to_string_lossy().into_owned())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.detail)
    }
}

impl std::error::Error for Error {}

/// `code` and `detail` cross as they are; of the extras only the keys the
/// code carries ([`Code::extras`]): `blockers` as `ApiError.blockers`, the
/// others as their [`ErrorExtra`] fields. Every other extra, a contract key
/// with another code included, is a diagnostic for the CLI and the log and
/// stays here.
///
/// A malformed error is a defect of the function that built it: a carried
/// key whose value does not fit, or a payload the code requires
/// ([`Code::required_extras`]) that is absent, null or empty. It answers
/// `internal` with the detail `malformed <code> error, extra <key>: <detail>`
/// and no extras, and logs the code, the key and a fixed word for what is
/// wrong. Neither carries the value, which can be a path or a user's text.
/// A key the code does not carry is never read.
impl From<Error> for ApiError {
    fn from(e: Error) -> ApiError {
        match carried(e.code, &e.extra) {
            Ok((blockers, extra)) => ApiError {
                code: e.code,
                detail: e.detail,
                blockers,
                extra,
            },
            Err(misfit) => {
                let code = e.code.as_str();
                log::error!("{code}: {misfit}; answered as internal");
                ApiError::new(
                    Code::Internal,
                    format!("malformed {code} error, extra {}: {}", misfit.key, e.detail),
                )
            }
        }
    }
}

/// The extras of `extra` that `code` carries, typed, or the first of them
/// that is malformed.
fn carried(
    code: Code,
    extra: &Map,
) -> std::result::Result<(Option<Vec<Blocker>>, ErrorExtra), ExtraMisfit> {
    let mut blockers = None;
    let mut carried = Map::new();
    for &key in code.extras() {
        let value = extra.get(key);
        if code.required_extras().contains(&key) && value.is_none_or(is_empty) {
            return Err(ExtraMisfit {
                key: key.to_owned(),
                kind: MisfitKind::Missing,
            });
        }
        match value {
            Some(value) if key == BLOCKERS => {
                blockers = Option::<Vec<Blocker>>::deserialize(value).map_err(|e| ExtraMisfit {
                    key: BLOCKERS.to_owned(),
                    kind: MisfitKind::of(&e),
                })?;
                if blockers.iter().flatten().any(Blocker::has_unknown) {
                    return Err(ExtraMisfit {
                        key: BLOCKERS.to_owned(),
                        kind: MisfitKind::Refused,
                    });
                }
            }
            Some(value) => {
                carried.insert(key.to_owned(), value.clone());
            }
            None => {}
        }
    }
    Ok((blockers, ErrorExtra::from_map(&carried)?))
}

/// Null, an empty list or an empty object: no payload.
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}
