//! The bridge from the core's `Error` to the contract's `ApiError`: which
//! extras cross with which code, what a malformed error answers, and that
//! every extra key the core sets is decided.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::error::Error;
use podstage_proto::api::StartAnswer;
use podstage_proto::codes::ErrorExtra;
use podstage_proto::{ApiError, Blocker, Code};
use podstage_testkit::covers;
use serde_json::{Value, json};

// ---- crossing --------------------------------------------------------------

/// `err` with every extra the core sets: contract keys and core-only ones.
fn with_every_extra(err: Error) -> Error {
    err.with("fields", json!({"stream_name": "too long"}))
        .with("path", "/srv/stream-a")
        .with("port", 47900)
        .with("proto", "udp")
        .with("lock", "sandbox")
        .with("sandbox", "stream-a")
        .with("offset", 12)
        .with("program", "podman")
}

#[test]
fn test_only_contract_extras_cross_to_the_api() {
    covers!("F-SES-07");
    // A code carries only its own keys; every other key stays core-side.
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let cases = [
        (
            with_every_extra(Error::new(Code::Invalid, "stream_name: too long")),
            json!({"fields": {"stream_name": "too long"}}),
        ),
        (
            with_every_extra(Error::new(Code::Forbidden, "/srv/stream-a is refused")),
            json!({"path": "/srv/stream-a"}),
        ),
        (
            with_every_extra(Error::new(Code::PortBusy, "port 47900/udp is in use")),
            json!({"port": 47900, "proto": "udp"}),
        ),
        (
            with_every_extra(Error::new(Code::ConfigInvalid, "stream_name: too long")),
            json!({}),
        ),
        (
            Error::io("read", Path::new("/srv/stream-a/state.json"), &denied),
            json!({}),
        ),
        // An optional key the code carries may be absent or null.
        (
            Error::new(Code::PortBusy, "port 47900/udp is in use")
                .with("port", Value::Null)
                .with("proto", "udp"),
            json!({"proto": "udp"}),
        ),
    ];
    for (err, crossing) in cases {
        let mut want = json!({"code": err.code, "detail": err.detail});
        let want_map = want.as_object_mut().unwrap();
        want_map.extend(crossing.as_object().unwrap().clone());
        let api = ApiError::from(err.clone());
        assert_eq!(serde_json::to_value(api).unwrap(), want, "{err}");
    }
}

fn start_blockers() -> Vec<Blocker> {
    vec![
        Blocker::new(
            Code::HostLock,
            "a host login of stream-a runs",
            vec![StartAnswer::Force],
        ),
        Blocker {
            choices: Some(vec!["deck".into()]),
            ..Blocker::new(
                Code::ResolutionNeeded,
                "sandbox 'stream-a' has no fixed resolution",
                vec![StartAnswer::Resolution],
            )
        },
    ]
}

#[test]
fn test_blockers_cross_as_blockers() {
    covers!("F-SES-07");
    let err = Error::new(Code::Blocked, "the start is blocked").blockers(start_blockers());
    let api = ApiError::from(err);
    assert_eq!(api.blockers, Some(start_blockers()));
    assert_eq!(api.extra, ErrorExtra::default());
    let json = serde_json::to_value(&api).unwrap();
    assert_eq!(
        json,
        json!({
            "code": "blocked",
            "detail": "the start is blocked",
            "blockers": [
                {"code": "host_lock", "detail": "a host login of stream-a runs",
                 "answers": ["force"]},
                {"code": "resolution_needed",
                 "detail": "sandbox 'stream-a' has no fixed resolution",
                 "answers": ["resolution"], "choices": ["deck"]},
            ],
        })
    );
    // Only `blocked` carries blockers.
    let err = Error::new(Code::Busy, "held elsewhere").blockers(start_blockers());
    assert_eq!(
        ApiError::from(err),
        ApiError::new(Code::Busy, "held elsewhere")
    );
}

// ---- malformed errors ------------------------------------------------------

/// The log lines this thread wrote since the last call, so a test reads
/// only its own.
fn thread_log() -> Vec<String> {
    podstage_testkit::logs::take_thread()
        .into_iter()
        .map(|(level, text)| format!("{level} {text}"))
        .collect()
}

/// The answer to `err` when its carried key `key` does not fit.
fn malformed(err: &Error, key: &str) -> ApiError {
    ApiError::new(
        Code::Internal,
        format!(
            "malformed {} error, extra {key}: {}",
            err.code.as_str(),
            err.detail
        ),
    )
}

/// Converts `err`, expecting the malformed answer for `key` and one log
/// line naming the code, the key and `kind`.
fn assert_malformed(err: Error, key: &str, kind: &str) {
    thread_log();
    assert_eq!(ApiError::from(err.clone()), malformed(&err, key), "{key}");
    let line = format!(
        "ERROR {}: extra {key}: {kind}; answered as internal",
        err.code.as_str()
    );
    assert_eq!(thread_log(), [line]);
}

/// A key the code carries that does not fit is a defect of the function
/// that built the error: the answer is `internal`, naming the code and the
/// key before the original detail, with no extras, and the log names them
/// too. A key the code does not carry is never read, whatever its type.
#[test]
fn test_a_misfit_contract_extra_is_caught() {
    covers!("F-SES-07");
    let port_busy = Error::new(Code::PortBusy, "port 47900/udp is in use").with("proto", "udp");
    assert_malformed(
        port_busy.clone().with("port", "47900"),
        "port",
        "wrong type",
    );
    assert_malformed(port_busy.with("port", 70000), "port", "out of range");
    assert_malformed(
        Error::new(Code::Blocked, "the start is blocked").with("blockers", json!(["host_lock"])),
        "blockers",
        "wrong type",
    );
    let confirm_needed = Error::new(Code::ConfirmNeeded, "the write needs an answer");
    assert_malformed(
        confirm_needed
            .clone()
            .with("confirm", json!(["no_such_question"])),
        "confirm",
        "refused",
    );
    assert_malformed(
        confirm_needed
            .with("confirm", json!(["library_rw"]))
            .with("sandboxes", json!(["adoptable"])),
        "sandboxes",
        "refused",
    );
    assert_malformed(
        Error::new(Code::Invalid, "stream_name: too long").with(
            "fields",
            json!({"stream_name": "too long", "port_base": 47900}),
        ),
        "fields",
        "wrong type",
    );

    thread_log();
    let err = Error::new(Code::Blocked, "the start is blocked")
        .blockers(start_blockers())
        .with("path", 5);
    assert_eq!(ApiError::from(err).blockers, Some(start_blockers()));
    let err = Error::new(Code::Internal, "cannot read").with("port", "47900");
    assert_eq!(
        ApiError::from(err),
        ApiError::new(Code::Internal, "cannot read")
    );
    assert_eq!(thread_log(), Vec::<String>::new());

    // A test of the function that built the error finds the key on the
    // core error itself.
    let err = Error::new(Code::PortBusy, "port 47900/udp is in use").with("port", "47900");
    assert_eq!(ErrorExtra::from_map(&err.extra).unwrap_err().key, "port");
}

/// `blockers` with `blocked` and `confirm` with `confirm_needed` are the
/// code's payload: absent, null or empty, the error is malformed.
#[test]
fn test_a_code_without_its_payload_is_malformed() {
    covers!("F-SES-07");
    for (code, key) in [
        (Code::Blocked, "blockers"),
        (Code::ConfirmNeeded, "confirm"),
    ] {
        let err = Error::new(code, "stream-a needs an answer");
        assert_malformed(err.clone(), key, "missing");
        assert_malformed(err.clone().with(key, Value::Null), key, "missing");
        assert_malformed(err.with(key, json!([])), key, "missing");
    }
    let err = Error::new(Code::Blocked, "the start is blocked").blockers(vec![]);
    assert_malformed(err, "blockers", "missing");
}

/// The value of a misfit can be a path or a user's text; neither the
/// answer nor the log line carries it.
#[test]
fn test_a_malformed_error_never_shows_the_value() {
    covers!("F-SES-07");
    const MARK: &str = "zq7mark";
    let cases = [
        Error::new(Code::PortBusy, "port 47900/udp is in use")
            .with("port", MARK)
            .with("proto", "udp"),
        Error::new(Code::Invalid, "stream_name: too long")
            .with("fields", json!({"zq7mark": "too long", "name": 1})),
        Error::new(Code::SessionRunning, "a sandbox runs")
            .with("sandboxes", json!(["stream-a", "zq7mark/x"])),
        Error::new(Code::Blocked, "the start is blocked").with(
            "blockers",
            json!([{"code": "zq7mark", "detail": "x", "answers": []}]),
        ),
        Error::new(Code::ConfirmNeeded, "the write needs an answer")
            .with("confirm", json!(["zq7mark"])),
    ];
    for err in cases {
        thread_log();
        let api = ApiError::from(err.clone());
        assert_eq!(api.code, Code::Internal, "{err}");
        let log = thread_log();
        assert_eq!(log.len(), 1, "{log:?}");
        for text in [serde_json::to_string(&api).unwrap(), log.join("\n")] {
            assert!(!text.contains(MARK), "{text}");
        }
    }
}

// ---- every extra key is decided --------------------------------------------

/// Extras the core sets for the CLI and the log only; no client sees them.
const CORE_ONLY_EXTRAS: &[&str] = &["errno", "lock", "offset", "program", "sandbox"];

/// `.rs` files under `dir`, sorted.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Every string-literal key after `.with(` or `extra.insert(` in `text`,
/// with its line.
fn literal_keys(text: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for opener in [".with(", "extra.insert("] {
        for (at, _) in text.match_indices(opener) {
            let rest = text[at + opener.len()..].trim_start();
            if let Some(literal) = rest.strip_prefix('"') {
                let key = literal.split('"').next().unwrap_or_default();
                out.push((key.to_owned(), text[..at].matches('\n').count() + 1));
            }
        }
    }
    out
}

/// A plain text scan of `crates/core/src`: it sees a key written as a
/// string literal in `Error::with` or in an insert into an error's `extra`
/// field. It cannot see a key passed through a constant or a variable
/// (`blockers` in `error.rs` is one).
#[test]
fn test_every_extra_key_the_core_sets_is_decided() {
    covers!("F-SES-07");
    // The keys some code carries to a client; the proto test ties each to
    // a field of ApiError.
    let crossing: BTreeSet<&str> = Code::ALL
        .iter()
        .flat_map(|code| code.extras())
        .copied()
        .collect();

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for file in rust_files(&src) {
        let text = fs::read_to_string(&file).unwrap();
        let name = file.strip_prefix(&src).unwrap().display().to_string();
        for (key, line) in literal_keys(&text) {
            seen.entry(key)
                .or_insert_with(|| format!("src/{name}:{line}"));
        }
    }
    let undecided: Vec<String> = seen
        .iter()
        .filter(|(k, _)| !crossing.contains(k.as_str()) && !CORE_ONLY_EXTRAS.contains(&k.as_str()))
        .map(|(k, at)| format!("{k} ({at})"))
        .collect();
    assert!(
        undecided.is_empty(),
        "extra keys that no code carries and not in CORE_ONLY_EXTRAS: {undecided:?}"
    );
    for key in CORE_ONLY_EXTRAS {
        assert!(
            seen.contains_key(*key),
            "{key} is set nowhere, drop it from the list"
        );
        assert!(!crossing.contains(key), "{key}");
    }
}
