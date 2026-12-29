//! The streamer's arguments and its `session.json`
//! (`contracts/session-files-v1.json`, SessionFile).

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::session_files::SessionFile;
use podstage_proto::session_files::limits::SESSION_FILE_BYTES;

/// Where the service binds the share dir in the container.
pub const DEFAULT_CONFIG: &str = "/run/podstage/session.json";

/// The disconnect grace when `session.json` names none.
const DEFAULT_GRACE_S: u64 = 60;

/// `session [--config PATH]`.
pub fn parse_args(args: &[String]) -> Result<PathBuf, String> {
    let mut path = PathBuf::from(DEFAULT_CONFIG);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => {
                path = PathBuf::from(it.next().ok_or("--config needs a path")?);
            }
            other => return Err(format!("session: unknown argument {other}")),
        }
    }
    Ok(path)
}

/// Reads `session.json`. Missing, empty, longer than its bound or not
/// readable as the contract's object: an error naming the file, and the
/// streamer exits. Unknown keys are ignored: the service and the
/// streamer can differ by a version.
pub fn read(path: &Path) -> Result<SessionFile, String> {
    let named = |what: &str| format!("{what} {}", path.display());
    let file = File::open(path).map_err(|e| format!("{}: {e}", named("cannot read")))?;
    let mut text = Vec::new();
    file.take(SESSION_FILE_BYTES + 1)
        .read_to_end(&mut text)
        .map_err(|e| format!("{}: {e}", named("cannot read")))?;
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > SESSION_FILE_BYTES {
        return Err(format!(
            "{} is longer than {SESSION_FILE_BYTES} bytes",
            path.display()
        ));
    }
    serde_json::from_slice(&text).map_err(|e| format!("{} does not read: {e}", path.display()))
}

/// The address the streams listen on.
pub fn address(file: &SessionFile) -> &str {
    file.address.as_deref().unwrap_or("0.0.0.0")
}

/// How long a stream session waits for a client that went away; `None`
/// for `stream_timeout_s` 0, which never ends it.
pub fn grace(file: &SessionFile) -> Option<Duration> {
    match file.stream_timeout_s.unwrap_or(DEFAULT_GRACE_S) {
        0 => None,
        s => Some(Duration::from_secs(s)),
    }
}
