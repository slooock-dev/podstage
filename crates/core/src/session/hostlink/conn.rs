//! The connection both host links talk on: the socket, the contract's
//! wire state, the answer wait, and the errors and log lines that name the
//! peer (`head`, `streamer`). Each link keeps its own request loop: their
//! rules for a line before the peer proof differ.

use std::fmt::Display;
use std::io::{self, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::host::{self, MessageType};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{Error, Result};

/// One connection to a head or a streamer.
pub(in crate::session) struct Conn {
    pub(in crate::session) path: PathBuf,
    /// What errors and log lines call the peer.
    noun: &'static str,
    pub(in crate::session) stream: UnixStream,
    pub(in crate::session) reader: BufReader<UnixStream>,
    pub(in crate::session) wire: host::Link,
    /// The pid of the listener's creator in this process's pid namespace;
    /// 0 when the kernel cannot name it here.
    pub(in crate::session) peer: u32,
    /// What a request waits for its answer and its write.
    pub(in crate::session) timeout: Duration,
}

impl Conn {
    /// Connects to `path` as [`super::connect`] does, `noun` naming the
    /// peer; each request waits `timeout`.
    pub(in crate::session) fn open(
        path: PathBuf,
        wait: Duration,
        noun: &'static str,
        timeout: Duration,
    ) -> Result<Conn> {
        let (stream, reader, peer) = super::connect(&path, wait, noun)?;
        Ok(Conn {
            path,
            noun,
            stream,
            reader,
            wire: host::Link::new(),
            peer,
            timeout,
        })
    }

    /// Writes `line` within the answer wait.
    pub(in crate::session) fn write(&self, line: &[u8]) -> io::Result<()> {
        write_line(&self.stream, line, self.timeout)
    }

    /// An answer to an id this request does not wait on: logged, skipped.
    pub(in crate::session) fn late(&mut self, id: u64) {
        let what = match self.wire.answered(id) {
            Some(m) => format!("a late answer to {}", m.as_str()),
            None => "an answer no request waits on".to_owned(),
        };
        log::info!("{}: {what} (id {id}), skipped", self.path.display());
    }

    /// The answer `body` to `message` as `T`; `Code::Internal` when it does
    /// not read as one.
    pub(in crate::session) fn decode<T: DeserializeOwned>(
        &self,
        message: MessageType,
        body: Value,
    ) -> Result<T> {
        serde_json::from_value(body).map_err(|e| {
            Error::new(
                Code::Internal,
                format!(
                    "the {} on {} answered {} with what does not read: {e}",
                    self.noun,
                    self.path.display(),
                    message.as_str()
                ),
            )
        })
    }

    /// No answer to `message` within the answer wait.
    pub(in crate::session) fn silent(&self, message: MessageType) -> Error {
        Error::new(
            Code::NoAnswer,
            format!(
                "the {} on {} gave no answer to {} within {} s",
                self.noun,
                self.path.display(),
                message.as_str(),
                self.timeout.as_secs_f32()
            ),
        )
    }

    /// The connection broke at `message`.
    pub(in crate::session) fn broken(&self, message: MessageType, why: impl Display) -> Error {
        Error::new(
            Code::NoAnswer,
            format!(
                "the connection to the {} on {} broke at {}: {why}",
                self.noun,
                self.path.display(),
                message.as_str()
            ),
        )
    }
}

/// Writes `line` to `stream`, waiting at most `wait` (zero: no bound).
pub(in crate::session) fn write_line(
    mut stream: &UnixStream,
    line: &[u8],
    wait: Duration,
) -> io::Result<()> {
    stream.set_write_timeout(Some(wait).filter(|t| !t.is_zero()))?;
    stream.write_all(line)
}
