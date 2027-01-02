//! The head's checks: its identity and its ports.

use std::fs;

use podstage_core::run::Outcome;
use podstage_proto::api::CheckStatus::{Fail, Info, Ok, Warn};
use podstage_testkit::covers;
use serde_json::json;

use super::world::{World, ran};

const HEAD_PS: &str = "podman ps -a --filter label=io.podstage.head --format json";

/// One DER element.
fn der(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match body.len() {
        n if n < 0x80 => out.push(n as u8),
        n if n < 0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(body);
    out
}

fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    der(0x30, &parts.concat())
}

fn int(bytes: &[u8]) -> Vec<u8> {
    der(0x02, bytes)
}

/// AlgorithmIdentifier of `oid` (its contents) with NULL parameters.
fn algorithm(oid: &[u8]) -> Vec<u8> {
    seq(&[der(0x06, oid), vec![0x05, 0x00]])
}

const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const SHA256_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const E: &[u8] = &[0x01, 0x00, 0x01];

/// A 1024-bit modulus as DER writes it (a zero before the high bit).
fn modulus(fill: u8) -> Vec<u8> {
    let mut n = vec![0x00];
    n.extend([fill; 128]);
    n
}

fn pem(label: &str, der: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in der.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    let lines: Vec<&str> = text
        .as_bytes()
        .chunks(64)
        .map(|l| std::str::from_utf8(l).unwrap())
        .collect();
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}

/// A certificate whose SubjectPublicKeyInfo holds the RSA key `n`, `e`;
/// its signature signs nothing, the check verifies none.
fn cert(n: &[u8], e: &[u8]) -> String {
    let mut bits = vec![0u8];
    bits.extend(seq(&[int(n), int(e)]));
    let spki = seq(&[algorithm(RSA), der(0x03, &bits)]);
    let name = seq(&[]);
    let validity = seq(&[der(0x17, b"250101000000Z"), der(0x17, b"350101000000Z")]);
    let tbs = seq(&[
        der(0xa0, &int(&[2])),
        int(&[0x01]),
        algorithm(SHA256_RSA),
        name.clone(),
        validity,
        name,
        spki,
    ]);
    pem(
        "CERTIFICATE",
        &seq(&[tbs, algorithm(SHA256_RSA), der(0x03, &[0, 1, 2, 3])]),
    )
}

/// A PKCS#8 RSA key with the public half `n`, `e`.
fn key(n: &[u8], e: &[u8]) -> String {
    let small = [
        int(&[3]),
        int(&[5]),
        int(&[7]),
        int(&[1]),
        int(&[1]),
        int(&[1]),
    ];
    let mut parts = vec![int(&[0]), int(n), int(e)];
    parts.extend(small);
    let rsa = seq(&parts);
    pem(
        "PRIVATE KEY",
        &seq(&[int(&[0]), algorithm(RSA), der(0x04, &rsa)]),
    )
}

fn identity(w: &World, cert: &str, key: &str, unique_id: &str) {
    w.data_file("host/identity/cert.pem", cert);
    w.data_file("host/identity/key.pem", key);
    w.data_file("host/identity/unique_id", unique_id);
}

#[test]
fn test_host_identity_reports_a_mismatched_key() {
    covers!("F-DOC-10");
    let w = World::new();
    // Before the service's first start there is none, or an empty folder.
    let row = w.row("host-identity");
    assert_eq!(row.status, Info, "{}", row.detail);
    assert!(row.detail.contains("first start"), "{}", row.detail);
    fs::create_dir_all(w.ctx.paths.identity_dir()).unwrap();
    assert_eq!(w.row("host-identity").status, Info);

    // A matching pair and its unique id.
    let (a, b) = (modulus(0xc5), modulus(0xc7));
    identity(&w, &cert(&a, E), &key(&a, E), "0123456789abcdef\n");
    let row = w.row("host-identity");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(
        row.detail.contains("the key matches the certificate"),
        "{}",
        row.detail
    );

    // The key of another pair: the head refuses to start.
    w.data_file("host/identity/key.pem", &key(&b, E));
    let row = w.row("host-identity");
    assert_eq!(row.status, Fail, "{}", row.detail);
    assert!(
        row.detail.contains("key.pem does not belong to cert.pem"),
        "{}",
        row.detail
    );
    assert!(row.detail.contains("pairs again"), "{}", row.detail);
    assert!(row.fix.is_none(), "only a person drops an identity");
    // The modulus alike, the exponent not.
    w.data_file("host/identity/key.pem", &key(&a, &[0x03]));
    assert_eq!(w.row("host-identity").status, Fail);

    // A key that is no PKCS#8 RSA key, or no PEM at all.
    w.data_file(
        "host/identity/key.pem",
        "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----\n",
    );
    let row = w.row("host-identity");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("PKCS#8 RSA key"), "{}", row.detail);
    w.data_file(
        "host/identity/key.pem",
        &pem("PRIVATE KEY", &[0x30, 0x05, 0x02]),
    );
    assert_eq!(w.row("host-identity").status, Fail);

    // A file missing, a unique id of another shape.
    identity(&w, &cert(&a, E), &key(&a, E), "0123456789abcdef\n");
    fs::remove_file(w.ctx.paths.identity_dir().join("unique_id")).unwrap();
    let row = w.row("host-identity");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("holds no unique_id"), "{}", row.detail);
    w.data_file("host/identity/unique_id", "0123-4567\n");
    let row = w.row("host-identity");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("16 hex digits"), "{}", row.detail);
    fs::remove_file(w.ctx.paths.identity_dir().join("cert.pem")).unwrap();
    let row = w.row("host-identity");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("holds no cert.pem"), "{}", row.detail);
    assert!(w.sim.calls().iter().all(|c| c.display() == "id -un"));
}

#[test]
fn test_head_port_held_by_another_program_fails() {
    covers!("F-DOC-12");
    let w = World::new();
    w.bases(&[30000]);
    // The ports are the world's table: the check binds no socket.
    let p = 47984;
    let base = p + 5;
    w.hold(p);
    w.config(|c| {
        c.host.port_base = base;
        c.web.port = 20000;
        c.web.lan = Some(true);
    });
    w.sim.on(HEAD_PS, ran(0, "[]"));
    w.sim.on(
        &format!("ss -Hltnp sport = :{p}"),
        ran(
            0,
            &format!("LISTEN 0 128 0.0.0.0:{p} 0.0.0.0:* users:((\"streamd\",pid=4242,fd=7))\n"),
        ),
    );
    // HTTPS of the head, port_base - 5, held by another program: named.
    let row = w.row("head-ports");
    assert_eq!(row.status, Fail, "{}", row.detail);
    assert!(
        row.detail
            .starts_with(&format!("{p}/tcp is held by streamd (pid 4242)")),
        "{}",
        row.detail
    );
    assert!(row.detail.contains("instead of the head"), "{}", row.detail);
    assert!(
        !row.detail.contains(&format!("{base}/tcp is held")),
        "{}",
        row.detail
    );
    assert!(row.fix.is_none());
    // A holder ss does not name (another user's) still fails.
    w.sim.on(&format!("ss -Hltnp sport = :{p}"), ran(0, ""));
    let row = w.row("head-ports");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("another user"), "{}", row.detail);
    // Silent ss: could not look.
    w.sim
        .on(&format!("ss -Hltnp sport = :{p}"), Outcome::NoAnswer);
    let row = w.row("head-ports");
    assert_eq!(row.status, Warn);
    assert!(row.detail.starts_with("could not look"), "{}", row.detail);

    // This instance's head holds its ports: fine.
    let head = json!([{
        "Id": "c0ffee",
        "Names": ["podstage-host"],
        "State": "running",
        "Labels": { "io.podstage.head": "1" },
        "ImageID": "sha256:abc"
    }]);
    w.sim.on(HEAD_PS, ran(0, &head.to_string()));
    let row = w.row("head-ports");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert!(
        row.detail.contains("held by podstage-host"),
        "{}",
        row.detail
    );

    // Both free.
    w.free(p);
    w.sim.clear();
    let row = w.row("head-ports");
    assert_eq!(row.status, Ok, "{}", row.detail);
    assert_eq!(row.detail, format!("{p}/tcp and {base}/tcp free"));
    assert!(w.sim.calls().is_empty());

    // A head port a session publishes (RTSP 30021 over TCP, video 30009
    // over UDP) or the web port: the head's start refuses it, the row says
    // why.
    for base in [30021, 30014] {
        w.config(|c| c.host.port_base = base);
        let row = w.row("head-ports");
        assert_eq!(row.status, Fail, "{base}");
        assert!(
            row.detail.contains("published by sandbox[0]"),
            "{}",
            row.detail
        );
        assert!(row.detail.contains("host.port_base"), "{}", row.detail);
    }
    w.config(|c| c.host.port_base = 20005);
    let row = w.row("head-ports");
    assert_eq!(row.status, Fail);
    assert!(row.detail.contains("is web.port"), "{}", row.detail);
    // The sandbox's own base: it publishes neither of the head's ports.
    w.config(|c| c.host.port_base = 30000);
    let row = w.row("head-ports");
    assert!(!row.detail.contains("host.port_base"), "{}", row.detail);
}

/// Without a reason to open them the head's ports are closed: another
/// program there is in nobody's way, and the row says what opens them.
#[test]
fn test_closed_head_ports_name_what_opens_them() {
    covers!("F-DOC-12", "F-HST-33");
    let w = World::new();
    w.hold(47989);
    for lan in [None, Some(false)] {
        w.config(|c| c.web.lan = lan);
        let row = w.row("head-ports");
        assert_eq!(row.status, Info, "{}", row.detail);
        assert!(
            row.detail.contains("switch on 'Access from the network'"),
            "{}",
            row.detail
        );
        assert!(row.fix.is_none());
    }
    // A paired Moonlight needs them, whatever the setting says.
    let cert = cert(&modulus(0xc5), E);
    podstage_core::auth::devices::add_moonlight(&w.ctx, "steamdeck", &cert).unwrap();
    w.sim.on(HEAD_PS, ran(0, "[]"));
    w.sim.on("ss -Hltnp sport = :47989", ran(0, ""));
    assert_eq!(w.row("head-ports").status, Fail);
}
