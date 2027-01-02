//! The head's checks: its identity and its two ports.
//!
//! The head answers Moonlight on `host.port_base` (HTTP) and
//! `host.port_base - 5` (HTTPS with the identity). Neither fails loudly
//! from the outside: a head without a usable identity does not start, and
//! a port another program holds makes Moonlight reach that program, which
//! answers as a host of its own.

use std::fs;
use std::io;
use std::time::Duration;

use podstage_proto::Code;

use super::{Env, Finding, Lan, podman_trouble};
use crate::auth;
use crate::config::HEAD_PORTS;
use crate::ops::host::listen;
use crate::paths::IDENTITY_CERT as CERT;
use crate::podman::argv::Listen;
use crate::podman::calls;
use crate::podman::ports::{self, Port, Proto};
use crate::run::Outcome;

/// The identity's files, as `podstage-host identity new` writes them.
const KEY: &str = "key.pem";
const UNIQUE_ID: &str = "unique_id";

/// What the head says of a broken identity: it is never replaced on its
/// own, every paired device trusts its certificate.
const REMAKE: &str = "the head does not start; removing the folder makes a new identity at the next start, after which every Moonlight device pairs again";

/// The identity the head serves: `identity_dir` with a certificate, the
/// RSA key that belongs to it and a unique id of 16 hex digits, the files
/// the head refuses to start without. No folder or an empty one is the
/// state before the service's first start, which makes it. No fix: only
/// a person may drop an identity.
pub(super) fn host_identity(env: &Env) -> Finding {
    let dir = env.ctx.paths.identity_dir();
    let empty = match fs::read_dir(&dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(_) => return Finding::unknown(format!("{} cannot be listed", env.show(&dir))),
    };
    if empty {
        return Finding::info(NOT_YET);
    }
    // Shown only once there is something to say of it: `show` asks for
    // the login.
    let shown = env.show(&dir);
    let read = |name: &str| match fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Err(Finding::fail(format!("{shown} holds no {name}: {REMAKE}")).without_fix())
        }
        Err(_) => {
            Err(Finding::fail(format!("{shown}/{name} cannot be read: {REMAKE}")).without_fix())
        }
    };
    let (cert, key, unique_id) = match (read(CERT), read(KEY), read(UNIQUE_ID)) {
        (Ok(cert), Ok(key), Ok(id)) => (cert, key, id),
        (Err(f), _, _) | (_, Err(f), _) | (_, _, Err(f)) => return f,
    };
    match auth::key_matches(&cert, &key) {
        Some(true) => {}
        Some(false) => {
            return Finding::fail(format!("{KEY} does not belong to {CERT}: {REMAKE}"))
                .without_fix();
        }
        None => {
            return Finding::fail(format!(
                "{CERT} and {KEY} do not read as a certificate and its PKCS#8 RSA key: {REMAKE}"
            ))
            .without_fix();
        }
    }
    let unique_id = unique_id.trim_end_matches('\n');
    if unique_id.len() != 16 || !unique_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Finding::fail(format!("{UNIQUE_ID} is not 16 hex digits: {REMAKE}")).without_fix();
    }
    Finding::ok(format!("{shown}: the key matches the certificate"))
}

const NOT_YET: &str = "no host identity yet: the service makes it at its first start";

const CLOSED: &str = "closed: access from the network is off and no Moonlight device is paired. To pair one, switch on 'Access from the network' in Setup";

/// The head's ports ([`HEAD_PORTS`]): none of them `web.port` or a port a
/// session publishes (the check the head's start makes,
/// `Config::head_ports`), and both free or held by this instance's head.
/// A port another program holds fails with its name as `ss` tells it (a
/// program of another user stays unnamed). No fix: which program goes is
/// the person's choice. While the head has no reason to open them
/// ([`listen`]) nobody's port is in its way, and the row says what opens
/// them.
pub(super) fn head_ports(env: &Env) -> Finding {
    let cfg = match env.config() {
        Ok(cfg) => cfg,
        Err(f) => return f,
    };
    if let Err(e) = cfg.head_ports() {
        return Finding::fail(format!(
            "{}: the head does not start; choose another host.port_base",
            e.detail
        ))
        .without_fix();
    }
    let lan = matches!(env.lan(), Ok(Lan::On(_)));
    if listen(env.ctx, lan).is_ok_and(|on| on == Listen::Closed) {
        return Finding::info(CLOSED);
    }
    let base = i32::from(cfg.host.port_base);
    let wanted: Vec<u16> = HEAD_PORTS
        .iter()
        .filter_map(|o| u16::try_from(base + o).ok())
        .collect();
    let mut held = Vec::new();
    for port in &wanted {
        let probe = [Port {
            proto: Proto::Tcp,
            port: *port,
        }];
        match ports::probe_on(&*env.ctx.procs, &probe, Duration::ZERO) {
            Ok(()) => {}
            Err(e) if e.code == Code::PortBusy => held.push(*port),
            Err(_) => {
                return Finding::unknown("a socket to probe the head's ports cannot be created");
            }
        }
    }
    let list = |ports: &[u16]| {
        ports
            .iter()
            .map(|p| format!("{p}/tcp"))
            .collect::<Vec<_>>()
            .join(" and ")
    };
    if held.is_empty() {
        return Finding::ok(format!("{} free", list(&wanted)));
    }
    let head = env.ctx.paths.head_container();
    match calls::head(env.ctx) {
        Ok(Some(row)) if row.live() => {
            return Finding::ok(format!("{} held by {head}", list(&wanted)));
        }
        Ok(_) => {}
        Err(e) => return podman_trouble(&e),
    }
    let mut each = Vec::new();
    for port in &held {
        let holder = match holder(env, *port) {
            Ok(Some(name)) => format!("by {name}"),
            Ok(None) => "by a program of another user or one ss does not name".to_owned(),
            Err(f) => return f,
        };
        each.push(format!("{port}/tcp is held {holder}"));
    }
    Finding::fail(format!(
        "{}: Moonlight reaches that program instead of the head; stop it or choose another host.port_base",
        each.join(", ")
    ))
    .without_fix()
}

/// The program `ss` names as the listener on TCP `port`: the first name
/// in its `users:(("name",pid=..))` field. None when no listener is named
/// (`ss` shows the process of the caller's own user only).
fn holder(env: &Env, port: u16) -> Result<Option<String>, Finding> {
    let filter = format!(":{port}");
    match env.ask("ss", &["-Hltnp", "sport", "=", &filter]) {
        Outcome::Ran { status: 0, out, .. } => Ok(out.lines().find_map(listener)),
        Outcome::NoAnswer => Err(Finding::unknown("ss gave no answer")),
        Outcome::NotFound => Ok(None),
        Outcome::Ran { .. } => Err(Finding::unknown("ss did not answer as expected")),
    }
}

/// The program of one `ss -p` line, with its pid when it shows one.
fn listener(line: &str) -> Option<String> {
    let (_, users) = line.split_once("users:((\"")?;
    let (name, rest) = users.split_once('"')?;
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() {
        return None;
    }
    let pid = rest
        .split_once("pid=")
        .and_then(|(_, p)| p.split(|c: char| !c.is_ascii_digit()).next())
        .filter(|p| !p.is_empty());
    Some(match pid {
        Some(pid) => format!("{name} (pid {pid})"),
        None => name,
    })
}
