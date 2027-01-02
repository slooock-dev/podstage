//! How this client reaches a host (F-CLT-12): over http one whose
//! certificate it does not know, over TLS alone from the moment it does.
//!
//! The first contact asks hello over http. A host that answers the API over
//! TLS says so there; its certificate is then read from a handshake and
//! pinned once hello came over TLS as well. A code, an access request and
//! the token of a new sign-in go out after that. Whoever stands between both
//! at this one moment can pass for the host, as at the first connection of
//! ssh; from then on nobody can. Where TLS does not come up, something
//! between both takes http only: nothing is pinned, this run stays on http
//! and the next one tries again.

use std::time::Duration;

use podstage_client::{Client, ClientError, Fingerprint, Transport};
use podstage_proto::api::Hello;

/// How long each step of a first contact over TLS may take. What stands in
/// the way may drop it without an answer, and the page waits for hello.
const TLS_WAIT: Duration = Duration::from_secs(5);

/// How the host at an address is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Its certificate is not known: a first contact.
    New,
    /// The certificate is known: over TLS, never http.
    Pinned(Fingerprint),
    /// The host of this certificate no longer answers over TLS and the
    /// person signs in there again: a first contact, which still refuses
    /// another certificate.
    Again(Fingerprint),
}

/// A client without a token for the host at `base`.
pub fn open(base: &str, way: Way) -> Client {
    let transport = Transport::tcp_open(base);
    Client::new(match way {
        Way::Pinned(cert) => transport.pinned(cert),
        Way::New | Way::Again(_) => transport,
    })
}

/// The hello of `client`'s host. A client without a pin gets one here, with
/// all its clones, when the host answers over TLS; `known` is the only
/// certificate taken then, if one is given.
pub fn greet(client: &Client, known: Option<Fingerprint>) -> Result<Hello, ClientError> {
    let hello = client.open_hello()?;
    if client.pinned().is_some() || !hello.api_tls {
        return Ok(hello);
    }
    let Ok(cert) = client.clone().with_timeout(TLS_WAIT).certificate() else {
        return Ok(hello);
    };
    if known.is_some_and(|known| known != cert) {
        return Err(ClientError::OtherCert(cert));
    }
    let over_tls = client.clone().with_timeout(TLS_WAIT).with_pin(cert);
    let Ok(hello_there) = over_tls.open_hello() else {
        return Ok(hello);
    };
    client.pin(cert);
    // Another call of this client pinned first.
    if client.pinned() != Some(cert) {
        return Err(ClientError::OtherCert(cert));
    }
    Ok(hello_there)
}
