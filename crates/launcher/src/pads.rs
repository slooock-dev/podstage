//! The pads of the session, read from their event nodes.
//!
//! The launcher reads them itself: it acts on Guide while hidden, and holds
//! `EVIOCGRAB` while the running overlay shows so A, B and Y do not reach
//! the game. The kernel drops a grab with its descriptor, so a crash frees
//! the pads.
//!
//! No seat check: the launcher runs in the app sandbox, whose `/dev/input`
//! holds this session's pads only. The container itself sees the host's
//! `/dev`, so run outside that sandbox it would read and grab every pad of
//! the host, silently. No uevents: [`Pads::scan`] runs every second.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use podstage_core::sys;
use podstage_sdlui::input::{PadButton, Raw, StickAxis};

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_A: u16 = 0x130;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;
/// struct input_event on a 64-bit kernel: two longs, type, code, value.
const EVENT: usize = 24;

/// The raw ranges of the left stick.
#[derive(Debug, Clone, Copy)]
pub struct Ranges {
    pub x: (i32, i32),
    pub y: (i32, i32),
}

/// What a node is.
pub enum Probe<D> {
    Pad(D, Ranges),
    /// Never one: remembered until the node is another.
    NotAPad,
    /// Cannot be told yet (not chowned, gone): asked again.
    NotYet,
}

pub trait Backend {
    type Dev: Read;
    fn probe(&self, path: &Path) -> Probe<Self::Dev>;
    fn grab(&self, dev: &Self::Dev, on: bool);
}

/// The kernel's event nodes.
pub struct Evdev;

impl Backend for Evdev {
    type Dev = File;

    fn probe(&self, path: &Path) -> Probe<File> {
        let Ok(file) = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        else {
            return Probe::NotYet;
        };
        let has = |bits: &[u8], code: u16| {
            bits.get(usize::from(code / 8))
                .is_some_and(|b| b >> (code % 8) & 1 == 1)
        };
        let (mut keys, mut axes) = ([0u8; 0x300 / 8], [0u8; 0x40 / 8]);
        let read = sys::evdev_bits(file.as_fd(), EV_KEY, &mut keys)
            .and_then(|()| sys::evdev_bits(file.as_fd(), EV_ABS, &mut axes));
        if read.is_err() {
            return Probe::NotYet;
        }
        // A streamer's virtual keyboard reports BTN_A too: a pad also has
        // the stick.
        if !(has(&keys, BTN_A) && has(&axes, ABS_X)) {
            return Probe::NotAPad;
        }
        let range = |axis| {
            sys::evdev_abs_range(file.as_fd(), axis)
                .ok()
                .filter(|(lo, hi)| hi > lo)
                .unwrap_or((-32767, 32767))
        };
        let ranges = Ranges {
            x: range(ABS_X),
            y: range(ABS_Y),
        };
        Probe::Pad(file, ranges)
    }

    fn grab(&self, dev: &File, on: bool) {
        // A failed grab (another reader holds it) is silent: the game then
        // sees the overlay's presses too.
        let _ = sys::evdev_grab(dev.as_fd(), on);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PadEvent {
    Raw(Raw),
    /// The Guide button was pressed.
    Guide,
}

struct Pad<D> {
    id: u32,
    ino: u64,
    dev: D,
    ranges: Ranges,
}

pub struct Pads<B: Backend> {
    root: PathBuf,
    backend: B,
    open: BTreeMap<PathBuf, Pad<B::Dev>>,
    /// Nodes that are no pad, by inode and device number.
    skip: BTreeMap<PathBuf, (u64, u64)>,
    grabbed: bool,
    next_id: u32,
}

impl<B: Backend> Pads<B> {
    pub fn new(root: &Path, backend: B) -> Pads<B> {
        Pads {
            root: root.to_path_buf(),
            backend,
            open: BTreeMap::new(),
            skip: BTreeMap::new(),
            grabbed: false,
            next_id: 0,
        }
    }

    pub fn count(&self) -> usize {
        self.open.len()
    }

    /// Opens the new event nodes and drops the ones that are gone.
    pub fn scan(&mut self) {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            if !entry.file_name().to_string_lossy().starts_with("event") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            found.push((entry.path(), meta.ino(), meta.rdev()));
        }
        found.sort();
        self.open
            .retain(|path, pad| found.iter().any(|(p, ino, _)| p == path && *ino == pad.ino));
        for (path, ino, rdev) in found {
            if self.open.contains_key(&path) || self.skip.get(&path) == Some(&(ino, rdev)) {
                continue;
            }
            match self.backend.probe(&path) {
                Probe::Pad(dev, ranges) => {
                    self.skip.remove(&path);
                    if self.grabbed {
                        self.backend.grab(&dev, true);
                    }
                    let id = self.next_id;
                    self.next_id += 1;
                    self.open.insert(
                        path,
                        Pad {
                            id,
                            ino,
                            dev,
                            ranges,
                        },
                    );
                }
                Probe::NotAPad => {
                    self.skip.insert(path, (ino, rdev));
                }
                Probe::NotYet => {}
            }
        }
    }

    /// `EVIOCGRAB` on every pad, and on each one found while it holds.
    pub fn grab(&mut self, on: bool) {
        if self.grabbed == on {
            return;
        }
        self.grabbed = on;
        for pad in self.open.values() {
            self.backend.grab(&pad.dev, on);
        }
    }

    /// Every event waiting now.
    pub fn poll(&mut self) -> Vec<PadEvent> {
        let mut out = Vec::new();
        let mut gone = Vec::new();
        for (path, pad) in &mut self.open {
            let mut buf = [0u8; EVENT * 64];
            loop {
                match pad.dev.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        for e in buf[..n].as_chunks::<EVENT>().0 {
                            out.extend(decode(pad.id, pad.ranges, e));
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        gone.push((path.clone(), pad.id));
                        break;
                    }
                }
            }
        }
        for (path, id) in gone {
            self.open.remove(&path);
            out.push(PadEvent::Raw(Raw::PadGone { pad: id }));
        }
        out
    }
}

fn decode(pad: u32, ranges: Ranges, e: &[u8]) -> Vec<PadEvent> {
    let u16_at = |i: usize| u16::from_ne_bytes([e[i], e[i + 1]]);
    let (type_, code) = (u16_at(16), u16_at(18));
    let value = i32::from_ne_bytes([e[20], e[21], e[22], e[23]]);
    let button = |button, down| PadEvent::Raw(Raw::Pad { pad, button, down });
    let stick = |axis, (lo, hi): (i32, i32)| {
        let span = i64::from(hi) - i64::from(lo);
        let scaled = (2 * i64::from(value) - i64::from(lo) - i64::from(hi)) * 32767 / span.max(1);
        PadEvent::Raw(Raw::Stick {
            pad,
            axis,
            value: scaled.clamp(-32767, 32767) as i16,
        })
    };
    match (type_, code) {
        (EV_KEY, _) if value == 0 || value == 1 => {
            let down = value == 1;
            let named = match code {
                BTN_A => PadButton::South,
                0x131 => PadButton::East,
                // The kernel's xpad layout: Y is BTN_WEST.
                0x134 => PadButton::North,
                0x13b => PadButton::Start,
                0x13c => {
                    return if down {
                        vec![PadEvent::Guide]
                    } else {
                        Vec::new()
                    };
                }
                0x220 => PadButton::Up,
                0x221 => PadButton::Down,
                0x222 => PadButton::Left,
                0x223 => PadButton::Right,
                _ => return Vec::new(),
            };
            vec![button(named, down)]
        }
        (EV_ABS, ABS_HAT0X | ABS_HAT0Y) => {
            let (low, high) = if code == ABS_HAT0X {
                (PadButton::Left, PadButton::Right)
            } else {
                (PadButton::Up, PadButton::Down)
            };
            match value.signum() {
                -1 => vec![button(low, true)],
                1 => vec![button(high, true)],
                _ => vec![button(low, false), button(high, false)],
            }
        }
        (EV_ABS, ABS_X) => vec![stick(StickAxis::X, ranges.x)],
        (EV_ABS, ABS_Y) => vec![stick(StickAxis::Y, ranges.y)],
        _ => Vec::new(),
    }
}
