//! A TLS client that takes any certificate, as a person does who goes on
//! past the browser's warning.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;

use socket2::{Domain, Socket, Type};
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{CryptoProvider, aws_lc_rs};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
};

use super::{Answer, READ_TIMEOUT, Request};

#[derive(Debug)]
struct Anyone(Arc<CryptoProvider>);

impl ServerCertVerifier for Anyone {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

pub type Tls = StreamOwned<ClientConnection, TcpStream>;

/// A TLS connection to `addr`, not yet shaken.
pub fn connect(addr: SocketAddr) -> Tls {
    over(TcpStream::connect(addr).expect("connect"))
}

/// [`connect`] with small buffers on the way, some 25 KiB in all: the
/// least the kernel gives to receive, and short segments, by which it sizes
/// the other side's send buffer. On loopback that one holds megabytes
/// otherwise.
pub fn connect_narrow(addr: SocketAddr) -> Tls {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    socket.set_recv_buffer_size(1).unwrap();
    socket.set_tcp_mss(256).unwrap();
    socket.connect(&addr.into()).expect("connect");
    over(socket.into())
}

/// Finishes the handshake of `stream`, and sends nothing after it.
pub fn shake(stream: &mut Tls) {
    while stream.conn.is_handshaking() {
        stream
            .conn
            .complete_io(&mut stream.sock)
            .expect("handshake");
    }
}

fn over(stream: TcpStream) -> Tls {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Anyone(provider)))
        .with_no_client_auth();
    let name = ServerName::try_from("localhost").unwrap();
    let conn = ClientConnection::new(Arc::new(config), name).unwrap();
    stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    StreamOwned::new(conn, stream)
}

/// Sends `req` over TLS to `addr`; the answer and the certificate served.
pub fn exchange(addr: SocketAddr, req: &Request) -> (Answer, Vec<u8>) {
    let mut stream = connect(addr);
    stream.write_all(&req.bytes()).expect("send");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read the answer");
    let cert = stream.conn.peer_certificates().unwrap()[0].to_vec();
    (Answer::parse(&raw), cert)
}

/// The answer to `req` over TLS.
pub fn tls(addr: SocketAddr, req: &Request) -> Answer {
    exchange(addr, req).0
}

/// [`tls`] from the local address `from`.
pub fn tls_from(from: SocketAddr, to: SocketAddr, req: &Request) -> Answer {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    socket.bind(&from.into()).unwrap();
    socket.connect(&to.into()).expect("connect");
    let mut stream = over(socket.into());
    stream.write_all(&req.bytes()).expect("send");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read the answer");
    Answer::parse(&raw)
}
