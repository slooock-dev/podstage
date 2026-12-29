//! `podstage-host identity`. The host identity devices pair with: a
//! self-signed RSA certificate, its key and the GameStream unique id. A
//! paired Moonlight pins the certificate, so a new identity unpairs every
//! device: `identity new` writes into an empty folder only, and the head
//! only reads.

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::rsa::{KeyPair as RsaKeyPair, KeySize};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, KeyPair, KeyUsagePurpose,
    PublicKeyData,
};

pub const CERT: &str = "cert.pem";
pub const KEY: &str = "key.pem";
pub const UNIQUE_ID: &str = "unique_id";

/// A certificate's validity: Moonlight pins the certificate and checks no
/// dates, so this only has to outlast any install.
const VALID_DAYS: u64 = 20 * 365;

/// The identity the head serves.
#[derive(Debug, Clone)]
pub struct Identity {
    pub cert: PathBuf,
    pub key: PathBuf,
    pub cert_pem: String,
    pub key_pem: String,
    /// 16 hex digits, the GameStream `uniqueid`.
    pub unique_id: String,
}

/// `identity new --dir DIR`.
pub fn run(args: &[String]) -> Result<(), String> {
    match args {
        [new, flag, dir] if new == "new" && flag == "--dir" => create(Path::new(dir)),
        _ => Err("usage: podstage-host identity new --dir DIR".into()),
    }
}

/// The subject of a new identity's certificate.
const SUBJECT: &str = "podstage";

/// Writes a new identity into `dir`, created (0700) if missing. Refuses a
/// folder with anything in it and writes nothing then: an identity
/// replaced under a running install unpairs every device without a word.
pub fn create(dir: &Path) -> Result<(), String> {
    match fs::read_dir(dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(format!("{} is not empty", dir.display()));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?,
        Err(e) => return Err(format!("read {}: {e}", dir.display())),
    }
    let (cert, key) = generate(SUBJECT)?;
    let unique_id = new_unique_id()?;
    // The certificate last: without it the folder is no identity, so a run
    // that stops halfway leaves nothing the head would serve.
    write_private(&dir.join(KEY), key.as_bytes())?;
    write_private(&dir.join(UNIQUE_ID), format!("{unique_id}\n").as_bytes())?;
    write_private(&dir.join(CERT), cert.as_bytes())
}

/// Reads the identity in `dir`: both PEM files, a key that belongs to the
/// certificate and a unique id of 16 hex digits. Writes nothing.
pub fn load(dir: &Path) -> Result<Identity, String> {
    let read = |name: &str| {
        let path = dir.join(name);
        fs::read_to_string(&path)
            .map(|text| (path.clone(), text))
            .map_err(|e| format!("no identity: {}: {e}", path.display()))
    };
    let (cert, cert_pem) = read(CERT)?;
    let (key, key_pem) = read(KEY)?;
    let (id_path, unique_id) = read(UNIQUE_ID)?;
    let unique_id = unique_id.trim_end_matches('\n').to_owned();
    if unique_id.len() != 16 || !unique_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{}: not 16 hex digits", id_path.display()));
    }
    let pair = KeyPair::from_pem(&key_pem).map_err(|e| format!("{}: {e}", key.display()))?;
    // The pairing handshake signs with RSA PKCS#1 v1.5 and reads the key as
    // PKCS#8 only; any other key starts the head and fails every pairing.
    if pair.algorithm() != &rcgen::PKCS_RSA_SHA256 {
        return Err(format!("{}: not an RSA key", key.display()));
    }
    let public = cert_public_key(&cert_pem).map_err(|e| format!("{}: {e}", cert.display()))?;
    if public != pair.subject_public_key_info() {
        return Err(format!(
            "{} does not match {}",
            key.display(),
            cert.display()
        ));
    }
    Ok(Identity {
        cert,
        key,
        cert_pem,
        key_pem,
        unique_id,
    })
}

/// The DER SubjectPublicKeyInfo of a PEM certificate.
fn cert_public_key(pem: &str) -> Result<Vec<u8>, String> {
    let (_, pem) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).map_err(|e| e.to_string())?;
    let cert = pem.parse_x509().map_err(|e| e.to_string())?;
    Ok(cert.public_key().raw.to_vec())
}

fn new_unique_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|e| format!("random: {e}"))?;
    Ok(hex::encode_upper(bytes))
}

/// Creates `path` with mode 0600; refuses an existing file.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("create {}: {e}", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("write {}: {e}", path.display()))
}

/// A self-signed RSA 2048 certificate for `subject`: (certificate PEM,
/// PKCS#8 key PEM).
pub fn generate(subject: &str) -> Result<(String, String), String> {
    let rsa = RsaKeyPair::generate(KeySize::Rsa2048).map_err(|e| format!("RSA key: {e}"))?;
    let der: Pkcs8V1Der = rsa.as_der().map_err(|e| format!("RSA key: {e}"))?;
    let key = KeyPair::try_from(der.as_ref()).map_err(|e| format!("RSA key: {e}"))?;

    let mut params = CertificateParams::default();
    let now = std::time::SystemTime::now();
    params.not_before = now.into();
    params.not_after = (now + std::time::Duration::from_secs(VALID_DAYS * 24 * 3600)).into();
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, subject);
    params.distinguished_name = name;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
        KeyUsagePurpose::KeyCertSign,
    ];
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("certificate: {e}"))?;
    Ok((cert.pem(), key.serialize_pem()))
}
