//! TLS to a podstage host whose certificate this device keeps: TLS 1.3 only,
//! over a blocking stream whose deadline is its own.
//!
//! The certificate is the host's identity, and its SHA-256 ([`Fingerprint`])
//! is what a device pins. The host signed it itself, it names no address of
//! the network and is kept for years, so its names, its chain and its dates
//! say nothing and are not checked. Two things are, and both are needed:
//!
//! - the certificate is the pinned one;
//! - the handshake is signed with that certificate's key. The certificate is
//!   public, every connection gets it: without this check anyone who copied
//!   it passes for the host, silently.

use std::fmt;
use std::io::{self, Read, Write};
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use rustls::client::Resumption;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::version::TLS13;
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error, PeerMisbehaved,
    SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ClientError;

/// The SHA-256 of a host's certificate, 64 hex digits as text.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// The fingerprint of the certificate `der`.
    pub fn of(der: &[u8]) -> Fingerprint {
        Fingerprint(Sha256::digest(der).into())
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Fingerprint {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Fingerprint, &'static str> {
        let bad = "a fingerprint is 64 hex digits";
        let digits: Option<Vec<u8>> = text
            .chars()
            .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
            .collect();
        let digits: [u8; 64] = digits.ok_or(bad)?.try_into().map_err(|_| bad)?;
        let mut out = [0; 32];
        for (byte, pair) in out.iter_mut().zip(digits.chunks(2)) {
            *byte = pair[0] << 4 | pair[1];
        }
        Ok(Fingerprint(out))
    }
}

impl From<Fingerprint> for String {
    fn from(f: Fingerprint) -> String {
        f.to_string()
    }
}

impl TryFrom<String> for Fingerprint {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Fingerprint, &'static str> {
        text.parse()
    }
}

/// Takes the certificate `pin` alone, or any for no pin (the first contact);
/// from either the signature of its key.
#[derive(Debug)]
struct Verifier {
    pin: Option<Fingerprint>,
    seen: OnceLock<Fingerprint>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let seen = Fingerprint::of(end_entity);
        let _ = self.seen.set(seen);
        match self.pin {
            Some(pin) if pin != seen => {
                Err(CertificateError::ApplicationVerificationFailure.into())
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(PeerMisbehaved::SelectedUnofferedCipherSuite.into())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, signed, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Finishes the handshake on `stream`: the connection, the stream back and
/// the certificate of the host. With `pin` another certificate is
/// [`ClientError::OtherCert`]; nothing was sent but the handshake then. The
/// provider is named: the build holds two, and rustls picks none by itself.
pub(crate) fn connect<S: Read + Write>(
    mut stream: S,
    pin: Option<Fingerprint>,
) -> Result<(ClientConnection, S, Fingerprint), ClientError> {
    let inside = |e: Error| ClientError::Down(format!("TLS: {e}"));
    let provider = Arc::new(aws_lc_rs::default_provider());
    let verifier = Arc::new(Verifier {
        pin,
        seen: OnceLock::new(),
        provider: provider.clone(),
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(inside)?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    // A name says nothing about this host, so none is sent, and each
    // connection shows its certificate anew.
    config.enable_sni = false;
    config.resumption = Resumption::disabled();
    let name = ServerName::try_from("podstage.invalid")
        .map_err(|e| ClientError::Down(format!("TLS: {e}")))?;
    let mut conn = ClientConnection::new(Arc::new(config), name).map_err(inside)?;
    while conn.is_handshaking() {
        if let Err(e) = conn.complete_io(&mut stream) {
            return Err(match (verifier.seen.get(), pin) {
                (Some(seen), Some(pin)) if *seen != pin => ClientError::OtherCert(*seen),
                _ => refused(e),
            });
        }
    }
    let seen = verifier.seen.get().copied();
    let seen = seen.ok_or_else(|| ClientError::Down("TLS: no certificate".to_owned()))?;
    Ok((conn, stream, seen))
}

/// Why a handshake failed: the other side answered with something else than
/// this TLS (`NoTls`), or gave no answer that counts (`Down`), as one whose
/// signature does not fit its certificate.
fn refused(e: io::Error) -> ClientError {
    match e.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
        Some(
            why @ (Error::InvalidMessage(_)
            | Error::AlertReceived(_)
            | Error::PeerIncompatible(_)
            | Error::NoApplicationProtocol),
        ) => ClientError::NoTls(why.to_string()),
        Some(why) => ClientError::Down(format!("TLS: {why}")),
        None => crate::transport::gone(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_fingerprint_reads_as_64_hex_digits_only() {
        podstage_testkit::covers!("F-CLT-12");
        let print = Fingerprint::of(b"a certificate");
        let text = print.to_string();
        assert_eq!(text.len(), 64);
        assert_eq!(text.parse(), Ok(print));
        assert_eq!(text.to_uppercase().parse(), Ok(print));
        assert_eq!(
            serde_json::from_str::<Fingerprint>(&format!("\"{text}\"")).unwrap(),
            print
        );
        for bad in [
            "",
            "00",
            &text[1..],
            &format!("{text}0"),
            &format!("+{}", &text[1..]),
        ] {
            assert!(bad.parse::<Fingerprint>().is_err(), "{bad}");
        }
    }
}
