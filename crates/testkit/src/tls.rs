//! A TLS server for the tests of a client: an identity, and a connection
//! that is plain or TLS by its first byte, as on the web port.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// A certificate and the key its server signs with.
pub struct Identity {
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Default for Identity {
    fn default() -> Identity {
        Identity::new()
    }
}

impl Identity {
    /// A self-signed certificate that differs from every other one.
    pub fn new() -> Identity {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        let cert = params.self_signed(&key).unwrap();
        Identity {
            cert: cert.der().clone(),
            key: PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        }
    }

    /// This certificate with another key: what one has who copied the
    /// certificate from a connection.
    pub fn copied(&self) -> Identity {
        Identity {
            cert: self.cert.clone(),
            key: Identity::new().key,
        }
    }

    /// The certificate, DER.
    pub fn der(&self) -> &[u8] {
        &self.cert
    }

    fn config(&self) -> ServerConfig {
        let provider = aws_lc_rs::default_provider();
        let key = provider.key_provider.load_private_key(self.key.clone_key());
        // Not `with_single_cert`: it refuses a key that is not the
        // certificate's.
        let pair = CertifiedKey::new(vec![self.cert.clone()], key.unwrap());
        let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(pair)));
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        config
    }
}

/// One accepted connection.
pub enum Conn {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl Conn {
    /// `stream` after its handshake where the client speaks TLS and
    /// `identity` is given, else as it is. An error is a client that left
    /// or refused the certificate.
    pub fn accept(stream: TcpStream, identity: Option<&Identity>) -> io::Result<Conn> {
        let mut first = [0u8; 1];
        stream.peek(&mut first)?;
        let (Some(identity), 0x16) = (identity, first[0]) else {
            return Ok(Conn::Plain(stream));
        };
        let conn = ServerConnection::new(Arc::new(identity.config())).unwrap();
        let mut tls = StreamOwned::new(conn, stream);
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock)?;
        }
        Ok(Conn::Tls(Box::new(tls)))
    }

    pub fn is_tls(&self) -> bool {
        matches!(self, Conn::Tls(_))
    }

    /// Ends the TLS session as a server does before it closes.
    pub fn finish(&mut self) {
        if let Conn::Tls(tls) = self {
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}
