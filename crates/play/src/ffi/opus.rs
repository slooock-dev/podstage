//! The sound decoder.

use std::ffi::c_int;
use std::ptr::null;

use super::{OpusConfig, sys};

/// Opus' longest frame: 120 ms at 48 kHz, in samples per channel.
const OPUS_MAX_FRAME: i32 = 5760;

/// An Opus multistream decoder with the channel count and frame size it was
/// made for: every decode is bounded by them, never by the caller.
pub struct Opus {
    dec: *mut sys::OpusMSDecoder,
    channels: usize,
    frame: usize,
}

// SAFETY: used by one thread at a time (the library's audio thread, behind
// a lock).
unsafe impl Send for Opus {}

impl Opus {
    /// Refuses a configuration with more channels than its mapping holds
    /// (libopus reads one mapping entry per channel) or a frame Opus does
    /// not have.
    pub fn new(c: &OpusConfig) -> Result<Opus, String> {
        if c.channels < 1 || c.channels as usize > c.mapping.len() {
            return Err(format!("opus: {} channels", c.channels));
        }
        if !(1..=OPUS_MAX_FRAME).contains(&c.samples_per_frame) {
            return Err(format!("opus: {} samples per frame", c.samples_per_frame));
        }
        let mut err = 0;
        // SAFETY: plain values and the mapping array, of which libopus reads
        // `channels` entries, checked above.
        let dec = unsafe {
            sys::opus_multistream_decoder_create(
                c.rate,
                c.channels,
                c.streams,
                c.coupled,
                c.mapping.as_ptr(),
                &mut err,
            )
        };
        if dec.is_null() {
            return Err(format!("opus decoder ({err})"));
        }
        Ok(Opus {
            dec,
            channels: c.channels as usize,
            frame: c.samples_per_frame as usize,
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Samples a decode needs room for: one frame of every channel.
    pub fn buffer_len(&self) -> usize {
        self.frame * self.channels
    }

    /// Decodes a packet, or conceals a lost one (`None`), into `pcm`,
    /// interleaved; samples per channel. A `pcm` shorter than
    /// [`buffer_len`](Opus::buffer_len) is refused before libopus sees it.
    pub fn decode(&mut self, packet: Option<&[u8]>, pcm: &mut [i16]) -> Result<usize, String> {
        if pcm.len() < self.buffer_len() {
            return Err(format!(
                "opus: room for {} samples, {} needed",
                pcm.len(),
                self.buffer_len()
            ));
        }
        let (data, len) = match packet {
            None => (null(), 0),
            Some(p) => match i32::try_from(p.len()) {
                Ok(len) => (p.as_ptr(), len),
                Err(_) => return Err("opus: packet too large".to_owned()),
            },
        };
        // SAFETY: `pcm` holds `frame` samples of each of the decoder's
        // channels (checked above); `data` holds `len` bytes or is null.
        let n = unsafe {
            sys::opus_multistream_decode(
                self.dec,
                data,
                len,
                pcm.as_mut_ptr(),
                self.frame as c_int,
                0,
            )
        };
        if n < 0 {
            Err(format!("opus decode failed ({n})"))
        } else {
            Ok(n as usize)
        }
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: owned, freed once.
        unsafe { sys::opus_multistream_decoder_destroy(self.dec) };
    }
}
