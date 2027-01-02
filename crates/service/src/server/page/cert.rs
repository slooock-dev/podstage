//! The certificate of the stream page: self-signed, made once by the service
//! and kept in one private file with its key.
//!
//! No certificate authority names a host of a home network, so a browser
//! warns once and keeps the exception a person gives by this very
//! certificate: Chrome and Edge for a week per host name, Firefox without an
//! end per host name and port. The podstage client keeps its fingerprint as
//! this host's identity. A new certificate makes all of them ask again, hence
//! the long life ([`VALID`]). A browser that already warns about an
//! unknown issuer does not look at the names any more; they are there for
//! the person who opens the details, and no LAN address is among them, which
//! DHCP may change.
//!
//! The key never leaves the file and this process: it is in no log, no
//! error and no `Debug` output.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use podstage_client::Fingerprint;
use podstage_core::error::{Error, Result};
use podstage_core::fsx;
use podstage_proto::Code;
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use serde::{Deserialize, Serialize};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, ServerConfig};

const DAY: Duration = Duration::from_secs(24 * 3600);

/// How long a certificate is valid: longer than any browser asks for one
/// that a person let in, and than most installs live.
const VALID: Duration = Duration::from_secs(3650 * 24 * 3600);

/// How long before its end a certificate is made anew.
const RENEW: Duration = Duration::from_secs(30 * 24 * 3600);

/// The common name: what the browser's certificate view shows first.
const SUBJECT: &str = "podstage";

/// The file ([`podstage_core::paths::Paths::stream_page_file`]). No `Debug`:
/// it would print the key.
#[derive(Serialize, Deserialize)]
struct Stored {
    /// PEM.
    cert: String,
    /// PKCS#8 PEM.
    key: String,
    /// The certificate's end, seconds since the epoch.
    ends: u64,
}

/// A certificate in use.
pub(super) struct Held {
    pub(super) acceptor: TlsAcceptor,
    /// What a podstage client pins.
    pub(super) fingerprint: Fingerprint,
    ends: SystemTime,
}

impl Held {
    /// The end is near or past. A certificate that starts after `now` stays:
    /// a clock that is behind at one boot would give this host a new identity,
    /// and every podstage client would ask about it.
    pub(super) fn due(&self, now: SystemTime) -> bool {
        self.ends <= now + RENEW
    }
}

/// The certificate in `file`, or a new one where none is there, where the
/// one there does not serve, where others than the user have any right on it
/// (its key may be known), or where it is [`Held::due`].
pub(super) fn open(file: &Path, name: &str, now: SystemTime) -> Result<Held> {
    let stored = private(file)
        .and_then(|()| fsx::read_json_strict::<Stored>(file))
        .unwrap_or_else(|e| {
            log::warn!("the stream page's certificate is made anew: {}", e.detail);
            None
        });
    if let Some(stored) = stored {
        match held(&stored) {
            Ok(held) if !held.due(now) => return Ok(held),
            Ok(_) => log::info!("the stream page's certificate is near its end"),
            Err(e) => log::warn!("the stream page's certificate is made anew: {}", e.detail),
        }
    }
    make(file, name, now)
}

/// Refuses a file with any group or other bit, as a restore without modes
/// leaves it. A missing one passes.
fn private(file: &Path) -> Result<()> {
    match fs::metadata(file) {
        Ok(meta) if meta.permissions().mode() & 0o077 != 0 => Err(Error::new(
            Code::StoreInvalid,
            format!("{} is open to other users", file.display()),
        )),
        _ => Ok(()),
    }
}

/// Makes a certificate for `localhost` and this host's `name`, writes it to
/// `file` (0600, whatever was there before) and answers it.
pub(super) fn make(file: &Path, name: &str, now: SystemTime) -> Result<Held> {
    let stored = generate(name, now).map_err(|e| failed("cannot make a certificate", &e))?;
    let held = held(&stored)?;
    let mut bytes = serde_json::to_vec_pretty(&stored)
        .map_err(|e| failed("cannot encode the certificate", &e))?;
    bytes.push(b'\n');
    fsx::write_private(file, &bytes)?;
    log::info!("made the stream page's certificate: {}", file.display());
    Ok(held)
}

/// An ECDSA P-256 leaf, signed with its own key: no authority, so nothing
/// but this one certificate is let in with it.
fn generate(name: &str, now: SystemTime) -> std::result::Result<Stored, rcgen::Error> {
    let mut names = vec!["localhost".to_owned()];
    if !name.is_empty() {
        names.push(name.to_owned());
        names.push(format!("{name}.local"));
    }
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut params = CertificateParams::new(names)?;
    let ends = now + VALID;
    // A device whose clock is behind takes it, too.
    params.not_before = (now - DAY).into();
    params.not_after = ends.into();
    let mut subject = DistinguishedName::new();
    subject.push(DnType::CommonName, SUBJECT);
    params.distinguished_name = subject;
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params.self_signed(&key)?;
    Ok(Stored {
        cert: cert.pem(),
        key: key.serialize_pem(),
        ends: ends
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    })
}

/// `stored` as a TLS 1.3 server. Refuses a key that is not the
/// certificate's.
fn held(stored: &Stored) -> Result<Held> {
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(stored.cert.as_bytes())
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| failed("the certificate does not read", &e))?;
    let leaf = certs
        .first()
        .ok_or_else(|| Error::new(Code::Internal, "the file holds no certificate"))?;
    let fingerprint = Fingerprint::of(leaf);
    let key = PrivateKeyDer::from_pem_slice(stored.key.as_bytes())
        .map_err(|_| Error::new(Code::Internal, "the key does not read"))?;
    // Named here: with two providers in the build rustls has no default.
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .and_then(|b| b.with_no_client_auth().with_single_cert(certs, key))
        .map_err(|e| failed("the certificate does not serve", &e))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Held {
        acceptor: TlsAcceptor::from(Arc::new(config)),
        fingerprint,
        ends: UNIX_EPOCH + Duration::from_secs(stored.ends),
    })
}

fn failed(what: &str, e: &dyn std::fmt::Display) -> Error {
    Error::new(Code::Internal, format!("{what}: {e}"))
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;
    use x509_parser::extensions::GeneralName;
    use x509_parser::pem::parse_x509_pem;

    use super::*;

    fn stored(file: &Path) -> Stored {
        fsx::read_json_strict(file).unwrap().unwrap()
    }

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn at(days: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_800_000_000) + DAY * u32::try_from(days).unwrap()
    }

    #[test]
    fn test_the_certificate_is_made_once_in_a_private_file() {
        covers!("F-BRS-10");
        let dir = folder();
        let file = dir.path().join("host/stream-page.json");
        open(&file, "desk", at(0)).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(file.parent().unwrap()), 0o700);
        let first = fs::read(&file).unwrap();
        // The next starts take the same one: a new one asks every browser
        // again.
        for days in [0, 400, 3600] {
            open(&file, "desk", at(days)).unwrap();
            assert_eq!(fs::read(&file).unwrap(), first, "after {days} days");
        }
        // Another host name is no reason either.
        open(&file, "other", at(1)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), first);
    }

    #[test]
    fn test_the_certificate_names_the_host_and_is_no_authority() {
        covers!("F-BRS-10");
        let dir = folder();
        let file = dir.path().join("stream-page.json");
        make(&file, "desk", at(0)).unwrap();
        let pem = stored(&file).cert;
        let (_, pem) = parse_x509_pem(pem.as_bytes()).unwrap();
        let cert = pem.parse_x509().unwrap();
        let names: Vec<&str> = cert
            .subject_alternative_name()
            .unwrap()
            .unwrap()
            .value
            .general_names
            .iter()
            .map(|n| match n {
                GeneralName::DNSName(name) => *name,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(names, ["localhost", "desk", "desk.local"]);
        assert!(!cert.is_ca());
        assert_eq!(cert.subject().to_string(), "CN=podstage");
        let seconds =
            |t: SystemTime| i64::try_from(t.duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap();
        assert_eq!(cert.validity().not_before.timestamp(), seconds(at(0) - DAY));
        assert_eq!(cert.validity().not_after.timestamp(), seconds(at(3650)));
        assert_eq!(stored(&file).ends, seconds(at(3650)).unsigned_abs());
        // Without a host name.
        make(&file, "", at(0)).unwrap();
    }

    #[test]
    fn test_the_certificate_is_renewed_before_its_end() {
        covers!("F-BRS-10");
        let dir = folder();
        let file = dir.path().join("stream-page.json");
        let held = open(&file, "desk", at(0)).unwrap();
        assert!(!held.due(at(3619)));
        assert!(held.due(at(3620)));
        assert!(held.due(at(4000)));
        // A clock that is years behind for a while, as after a dead battery:
        // the clients know this host by its certificate.
        assert!(!held.due(at(0) - 2000 * DAY));
        let first = stored(&file).cert;
        open(&file, "desk", at(3620)).unwrap();
        let next = stored(&file);
        assert_ne!(next.cert, first);
        assert!(!open(&file, "desk", at(3621)).unwrap().due(at(3621)));
    }

    #[test]
    fn test_a_file_that_does_not_serve_is_made_anew() {
        covers!("F-BRS-10");
        let dir = folder();
        let file = dir.path().join("stream-page.json");
        make(&file, "desk", at(0)).unwrap();
        let one = stored(&file);
        make(&file, "desk", at(0)).unwrap();
        let two = stored(&file);
        let ends = one.ends;
        let mixed = Stored {
            cert: one.cert,
            key: two.key,
            ends,
        };
        for bytes in [
            b"{".to_vec(),
            b"{}".to_vec(),
            serde_json::to_vec(&mixed).unwrap(),
            br#"{"cert": "", "key": "", "ends": 9999999999}"#.to_vec(),
        ] {
            fs::write(&file, &bytes).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            open(&file, "desk", at(0)).unwrap();
            assert_ne!(fs::read(&file).unwrap(), bytes);
        }
        // One that others could read serves no more, whatever it holds.
        for bits in [0o640, 0o604, 0o620, 0o601] {
            let before = stored(&file).cert;
            fs::set_permissions(&file, fs::Permissions::from_mode(bits)).unwrap();
            open(&file, "desk", at(0)).unwrap();
            assert_ne!(stored(&file).cert, before, "{bits:o}");
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{bits:o}");
        }
        // A place that cannot be written is an error, not a certificate that
        // changes with every start.
        assert!(open(&dir.path().join("stream-page.json/x"), "desk", at(0)).is_err());
    }
}
