//! `request.json` and `answer.json`: End session and resolve run in the
//! service (0.11 design 6.10). The service reads the request once a second,
//! runs it, removes it and writes the answer.

use std::io;
use std::path::Path;

use podstage_core::fsx::beneath;
use podstage_proto::session_files::limits::ANSWER_FILE_BYTES;
use podstage_proto::session_files::paths::{ANSWER, REQUEST};
use podstage_proto::session_files::{RequestFile, RequestOp};
use serde_json::Value;

/// What the service said to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub ok: bool,
    /// The text for the user, empty when ok.
    pub detail: String,
}

fn remove(home: &Path, rel: &str) {
    let rel = Path::new(rel);
    let (Some(dir), Some(name)) = (rel.parent(), rel.file_name()) else {
        return;
    };
    if let Ok(Some(folder)) = beneath::find_dir(home, dir)
        && let Err(e) = folder.remove(name)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove {}: {e}", rel.display());
    }
}

/// Writes the request through a temp file and a rename, so the service
/// never reads half of it. An older answer goes first: it must not be taken
/// for this one's.
pub fn send(home: &Path, request: &RequestFile) -> io::Result<()> {
    remove(home, ANSWER);
    let bytes = serde_json::to_vec(request).map_err(io::Error::other)?;
    beneath::write(home, Path::new(REQUEST), 0o644, &bytes)
}

/// Takes back a request nobody answered: run later it would stop or resolve
/// what the user gave up on.
pub fn cancel(home: &Path) {
    remove(home, REQUEST);
}

/// The answer to `request`, taken once: the file is removed.
pub fn take_answer(home: &Path, request: &RequestFile) -> Option<Answer> {
    let bytes = beneath::read(home, Path::new(ANSWER), ANSWER_FILE_BYTES).ok()??;
    let doc: Value = serde_json::from_slice(&bytes).ok()?;
    let ok = doc.get("ok")?.as_bool()?;
    let op = doc.get("op").and_then(Value::as_str);
    let want = match request.op {
        RequestOp::Stop => "stop",
        RequestOp::Resolve => "resolve",
    };
    // A request the service could not read is answered with op null.
    let unread = op.is_none() && !ok;
    let ours = op == Some(want)
        && doc.get("started").and_then(Value::as_u64) == Some(request.started)
        && doc.get("game").and_then(Value::as_str) == request.game.as_ref().map(|g| g.as_str());
    if !(ours || unread) {
        return None;
    }
    remove(home, ANSWER);
    Some(Answer {
        ok,
        detail: doc
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}
