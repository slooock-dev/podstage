//! The lines on stdout, one JSON object each, and the exit code. The client
//! follows these lines instead of reading a log; nothing else is written to
//! stdout (diagnostics go to stderr).

use std::io::Write;
use std::panic::Location;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_proto::host::Over;
use serde::Serialize;

pub use podstage_proto::stream::PlayCodec as Codec;

/// A final entry of the overlay. `end_session`: the client stops the
/// session; this process disconnects either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Disconnect,
    EndSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The user (overlay, window, SIGTERM).
    User,
    /// The host ended the stream.
    Host,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Connecting,
    /// The negotiated stream: pixels and frames per second.
    Connected {
        codec: Codec,
        width: u32,
        height: u32,
        fps: u32,
    },
    /// Of the last second: pictures presented per second, decode time in
    /// ms (frame assembled to picture decoded), round trip in ms, share of
    /// frames lost on the network in percent.
    Stats {
        fps: f64,
        decode_ms: f64,
        rtt_ms: u32,
        loss_pct: f64,
    },
    Menu {
        choice: Choice,
    },
    /// Why the host ends this stream beside another device's: before `ended`,
    /// where the host says it.
    Over {
        why: Over,
    },
    /// The last line. `detail` is an English diagnostic; the client shows
    /// exit 2's detail only cleaned (control characters dropped) and bounded
    /// (200 characters), under the catalog sentence.
    Ended {
        reason: Reason,
        detail: String,
    },
    /// The one line of `--decoders`: the codecs a software decoder of this
    /// build decodes.
    Decoders {
        codecs: Vec<Codec>,
    },
    /// The one line of `--hdr`: the codecs this device shows in HDR, none
    /// where the screen or the GPU does not.
    Hdr {
        codecs: Vec<Codec>,
    },
}

/// The exit code of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Ended by the user or the host.
    Ok = 0,
    /// The connection failed or broke.
    Connect = 2,
    /// No decoder decodes the stream.
    Decode = 3,
    /// No usable ticket.
    Ticket = 4,
    /// The ciphers the ticket promises are not all on: nothing streamed.
    Unsealed = 5,
    /// The session is HDR and this device does not show it: no wrong
    /// colours in its place.
    Hdr = 6,
}

/// How the stream ended: the `ended` line and the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub reason: Reason,
    pub exit: Exit,
    pub detail: String,
}

impl End {
    fn new(reason: Reason, exit: Exit, detail: impl Into<String>) -> End {
        End {
            reason,
            exit,
            detail: detail.into(),
        }
    }

    pub fn user(detail: impl Into<String>) -> End {
        End::new(Reason::User, Exit::Ok, detail)
    }

    pub fn host(detail: impl Into<String>) -> End {
        End::new(Reason::Host, Exit::Ok, detail)
    }

    pub fn connect(detail: impl Into<String>) -> End {
        End::new(Reason::Error, Exit::Connect, detail)
    }

    pub fn decode(detail: impl Into<String>) -> End {
        End::new(Reason::Error, Exit::Decode, detail)
    }

    pub fn ticket(detail: impl Into<String>) -> End {
        End::new(Reason::Error, Exit::Ticket, detail)
    }

    pub fn unsealed() -> End {
        let detail = "the host's encryption did not come through the handshake";
        End::new(Reason::Error, Exit::Unsealed, detail)
    }

    pub fn hdr(detail: impl Into<String>) -> End {
        End::new(Reason::Error, Exit::Hdr, detail)
    }

    pub fn event(&self) -> Event {
        Event::Ended {
            reason: self.reason,
            detail: self.detail.clone(),
        }
    }
}

/// The `ended` line is written once: by the main loop or by the panic hook,
/// whichever comes first.
#[derive(Debug, Default)]
pub struct Once(AtomicBool);

impl Once {
    /// True for the first caller only.
    pub fn first(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

/// The end a panic reports. The detail names only the place: a panic
/// message may hold values, and the process holds the session keys. Before
/// the ticket was taken it counts as a ticket failure (4), afterwards as a
/// broken stream (2).
pub fn panicked(at: Option<&Location<'_>>, ticket_taken: bool) -> End {
    let at = at.map_or_else(
        || "an unknown place".to_owned(),
        |l| format!("{}:{}", l.file(), l.line()),
    );
    let detail = format!("podstage-play failed at {at}");
    if ticket_taken {
        End::connect(detail)
    } else {
        End::ticket(detail)
    }
}

/// Writes events to `out`, one line each, flushed at once: the client acts
/// on a line as it comes. JSON escapes every line break inside a value, so a
/// line is always one whole object.
pub struct Emitter<W: Write> {
    out: W,
}

impl<W: Write> Emitter<W> {
    pub fn new(out: W) -> Emitter<W> {
        Emitter { out }
    }

    /// A failed write (the client went away) is dropped: the stream runs
    /// until something ends it.
    pub fn emit(&mut self, event: &Event) {
        let Ok(mut line) = serde_json::to_vec(event) else {
            return;
        };
        line.push(b'\n');
        let _ = self.out.write_all(&line).and_then(|()| self.out.flush());
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}
