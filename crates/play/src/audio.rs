//! The stream's sound: Opus through the jitter buffer to the default
//! playback device.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use crate::faults::Faults;
use crate::ffi::{Opus, OpusConfig, Sink};
use crate::jitter::Jitter;

pub struct Player {
    opus: Opus,
    /// `None`: no device; packets are decoded and dropped.
    sink: Option<Sink>,
    /// Filled by packets, emptied by the device's thread.
    jitter: Arc<Mutex<Jitter>>,
    start: Instant,
    pcm: Vec<i16>,
    faults: Faults,
}

impl Player {
    /// `device`: SDL's audio runs; without it, or when the device does not
    /// open, the stream plays silent.
    pub fn new(c: &OpusConfig, device: bool) -> Result<Player, String> {
        let opus = Opus::new(c)?;
        let rate = c.rate.max(1) as u32;
        let jitter = Arc::new(Mutex::new(Jitter::new(rate, opus.channels())));
        let sink = device
            .then(|| {
                let jitter = jitter.clone();
                Sink::open(c.rate, c.channels, move |out| {
                    jitter
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .pull(out);
                })
            })
            .and_then(|s| {
                s.inspect_err(|e| eprintln!("podstage-play: no sound: {e}"))
                    .ok()
            });
        Ok(Player {
            pcm: vec![0; opus.buffer_len()],
            opus,
            sink,
            jitter,
            start: Instant::now(),
            faults: Faults::default(),
        })
    }

    /// One packet; `None` conceals a lost one.
    pub fn play(&mut self, packet: Option<&[u8]>) {
        let frames = match self.opus.decode(packet, &mut self.pcm) {
            Ok(n) => n,
            Err(e) => {
                self.faults.note("sound", &e);
                return;
            }
        };
        if self.sink.is_none() {
            return;
        }
        if let Some(pcm) = self.pcm.get(..frames * self.opus.channels()) {
            self.jitter
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(self.start.elapsed(), pcm);
        }
    }
}
