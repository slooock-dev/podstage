//! `browser.prepare`: a ticket for the browser stream of a session (0.11
//! design 6.14). The answer carries a token that lets its holder stream
//! the session's picture and send it input, so its `Debug` leaves the
//! token and the address that holds it out.

use std::fmt;
use std::net::IpAddr;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::{AppCommand, Mode, Peer};

/// The widths, heights and frame rates the stream library streams to a
/// page (its control panel's bounds). The service refuses a browser
/// ticket outside them and the streamer a `browser.prepare`, so no ticket
/// holds the session for a start the library refuses.
pub const BROWSER_WIDTH: RangeInclusive<u32> = 320..=7680;
pub const BROWSER_HEIGHT: RangeInclusive<u32> = 200..=4320;
pub const BROWSER_FPS: RangeInclusive<u32> = 10..=240;

/// The `in_use` text of a `browser.prepare` for a stream no page started,
/// which the stream library lets no page join. The service tells this
/// refusal from a held stream by it.
pub const PAGE_JOIN_REFUSED: &str = "no page started this stream, so no page can join it";

/// Whether the library streams `mode` to a page.
pub fn browser_mode_fits(mode: &Mode) -> bool {
    BROWSER_WIDTH.contains(&mode.width)
        && BROWSER_HEIGHT.contains(&mode.height)
        && BROWSER_FPS.contains(&mode.fps)
        && (BROWSER_FPS.start() * 1000..=BROWSER_FPS.end() * 1000).contains(&mode.millihz())
}

/// `browser.prepare`: the browser stream of the session for `device`. A
/// launch, if one follows, takes `app` (or `session.json`'s) at `mode`
/// once the browser connects; `host` is the host's address the browser
/// connects to, the one the ticket request arrived on; `peer` the browser
/// as the socket of that request showed it ([`Peer`]), required: a
/// request without it does not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserPrepareRequest {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub app_id: i32,
    pub mode: Mode,
    pub host: IpAddr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppCommand>,
    pub peer: Peer,
}

/// `browser.prepare` succeeded: what the page opens. `url` is
/// `https://<host>:<port>/stream?token=<token>`, `cert_hash` the SHA-256
/// of the stream's self-signed certificate in lowercase hex (the page
/// trusts the certificate by it), `token` the token in `url`: single use,
/// valid for 30 s. `launches`: no stream session runs, so the page's
/// start launches the session's app (the counterpart of
/// `PrepareAnswer.resumed`); absent reads as false.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserAnswer {
    pub id: u64,
    pub ok: bool,
    pub url: String,
    pub cert_hash: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub launches: bool,
}

impl BrowserAnswer {
    pub fn new(id: u64, url: String, cert_hash: String, token: String, launches: bool) -> Self {
        BrowserAnswer {
            id,
            ok: true,
            url,
            cert_hash,
            token,
            launches,
        }
    }
}

impl fmt::Debug for BrowserAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserAnswer")
            .field("id", &self.id)
            .field("ok", &self.ok)
            .field("url", &"<redacted>")
            .field("cert_hash", &self.cert_hash)
            .field("token", &"<redacted>")
            .field("launches", &self.launches)
            .finish()
    }
}
