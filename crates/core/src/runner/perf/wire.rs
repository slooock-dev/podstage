//! The few Wayland wire messages the frame time probe speaks: a client
//! over one Unix socket, no descriptor passing. A message is the object
//! id, then `size << 16 | opcode` (both u32 in host order, size with the
//! 8 header bytes), then its arguments: u32 values, strings as their
//! length with the NUL and the bytes padded to 4.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// `wl_display`, the one object a client starts with.
pub const DISPLAY: u32 = 1;

/// The longest message the protocol allows.
const MAX_MESSAGE: usize = 4096;

/// The shortest read timeout a socket takes: zero means none.
const MIN_WAIT: Duration = Duration::from_millis(1);

/// One argument of a request.
pub enum Arg<'a> {
    /// `uint`, `int` bits, `object` and `new_id`.
    Uint(u32),
    Str(&'a str),
}

/// One event: the object it is for, its opcode, its argument bytes.
#[derive(Debug)]
pub struct Event {
    pub object: u32,
    pub opcode: u16,
    pub body: Vec<u8>,
}

impl Event {
    /// The u32 argument at byte `at` of the body.
    pub fn uint(&self, at: usize) -> Option<u32> {
        let bytes = self.body.get(at..at + 4)?;
        Some(u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// The string argument at byte `at` and the byte after it.
    pub fn string(&self, at: usize) -> Option<(String, usize)> {
        let len = usize::try_from(self.uint(at)?).ok()?;
        let start = at + 4;
        let bytes = self.body.get(start..start + len)?;
        let text = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        Some((
            String::from_utf8_lossy(text).into_owned(),
            start + len.next_multiple_of(4),
        ))
    }
}

pub struct Conn {
    stream: UnixStream,
    buf: Vec<u8>,
    next_id: u32,
}

impl Conn {
    pub fn connect(path: &Path) -> io::Result<Conn> {
        Ok(Conn {
            stream: UnixStream::connect(path)?,
            buf: Vec::new(),
            next_id: DISPLAY + 1,
        })
    }

    /// The next object id of this client.
    pub fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Sends request `opcode` of `object`.
    pub fn send(&mut self, object: u32, opcode: u16, args: &[Arg<'_>]) -> io::Result<()> {
        let mut body = Vec::new();
        for arg in args {
            match arg {
                Arg::Uint(v) => body.extend_from_slice(&v.to_ne_bytes()),
                Arg::Str(s) => {
                    let len = u32::try_from(s.len() + 1).map_err(|_| too_long())?;
                    body.extend_from_slice(&len.to_ne_bytes());
                    body.extend_from_slice(s.as_bytes());
                    body.push(0);
                    while !body.len().is_multiple_of(4) {
                        body.push(0);
                    }
                }
            }
        }
        let size = body.len() + 8;
        if size > MAX_MESSAGE {
            return Err(too_long());
        }
        let size = u32::try_from(size).map_err(|_| too_long())?;
        let mut msg = Vec::with_capacity(body.len() + 8);
        msg.extend_from_slice(&object.to_ne_bytes());
        msg.extend_from_slice(&(size << 16 | u32::from(opcode)).to_ne_bytes());
        msg.extend_from_slice(&body);
        self.stream.write_all(&msg)
    }

    /// The events that arrive within `wait`, none when nothing came.
    /// `UnexpectedEof` once the compositor closed the connection.
    pub fn read(&mut self, wait: Duration) -> io::Result<Vec<Event>> {
        self.stream.set_read_timeout(Some(wait.max(MIN_WAIT)))?;
        let mut chunk = [0u8; MAX_MESSAGE];
        match self.stream.read(&mut chunk) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
        let mut events = Vec::new();
        let mut at = 0;
        while self.buf.len() - at >= 8 {
            let word = |i: usize| {
                let b = &self.buf[i..i + 4];
                u32::from_ne_bytes([b[0], b[1], b[2], b[3]])
            };
            let (object, head) = (word(at), word(at + 4));
            let size = (head >> 16) as usize;
            if !(8..=MAX_MESSAGE).contains(&size) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("a message of {size} bytes"),
                ));
            }
            if self.buf.len() - at < size {
                break;
            }
            events.push(Event {
                object,
                opcode: (head & 0xffff) as u16,
                body: self.buf[at + 8..at + size].to_vec(),
            });
            at += size;
        }
        self.buf.drain(..at);
        Ok(events)
    }
}

fn too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "a request past the message limit",
    )
}
