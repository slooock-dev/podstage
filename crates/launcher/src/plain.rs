//! Terminal sequences out of `launcher.log`. A game writes colour and
//! erase sequences whether or not its output is a terminal, and writes to
//! the file itself: a filter between would end the game with its launcher.
//! The file is therefore cleaned in place once a game ended and before the
//! next start, which covers a launcher that died first.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CHUNK: usize = 16 << 10;

/// Where in a sequence the scan is.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Text,
    Escape,
    /// `ESC [` up to its final byte.
    Control,
    /// `ESC ]` up to BEL or `ESC \`.
    System,
    SystemEscape,
}

/// Appends `byte` to `out` unless it belongs to a sequence.
fn step(at: At, byte: u8, out: &mut Vec<u8>) -> At {
    match at {
        At::Text if byte == ESC => At::Escape,
        At::Text => {
            out.push(byte);
            At::Text
        }
        At::Escape => match byte {
            b'[' => At::Control,
            b']' => At::System,
            // Intermediate bytes, then one final byte.
            0x20..=0x2f => At::Escape,
            0x30..=0x7e => At::Text,
            _ => step(At::Text, byte, out),
        },
        At::Control => match byte {
            0x20..=0x3f => At::Control,
            0x40..=0x7e => At::Text,
            // Cut short: the byte is text.
            _ => step(At::Text, byte, out),
        },
        At::System => match byte {
            BEL => At::Text,
            ESC => At::SystemEscape,
            // A title never spans lines: an unended one keeps what follows.
            b'\n' => step(At::Text, byte, out),
            _ => At::System,
        },
        At::SystemEscape => match byte {
            b'\\' => At::Text,
            _ => step(At::Escape, byte, out),
        },
    }
}

/// Rewrites the file `log` holds open from `from` on without its sequences.
/// Fixed memory whatever its size. What another process appends between
/// the last read and the cut is lost.
pub fn clean(log: &File, from: u64) -> io::Result<()> {
    // A handle of the same file without append, which ignores write offsets.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/proc/self/fd/{}", log.as_raw_fd()))?;
    let (mut read, mut write) = (from, from);
    let mut at = At::Text;
    let mut chunk = [0u8; CHUNK];
    let mut kept = Vec::with_capacity(CHUNK);
    loop {
        let n = file.read_at(&mut chunk, read)?;
        if n == 0 {
            break;
        }
        kept.clear();
        for byte in &chunk[..n] {
            at = step(at, *byte, &mut kept);
        }
        // Never past what was read: nothing unread is overwritten.
        if write != read || kept.len() != n {
            file.write_all_at(&kept, write)?;
        }
        read += n as u64;
        write += kept.len() as u64;
    }
    if write < read {
        file.set_len(write)?;
    }
    Ok(())
}
