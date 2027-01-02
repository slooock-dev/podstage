//! The session's cursor as the host hands it over instead of drawing it into
//! the video: the request (control message 0x5540), the cursor's look
//! (0x5541) and its state (0x5542), as the stream library's
//! `control/cursor.rs` writes them. Nothing a host sends is trusted: a body
//! that is not exactly one of these reads as none.

/// The client asks, or gives the cursor back.
pub const REQUEST: u16 = 0x5540;
pub const LOOK: u16 = 0x5541;
pub const STATE: u16 = 0x5542;

/// The largest edge of an image, the most the host sends to anyone.
const MAX_EDGE: u16 = 127;
/// Version 2, on, the largest edge, positions and the state.
pub const ASK: [u8; 5] = [2, 1, MAX_EDGE as u8, 0, 3];
/// Off: the cursor is in the video again.
pub const LEAVE: [u8; 5] = [2, 0, 0, 0, 0];

/// The largest edge an image had before the host shrunk it.
const MAX_ORIGINAL: u16 = 1024;
/// The largest edge of an image in the window: more is no pointer, and the
/// display server may refuse it.
const MAX_SHOWN: f32 = 256.0;
/// The longest body worth reading.
pub const MAX_BODY: usize = 24 + MAX_EDGE as usize * MAX_EDGE as usize * 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Look(Look),
    State(State),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Hidden,
    /// A pointer whose picture the host cannot read.
    Default,
    /// An image sent before.
    Again(u32),
    Image(Image),
}

/// Straight RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub id: u32,
    pub size: (u16, u16),
    /// The pixel that points, inside `size`.
    pub hot: (u16, u16),
    /// Its size in the stream's pixels: more than `size` where the host
    /// shrunk it.
    pub original: (u16, u16),
    pub rgba: Vec<u8>,
}

/// Places count from 0 to 65535 across the stream's picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub at: (u16, u16),
    pub visible: bool,
    /// Where an app holds the pointer: left, top, right, bottom.
    pub clip: Option<[u16; 4]>,
    pub sequence: u32,
}

impl State {
    /// An app locked the pointer in its place and reads movement alone.
    pub fn locked(&self) -> bool {
        self.clip.is_some_and(|[l, t, r, b]| l == r && t == b)
    }
}

/// The message of `kind` in `body`; none for any other.
pub fn read(kind: u16, body: &[u8]) -> Option<Message> {
    match kind {
        LOOK => look(body).map(Message::Look),
        STATE => state(body).map(Message::State),
        _ => None,
    }
}

/// The little-endian numbers of `body` one after the other.
struct Numbers<'a>(&'a [u8]);

impl Numbers<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take::<1>().map(|[b]| b)
    }

    fn short(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    fn pair(&mut self) -> Option<(u16, u16)> {
        Some((self.short()?, self.short()?))
    }

    fn long(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
}

fn look(body: &[u8]) -> Option<Look> {
    let mut n = Numbers(body);
    let (version, kind) = (n.byte()?, n.byte()?);
    n.short()?;
    let id = n.long()?;
    let look = match (version, kind) {
        (1, 0) => Look::Hidden,
        (1, 1) => Look::Default,
        (1, 2) => Look::Again(id),
        (1 | 2, 3) => return image(version, id, n).map(Look::Image),
        _ => return None,
    };
    n.0.is_empty().then_some(look)
}

fn image(version: u8, id: u32, mut n: Numbers) -> Option<Image> {
    let (size, hot) = (n.pair()?, n.pair()?);
    let format = n.byte()?;
    n.byte()?;
    // The scale of the image, in percent: a session's output has none.
    n.short()?;
    let original = if version == 2 { n.pair()? } else { size };
    let edges = 1..=MAX_EDGE;
    let fits = edges.contains(&size.0)
        && edges.contains(&size.1)
        && hot.0 < size.0
        && hot.1 < size.1
        && (size.0..=MAX_ORIGINAL).contains(&original.0)
        && (size.1..=MAX_ORIGINAL).contains(&original.1);
    let length = usize::from(size.0) * usize::from(size.1) * 4;
    (format == 1 && fits && n.0.len() == length).then(|| Image {
        id,
        size,
        hot,
        original,
        rgba: n.0.to_vec(),
    })
}

fn state(body: &[u8]) -> Option<State> {
    let mut n = Numbers(body);
    let (version, flags) = (n.byte()?, n.byte()?);
    let at = n.pair()?;
    n.short()?;
    let sequence = n.long()?;
    let clip = [n.short()?, n.short()?, n.short()?, n.short()?];
    (version == 2 && n.0.is_empty()).then_some(State {
        at,
        visible: flags & 1 != 0,
        clip: (flags & 2 != 0).then_some(clip),
        sequence,
    })
}

/// An image at its size in the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scaled {
    pub size: (u32, u32),
    pub hot: (u32, u32),
    pub rgba: Vec<u8>,
}

impl Image {
    /// The image where a pixel of the stream is `scale` long: each pixel is
    /// the mean of the area it covers, weighted by alpha, or the clear ones
    /// would darken the edge.
    pub fn scaled(&self, scale: f32) -> Scaled {
        let longest = f32::from(self.original.0.max(self.original.1));
        let scale = scale.min(MAX_SHOWN / longest);
        let side = |of: u16| ((f32::from(of) * scale).round() as u32).max(1);
        let (w, h) = (side(self.original.0), side(self.original.1));
        let hot = |at: u16, from: u16, to: u32| {
            (u32::from(at) * to / u32::from(from)).min(to.saturating_sub(1))
        };
        let from = (u32::from(self.size.0), u32::from(self.size.1));
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (mut colour, mut alpha, mut area) = ([0.0f32; 3], 0.0f32, 0.0f32);
                for (row, tall) in covered(y, from.1, h) {
                    for (column, wide) in covered(x, from.0, w) {
                        let at = ((row * from.0 + column) * 4) as usize;
                        let Some(&[r, g, b, a]) = self.rgba.get(at..).and_then(<[u8]>::first_chunk)
                        else {
                            continue;
                        };
                        let weight = tall * wide * f32::from(a);
                        for (sum, of) in colour.iter_mut().zip([r, g, b]) {
                            *sum += weight * f32::from(of);
                        }
                        alpha += weight;
                        area += tall * wide;
                    }
                }
                let mean = |sum: f32| if alpha > 0.0 { sum / alpha } else { 0.0 };
                rgba.extend(colour.map(|sum| mean(sum).round() as u8));
                rgba.push((alpha / area.max(f32::EPSILON)).round() as u8);
            }
        }
        Scaled {
            size: (w, h),
            hot: (
                hot(self.hot.0, self.size.0, w),
                hot(self.hot.1, self.size.1, h),
            ),
            rgba,
        }
    }
}

/// The pixels of a line of `from` that pixel `at` of a line of `to` covers,
/// and how much of each.
fn covered(at: u32, from: u32, to: u32) -> impl Iterator<Item = (u32, f32)> {
    let step = from as f32 / to as f32;
    let (start, end) = (at as f32 * step, (at + 1) as f32 * step);
    let last = (end.ceil() as u32).clamp(1, from);
    ((start as u32).min(last - 1)..last).map(move |pixel| {
        let share = end.min((pixel + 1) as f32) - start.max(pixel as f32);
        (pixel, share.max(0.0))
    })
}
