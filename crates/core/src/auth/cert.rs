//! The client certificate of a Moonlight device: the SHA-256 of its DER
//! bytes, the fingerprint the head keys a paired client by. Computed
//! without an X.509 parser: the bytes between the first `BEGIN
//! CERTIFICATE` and `END CERTIFICATE` lines, base64 decoded. A fingerprint
//! that differs from the head's pairs a client the head never recognises,
//! silently.

use sha2::{Digest, Sha256};

use super::Hash;

/// The SHA-256 of the DER bytes of the first certificate in `pem`; None
/// when it holds no `BEGIN CERTIFICATE` block of strict base64.
pub(super) fn fingerprint(pem: &str) -> Option<Hash> {
    der(pem).map(|der| Hash(Sha256::digest(&der).into()))
}

/// The first certificate of `pem` alone, as one PEM block of 64-column
/// base64: the bytes [`fingerprint`] hashes and nothing else. The head
/// checks each `cert_sha256` against the certificate it is sent with and
/// refuses the whole device list on one mismatch, so a stored PEM with a
/// second block or text around it would unpair every device, silently.
/// None as for [`fingerprint`].
pub fn canonical_pem(pem: &str) -> Option<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let der = der(pem)?;
    let mut text = Vec::with_capacity(der.len().div_ceil(3) * 4);
    for chunk in der.chunks(3) {
        let bits = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            text.push(if i <= chunk.len() {
                TABLE[((bits >> (18 - 6 * i)) & 0x3f) as usize]
            } else {
                b'='
            });
        }
    }
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in text.chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    Some(out)
}

/// The DER bytes of the first certificate in `pem`, not empty.
fn der(pem: &str) -> Option<Vec<u8>> {
    block(pem, "CERTIFICATE")
}

/// The DER bytes of the first `label` block in `pem`, not empty.
fn block(pem: &str, label: &str) -> Option<Vec<u8>> {
    let (_, rest) = pem.split_once(&format!("-----BEGIN {label}-----"))?;
    let (body, _) = rest.split_once(&format!("-----END {label}-----"))?;
    let text: Vec<u8> = body.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    base64(&text).filter(|der| !der.is_empty())
}

/// Whether the RSA key `key_pem` (PKCS#8, `BEGIN PRIVATE KEY`, as
/// `podstage-host identity` writes it) belongs to the first certificate
/// of `cert_pem`: the certificate's public modulus and exponent equal the
/// key's. None when either does not read as such (another key type, a
/// PKCS#1 key, DER that does not parse). Read without an X.509 parser and
/// without a signature check: the head refuses a pair whose halves
/// differ, so a mismatch here is a head that does not start.
pub fn key_matches(cert_pem: &str, key_pem: &str) -> Option<bool> {
    let cert = der(cert_pem)?;
    let key = block(key_pem, "PRIVATE KEY")?;
    Some(der::cert_rsa(&cert)? == der::key_rsa(&key)?)
}

/// The few DER shapes [`key_matches`] reads.
mod der {
    const SEQUENCE: u8 = 0x30;
    const INTEGER: u8 = 0x02;
    const BIT_STRING: u8 = 0x03;
    const OCTET_STRING: u8 = 0x04;
    const OID: u8 = 0x06;
    /// `[0] EXPLICIT`: the certificate's version.
    const VERSION: u8 = 0xa0;
    /// rsaEncryption, 1.2.840.113549.1.1.1.
    const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];

    /// An RSA public key: modulus and exponent without leading zeros.
    pub(super) type Rsa<'a> = (&'a [u8], &'a [u8]);

    /// The first element of `bytes`: tag, contents, rest. None for a
    /// multi-byte tag, an indefinite length or one of more than four
    /// bytes, or contents past the end.
    fn element(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, rest) = bytes.split_first()?;
        if tag & 0x1f == 0x1f {
            return None;
        }
        let (&first, rest) = rest.split_first()?;
        let (len, rest) = match first {
            0..=0x7f => (usize::from(first), rest),
            0x81..=0x84 => {
                let n = usize::from(first & 0x7f);
                let (len, rest) = rest.split_at_checked(n)?;
                let len = len
                    .iter()
                    .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
                (len, rest)
            }
            _ => return None,
        };
        let (contents, rest) = rest.split_at_checked(len)?;
        Some((tag, contents, rest))
    }

    /// The contents of the element at the front of `bytes` when its tag
    /// is `tag`, and the rest.
    fn take(bytes: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
        let (found, contents, rest) = element(bytes)?;
        (found == tag).then_some((contents, rest))
    }

    fn unsigned(int: &[u8]) -> &[u8] {
        let zeros = int.iter().take_while(|b| **b == 0).count();
        &int[zeros..]
    }

    /// An AlgorithmIdentifier's contents name rsaEncryption.
    fn is_rsa(algorithm: &[u8]) -> bool {
        take(algorithm, OID).is_some_and(|(oid, _)| oid == RSA)
    }

    /// The modulus and exponent at the front of an RSAPublicKey, or of an
    /// RSAPrivateKey after its version.
    fn numbers(seq: &[u8], versioned: bool) -> Option<Rsa<'_>> {
        let rest = match versioned {
            true => take(seq, INTEGER)?.1,
            false => seq,
        };
        let (n, rest) = take(rest, INTEGER)?;
        let (e, _) = take(rest, INTEGER)?;
        Some((unsigned(n), unsigned(e)))
    }

    /// The RSA key of a certificate's SubjectPublicKeyInfo.
    pub(super) fn cert_rsa(der: &[u8]) -> Option<Rsa<'_>> {
        let (cert, _) = take(der, SEQUENCE)?;
        let (tbs, _) = take(cert, SEQUENCE)?;
        let rest = match element(tbs)? {
            (VERSION, _, rest) => rest,
            _ => tbs,
        };
        let (_, rest) = take(rest, INTEGER)?; // serial number
        let (_, rest) = take(rest, SEQUENCE)?; // signature algorithm
        let (_, rest) = take(rest, SEQUENCE)?; // issuer
        let (_, rest) = take(rest, SEQUENCE)?; // validity
        let (_, rest) = take(rest, SEQUENCE)?; // subject
        let (spki, _) = take(rest, SEQUENCE)?;
        let (algorithm, rest) = take(spki, SEQUENCE)?;
        if !is_rsa(algorithm) {
            return None;
        }
        let (bits, _) = take(rest, BIT_STRING)?;
        let (0, key) = bits.split_first()? else {
            return None;
        };
        numbers(take(key, SEQUENCE)?.0, false)
    }

    /// The public half of a PKCS#8 RSA key.
    pub(super) fn key_rsa(der: &[u8]) -> Option<Rsa<'_>> {
        let (info, _) = take(der, SEQUENCE)?;
        let (_, rest) = take(info, INTEGER)?; // version
        let (algorithm, rest) = take(rest, SEQUENCE)?;
        if !is_rsa(algorithm) {
            return None;
        }
        let (octets, _) = take(rest, OCTET_STRING)?;
        numbers(take(octets, SEQUENCE)?.0, true)
    }
}

/// Standard base64 with padding; None for any other character, a length
/// that is no multiple of 4, or padding before the end.
fn base64(text: &[u8]) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let (quads, []) = text.as_chunks::<4>() else {
        return None;
    };
    let mut out = Vec::with_capacity(quads.len() * 3);
    for (i, quad) in quads.iter().enumerate() {
        let pad = quad.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && i + 1 != quads.len()) {
            return None;
        }
        let mut bits = 0u32;
        for c in &quad[..4 - pad] {
            bits = (bits << 6) | u32::from(value(*c)?);
        }
        bits <<= 6 * pad;
        let bytes = bits.to_be_bytes();
        out.extend_from_slice(&bytes[1..4 - pad]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_canonical_pem_is_the_first_block_rewrapped() {
        let body: Vec<u8> = (0u8..=200).collect();
        for len in [1, 2, 3, 47, 48, 49, 200] {
            let one = canonical_pem(&wrap(&body[..len])).unwrap();
            assert_eq!(der(&one).unwrap(), &body[..len]);
            assert!(one.lines().all(|l| l.len() <= 64), "{one}");
            let noisy = format!("junk\n{}{}", wrap(&body[..len]), wrap(b"second"));
            assert_eq!(canonical_pem(&noisy).unwrap(), one);
            assert_eq!(
                fingerprint(&one).map(|h| h.0),
                fingerprint(&noisy).map(|h| h.0)
            );
        }
        assert!(canonical_pem("no certificate").is_none());
    }

    /// `der` as a PEM block whose base64 is one line.
    fn wrap(der: &[u8]) -> String {
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            plain(der)
        )
    }

    /// Standard base64 by the textbook, for the test only.
    fn plain(der: &[u8]) -> String {
        let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in der.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(table[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn test_base64_reads_strict_standard_text_only() {
        assert_eq!(base64(b"TWFu").unwrap(), b"Man");
        assert_eq!(base64(b"TWE=").unwrap(), b"Ma");
        assert_eq!(base64(b"TQ==").unwrap(), b"M");
        assert_eq!(base64(b"").unwrap(), b"");
        for bad in [
            &b"TWF"[..],
            b"TW=u",
            b"T===",
            b"TQ==TWFu",
            b"TW-u",
            b"TWF\0",
        ] {
            assert!(base64(bad).is_none(), "{bad:?}");
        }
    }
}
