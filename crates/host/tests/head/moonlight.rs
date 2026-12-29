//! A stand-in for a Moonlight client: its own RSA certificate, GameStream
//! requests over HTTP and over HTTPS with that certificate, and the client
//! side of the pairing handshake.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use aes::Aes128;
use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aws_lc_rs::rand::SecureRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use sha2::{Digest, Sha256};

/// The unique id every Moonlight client sends by default.
pub const UNIQUE_ID: &str = "0123456789ABCDEF";

#[derive(Clone)]
pub struct Moonlight {
    pub cert_pem: String,
    pub key_pem: String,
    pub fingerprint: String,
    /// The name it gives when it pairs.
    pub name: String,
}

/// An HTTP answer: status, body, and the server certificate (DER) over HTTPS.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    pub server_cert: Option<Vec<u8>>,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The text of the first `<tag>` in the XML body.
    pub fn tag(&self, tag: &str) -> Option<String> {
        let text = self.text();
        let open = format!("<{tag}>");
        let start = text.find(&open)? + open.len();
        let end = text[start..].find(&format!("</{tag}>"))?;
        Some(text[start..start + end].to_owned())
    }

    /// Every `<tag>` text in the XML body, in order.
    pub fn tags(&self, tag: &str) -> Vec<String> {
        let text = self.text();
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        let mut out = Vec::new();
        let mut rest = text.as_str();
        while let Some(i) = rest.find(&open) {
            rest = &rest[i + open.len()..];
            let Some(j) = rest.find(&close) else { break };
            out.push(rest[..j].to_owned());
            rest = &rest[j..];
        }
        out
    }

    /// The `status_code` and `status_message` attributes of `<root>`.
    pub fn root_status(&self) -> (String, String) {
        let text = self.text();
        let attr = |name: &str| {
            let key = format!("{name}=\"");
            text.find(&key)
                .map(|i| {
                    let rest = &text[i + key.len()..];
                    rest[..rest.find('"').unwrap_or(0)].to_owned()
                })
                .unwrap_or_default()
        };
        (attr("status_code"), attr("status_message"))
    }
}

impl Moonlight {
    pub fn new(name: &str, cert: &(String, String)) -> Moonlight {
        Moonlight {
            fingerprint: moonshine::clients::cert_pem_fingerprint(&cert.0).unwrap(),
            cert_pem: cert.0.clone(),
            key_pem: cert.1.clone(),
            name: name.to_owned(),
        }
    }

    /// GET over HTTPS with this client's certificate.
    pub fn https(&self, ip: IpAddr, port: u16, path: &str) -> Answer {
        self.https_method(ip, port, "GET", path)
    }

    /// `method` over HTTPS with this client's certificate.
    pub fn https_method(&self, ip: IpAddr, port: u16, method: &str, path: &str) -> Answer {
        let auth = (cert_der(&self.cert_pem), key_der(&self.key_pem));
        tls_request(Some(auth), SocketAddr::new(ip, port), method, path)
    }

    /// The pairing handshake from `getservercert` on, after the PIN was
    /// given: Ok when the head accepted the client's pairing secret. With
    /// another PIN than the head got, the server's answer does not check and
    /// the client unpairs, as Moonlight does.
    pub fn finish_pairing(
        &self,
        server_cert: &str,
        (ip, port, https_port): (IpAddr, u16, u16),
        pin: &str,
        salt: [u8; 16],
    ) -> Result<(), String> {
        let key = pin_key(&salt, pin);
        let server_sig = cert_signature(server_cert);
        let client_sig = cert_signature(&self.cert_pem);

        let challenge = random::<16>();
        let answer = http(
            ip,
            port,
            &format!(
                "/pair?uniqueid={UNIQUE_ID}&clientchallenge={}",
                hex::encode(aes_ecb(&challenge, &key, true))
            ),
        );
        let response = aes_ecb(
            &hex::decode(
                answer
                    .tag("challengeresponse")
                    .ok_or_else(|| answer.text())?,
            )
            .unwrap(),
            &key,
            false,
        );
        let (server_hash, server_challenge) = response.split_at(32);
        let server_challenge = &server_challenge[..16];

        let client_secret = random::<16>();
        let hash = sha256(&[server_challenge, &client_sig, &client_secret]);
        let answer = http(
            ip,
            port,
            &format!(
                "/pair?uniqueid={UNIQUE_ID}&serverchallengeresp={}",
                hex::encode(aes_ecb(&hash, &key, true))
            ),
        );
        let pairing_secret =
            hex::decode(answer.tag("pairingsecret").ok_or_else(|| answer.text())?).unwrap();
        let server_secret = &pairing_secret[..16];
        if sha256(&[&challenge, &server_sig, server_secret]) != server_hash {
            http(ip, port, &format!("/unpair?uniqueid={UNIQUE_ID}"));
            return Err("wrong PIN".to_owned());
        }

        let mut secret = client_secret.to_vec();
        secret.extend(self.sign(&client_secret));
        let answer = http(
            ip,
            port,
            &format!(
                "/pair?uniqueid={UNIQUE_ID}&clientpairingsecret={}",
                hex::encode(&secret)
            ),
        );
        if answer.tag("paired").as_deref() != Some("1") {
            return Err(format!("clientpairingsecret: {}", answer.text()));
        }
        let answer = self.https(
            ip,
            https_port,
            &format!("/pair?uniqueid={UNIQUE_ID}&phrase=pairchallenge"),
        );
        match answer.tag("paired").as_deref() {
            Some("1") => Ok(()),
            _ => Err(format!("pairchallenge: {}", answer.text())),
        }
    }

    fn sign(&self, data: &[u8]) -> Vec<u8> {
        let der = key_der(&self.key_pem);
        let pair = RsaKeyPair::from_pkcs8(der.secret_der()).unwrap();
        let mut sig = vec![0; pair.public_modulus_len()];
        pair.sign(
            &RSA_PKCS1_SHA256,
            &aws_lc_rs::rand::SystemRandom::new(),
            data,
            &mut sig,
        )
        .unwrap();
        sig
    }
}

/// The pairing request: blocks until the head got a PIN for it, then
/// answers the server certificate. Run it on a thread.
pub fn request_pairing(ml: &Moonlight, ip: IpAddr, port: u16, salt: [u8; 16]) -> Answer {
    http(
        ip,
        port,
        &format!(
            "/pair?uniqueid={UNIQUE_ID}&devicename={}&updateState=1&phrase=getservercert&salt={}&clientcert={}",
            ml.name,
            hex::encode(salt),
            hex::encode(ml.cert_pem.as_bytes()),
        ),
    )
}

/// The server certificate (PEM) of a `getservercert` answer.
pub fn plain_cert(answer: &Answer) -> Option<String> {
    let hex = answer.tag("plaincert")?;
    String::from_utf8(hex::decode(hex).ok()?).ok()
}

/// `method` over HTTPS without a client certificate.
pub fn https_anonymous(ip: IpAddr, port: u16, method: &str, path: &str) -> Answer {
    tls_request(None, SocketAddr::new(ip, port), method, path)
}

/// `method` over HTTPS, with the client certificate and key of `auth`.
fn tls_request(
    auth: Option<(CertificateDer<'static>, PrivateKeyDer<'static>)>,
    addr: SocketAddr,
    method: &str,
    path: &str,
) -> Answer {
    let builder = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(AnyServer));
    let config = match auth {
        Some((cert, key)) => builder.with_client_auth_cert(vec![cert], key).unwrap(),
        None => builder.with_no_client_auth(),
    };
    let conn =
        ClientConnection::new(Arc::new(config), ServerName::try_from("podstage").unwrap()).unwrap();
    let mut tls = StreamOwned::new(conn, connect(addr));
    let mut raw = Vec::new();
    if tls.write_all(request_line(method, path).as_bytes()).is_ok() {
        let _ = tls.read_to_end(&mut raw);
    }
    let server_cert = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.to_vec());
    parse(&raw, server_cert)
}

/// `method` over plain HTTP.
pub fn http_method(ip: IpAddr, port: u16, method: &str, path: &str) -> Answer {
    let mut tcp = connect(SocketAddr::new(ip, port));
    let mut raw = Vec::new();
    if tcp.write_all(request_line(method, path).as_bytes()).is_ok() {
        let _ = tcp.read_to_end(&mut raw);
    }
    parse(&raw, None)
}

/// GET over plain HTTP.
pub fn http(ip: IpAddr, port: u16, path: &str) -> Answer {
    let mut tcp = connect(SocketAddr::new(ip, port));
    let mut raw = Vec::new();
    if tcp.write_all(request_text(path).as_bytes()).is_ok() {
        let _ = tcp.read_to_end(&mut raw);
    }
    parse(&raw, None)
}

/// Sends `raw` bytes over plain HTTP and returns what came back.
pub fn http_raw(ip: IpAddr, port: u16, raw: &[u8]) -> Answer {
    let mut tcp = connect(SocketAddr::new(ip, port));
    let mut back = Vec::new();
    if tcp.write_all(raw).is_ok() {
        let _ = tcp.read_to_end(&mut back);
    }
    parse(&back, None)
}

fn connect(addr: SocketAddr) -> TcpStream {
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .unwrap_or_else(|e| panic!("connect {addr}: {e}"));
    tcp.set_read_timeout(Some(Duration::from_secs(150)))
        .unwrap();
    tcp
}

fn request_text(path: &str) -> String {
    request_line("GET", path)
}

/// A request without a body; one that may carry a body says it is empty.
fn request_line(method: &str, path: &str) -> String {
    let length = if method == "GET" {
        ""
    } else {
        "Content-Length: 0\r\n"
    };
    format!("{method} {path} HTTP/1.1\r\nHost: podstage\r\n{length}Connection: close\r\n\r\n")
}

/// Status 0 and an empty body when nothing came back.
fn parse(raw: &[u8], server_cert: Option<Vec<u8>>) -> Answer {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n");
    let (head, body) = match split {
        Some(i) => (&raw[..i], raw[i + 4..].to_vec()),
        None => (raw, Vec::new()),
    };
    let status = String::from_utf8_lossy(head)
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Answer {
        status,
        body,
        server_cert,
    }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    aws_lc_rs::rand::SystemRandom::new().fill(&mut out).unwrap();
    out
}

fn pin_key(salt: &[u8; 16], pin: &str) -> [u8; 16] {
    let hash = sha256(&[salt, pin.as_bytes()]);
    hash[..16].try_into().unwrap()
}

fn sha256(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().to_vec()
}

fn aes_ecb(data: &[u8], key: &[u8; 16], encrypt: bool) -> Vec<u8> {
    let cipher = Aes128::new(&Array::from(*key));
    let mut out = data.to_vec();
    for block in out.chunks_mut(16) {
        let block: &mut Array<u8, _> = block.try_into().unwrap();
        if encrypt {
            cipher.encrypt_block(block);
        } else {
            cipher.decrypt_block(block);
        }
    }
    out
}

fn cert_signature(pem: &str) -> Vec<u8> {
    let (_, pem) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).unwrap();
    let cert = pem.parse_x509().unwrap();
    cert.signature_value.data.to_vec()
}

pub fn cert_der(pem: &str) -> CertificateDer<'static> {
    CertificateDer::from_pem_slice(pem.as_bytes()).unwrap()
}

fn key_der(pem: &str) -> PrivateKeyDer<'static> {
    PrivateKeyDer::from_pem_slice(pem.as_bytes()).unwrap()
}

/// Accepts any server certificate; the test compares it with the identity.
#[derive(Debug)]
struct AnyServer;

impl ServerCertVerifier for AnyServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &algorithms())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &algorithms())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        algorithms().supported_schemes()
    }
}

fn algorithms() -> rustls::crypto::WebPkiSupportedAlgorithms {
    rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms
}
