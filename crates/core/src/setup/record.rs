//! The record of the firewall fixes that ran through ufw, or a firewalld
//! that answers only root: `data_dir/ufw-fix.json`, in the format of the
//! version before this one (per check name a list of `port/proto`, `true`
//! for mDNS). ufw keeps its rule list root-only on most distributions, so
//! the doctor cannot see what is open; the record stands in for it, and the
//! uninstall deletes only the ufw rules it names. A port is recorded only
//! once its fix ran with exit 0 while the firewall was on, or was marked
//! done by hand.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use podstage_proto::Code;
use serde_json::{Map, Value};

use crate::doctor::firewall::{Gaps, Read, Tool};
use crate::error::{Error, Result};
use crate::fsx;
use crate::run::Ctx;

const FILE: &str = "ufw-fix.json";

pub(crate) fn path(ctx: &Ctx) -> PathBuf {
    ctx.paths.data_dir.join(FILE)
}

/// The record's key of a firewall check id.
pub(crate) fn key(check: &str) -> Option<&'static str> {
    match check {
        "stream-firewall" => Some("stream firewall"),
        "web-firewall" => Some("web firewall"),
        "mdns-firewall" => Some("mdns firewall"),
        _ => None,
    }
}

/// The record; empty when there is none. A file that cannot be read or
/// is no JSON object is unread, with the reason logged: it may name open
/// ports, and read as empty they would be reported gone while they stay
/// open, silently.
fn read(ctx: &Ctx) -> Read<Map<String, Value>> {
    let path = path(ctx);
    let why = match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(Value::Object(map)) => return Read::Is(map),
            Ok(_) => "it is no JSON object".to_owned(),
            Err(e) => format!("it is no JSON: {e}"),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Read::Is(Map::new()),
        Err(e) => e.to_string(),
    };
    log::warn!("{} cannot be read: {why}", path.display());
    Read::Unread(why)
}

/// Adds what the fix of `check` opened: the ports of `gaps` to the list
/// already recorded, or `true` for mDNS. Gaps of a firewalld that answers
/// what is open are not recorded.
pub(crate) fn add(ctx: &Ctx, check: &str, gaps: &Gaps) -> Result<()> {
    let Some(key) = key(check) else {
        return Ok(());
    };
    if gaps.tool != Tool::Ufw && !gaps.unread {
        return Ok(());
    }
    // A record that cannot be read is replaced: the fix that ran is what
    // can be recorded, and `read` logged what was there.
    let mut record = match read(ctx) {
        Read::Is(record) => record,
        Read::Unread(_) => Map::new(),
    };
    if gaps.mdns {
        record.insert(key.to_owned(), Value::Bool(true));
    } else {
        let mut list: Vec<Value> = match record.get(key) {
            Some(Value::Array(list)) => list.clone(),
            _ => Vec::new(),
        };
        let tokens = gaps
            .tcp
            .iter()
            .map(|p| format!("{p}/tcp"))
            .chain(gaps.udp.iter().map(|p| format!("{p}/udp")));
        for token in tokens {
            if !list.iter().any(|v| v.as_str() == Some(token.as_str())) {
                list.push(Value::String(token));
            }
        }
        record.insert(key.to_owned(), Value::Array(list));
    }
    let text = serde_json::to_string(&Value::Object(record))
        .map_err(|e| Error::new(Code::Internal, format!("{FILE} cannot be written: {e}")))?;
    fsx::write_atomic(&path(ctx), text.as_bytes())
}

/// The ports the stream and web fixes recorded, as `port/proto`; unread
/// when the record cannot be read.
pub(crate) fn ports(ctx: &Ctx) -> Read<BTreeSet<String>> {
    let record = match read(ctx) {
        Read::Is(record) => record,
        Read::Unread(why) => return Read::Unread(why),
    };
    Read::Is(
        ["stream firewall", "web firewall"]
            .iter()
            .filter_map(|k| record.get(*k)?.as_array().cloned())
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .filter(|t| token_ok(t))
            .collect(),
    )
}

/// Whether the mDNS fix is recorded; unread when the record cannot be
/// read.
pub(crate) fn mdns(ctx: &Ctx) -> Read<bool> {
    match read(ctx) {
        Read::Is(record) => Read::Is(record.get("mdns firewall") == Some(&Value::Bool(true))),
        Read::Unread(why) => Read::Unread(why),
    }
}

/// `port/tcp` or `port/udp` with a port of 1 to 65535: a hand-edited
/// record never puts other words into a root line.
fn token_ok(token: &str) -> bool {
    token.split_once('/').is_some_and(|(port, proto)| {
        port.parse::<u16>().is_ok_and(|p| p > 0) && matches!(proto, "tcp" | "udp")
    })
}
