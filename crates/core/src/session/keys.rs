//! The session keys of one stream ticket (0.11 design 6.16): the AES-128
//! key of a stream's input and control channels and its key id, made per
//! ticket from the system's random source.
//!
//! Whoever holds them can feed the stream's input until the client's RTSP
//! SETUP consumes the prepared launch, so they go to the streamer's
//! `prepare` and into the ticket answer and nowhere else: no log line, no
//! error detail, no file, no job result. `Debug` leaves the key out; a
//! derive there would print it into any log that formats a ticket.

use std::fmt;

use podstage_proto::Code;
use podstage_proto::api::TicketKeys;
use podstage_proto::host;

use crate::error::{Error, Result};

/// The largest key id: GameStream's `rikeyid` is a signed 32-bit number,
/// and a positive one reads alike on every client.
const KEY_ID_MAX: u32 = 0x7fff_ffff;

/// 16 random bytes and a random key id from 1 to 2^31-1.
#[derive(Clone, PartialEq, Eq)]
pub struct Keys {
    key: [u8; 16],
    key_id: u32,
}

impl Keys {
    /// New keys from the system's random source; `Code::Internal` when it
    /// fails (no ticket then: a guessable key would let any LAN host feed
    /// the stream's input).
    pub fn new() -> Result<Keys> {
        let mut bytes = [0u8; 20];
        getrandom::fill(&mut bytes).map_err(|e| {
            Error::new(
                Code::Internal,
                format!("the system random source failed: {e}"),
            )
        })?;
        let mut key = [0u8; 16];
        key.copy_from_slice(&bytes[..16]);
        let id = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) & KEY_ID_MAX;
        Ok(Keys {
            key,
            key_id: id.max(1),
        })
    }

    /// The key as 32 lowercase hex digits.
    pub fn hex(&self) -> String {
        self.key.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The key id, 1 to 2^31-1.
    pub fn key_id(&self) -> u32 {
        self.key_id
    }

    /// The keys as the streamer's `prepare` carries them.
    pub fn wire(&self) -> host::Keys {
        host::Keys {
            key: self.hex(),
            key_id: i64::from(self.key_id),
        }
    }

    /// The keys as the ticket carries them.
    pub fn ticket(&self) -> TicketKeys {
        TicketKeys {
            key: self.hex(),
            key_id: self.key_id,
        }
    }
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys")
            .field("key", &"<redacted>")
            .field("key_id", &self.key_id)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_keys_are_hex_with_a_positive_id_and_never_debug_printed() {
        podstage_testkit::covers!("F-TKT-01", "F-TKT-03");
        let a = Keys::new().unwrap();
        let b = Keys::new().unwrap();
        assert_ne!(a.hex(), b.hex());
        for keys in [&a, &b] {
            let hex = keys.hex();
            assert_eq!(hex.len(), 32);
            assert!(hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
            assert!((1..=KEY_ID_MAX).contains(&keys.key_id()));
            assert_eq!(keys.wire().key, hex);
            assert_eq!(keys.wire().key_id, i64::from(keys.key_id()));
            assert_eq!(keys.ticket().key, hex);
            assert!(!format!("{keys:?}").contains(&hex));
            assert!(!format!("{:?}", keys.ticket()).contains(&hex));
        }
    }
}
