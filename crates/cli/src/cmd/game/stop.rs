//! How a `game` command ends, and the text of its times and sizes.

use std::process::ExitCode;

use podstage_core::error::Error;
use podstage_proto::Code;

use crate::cmd::{fail, stamp, usage};

/// Why a command ends without success. Exit code 1 for a refusal, 2 for a
/// usage error or a question nothing answered.
pub enum Stop {
    /// A refusal of the core.
    Core(Error),
    /// A usage error clap cannot express.
    Usage(String),
    /// A refusal the CLI words itself.
    No(String),
    /// The command printed all it has to say and ends with 1.
    Failed,
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Core(e)
    }
}

pub type Done = std::result::Result<(), Stop>;

/// Prints what is left to say and answers the exit status.
pub fn exit(done: Done) -> ExitCode {
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Core(e)) => {
            let code = fail(&e);
            if asks_library_rw(&e) {
                eprintln!("pass --library-rw to switch the sandbox to library_rw");
            }
            code
        }
        Err(Stop::Usage(line)) => usage(&line),
        Err(Stop::No(line)) => {
            eprintln!("podstage: {line}");
            ExitCode::FAILURE
        }
        Err(Stop::Failed) => ExitCode::FAILURE,
    }
}

fn asks_library_rw(e: &Error) -> bool {
    e.code == Code::ConfirmNeeded
        && e.extra
            .get("confirm")
            .and_then(|v| v.as_array())
            .is_some_and(|codes| codes.iter().any(|c| c.as_str() == Some("library_rw")))
}

/// [`stamp`] of Unix time `secs`; `never` without one.
pub fn when(secs: Option<u64>) -> String {
    secs.filter(|s| *s != 0)
        .map_or_else(|| "never".to_owned(), stamp)
}

/// `n` bytes in the largest unit below 1024.
pub fn size(mut n: u64) -> String {
    for unit in ["B", "KiB", "MiB"] {
        if n < 1024 {
            return format!("{n} {unit}");
        }
        n /= 1024;
    }
    format!("{n} GiB")
}
