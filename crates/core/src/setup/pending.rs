//! The root lines handed out and not reported yet, in
//! `state/root-lines.json`: per line its nonce and, per item, the checks it
//! fixes and the firewall gaps it opens. `fix::applied` reads the markers
//! of a line's output against it. The last [`KEEP`] lines are kept; a line
//! reported after it was taken or dropped finds nothing and marks nothing.

use std::time::Duration;

use podstage_proto::Code;
use serde::{Deserialize, Serialize};

use super::{invalid, shell};
use crate::doctor::firewall::{Gaps, Tool};
use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::run::Ctx;

const FILE: &str = "root-lines.json";
const LOCK: &str = "root-lines.lock";
const KEEP: usize = 8;
const LOCK_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Line {
    pub(crate) nonce: String,
    pub(crate) items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub(crate) checks: Vec<String>,
    /// The gaps a firewall item opens, for the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) firewall: Option<Opened>,
}

/// [`Gaps`] as the state file holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Opened {
    pub(crate) ufw: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unread: bool,
    pub(crate) tcp: Vec<u16>,
    pub(crate) udp: Vec<u16>,
    pub(crate) mdns: bool,
}

impl Opened {
    pub(crate) fn of(gaps: &Gaps) -> Opened {
        Opened {
            ufw: gaps.tool == Tool::Ufw,
            unread: gaps.unread,
            tcp: gaps.tcp.clone(),
            udp: gaps.udp.clone(),
            mdns: gaps.mdns,
        }
    }

    pub(crate) fn gaps(&self) -> Gaps {
        Gaps {
            tool: if self.ufw { Tool::Ufw } else { Tool::Firewalld },
            unread: self.unread,
            tcp: self.tcp.clone(),
            udp: self.udp.clone(),
            mdns: self.mdns,
        }
    }
}

fn read(ctx: &Ctx) -> Vec<Line> {
    let path = ctx.paths.state_dir().join(FILE);
    match fsx::read_json_strict::<Vec<Line>>(&path) {
        Ok(lines) => lines.unwrap_or_default(),
        Err(e) => {
            // A broken file holds no line that can still be told apart.
            log::warn!("the pending root lines are unreadable, none is pending: {e}");
            Vec::new()
        }
    }
}

fn write(ctx: &Ctx, lines: &[Line]) -> Result<()> {
    let text = serde_json::to_vec(lines)
        .map_err(|e| Error::new(Code::Internal, format!("{FILE} cannot be written: {e}")))?;
    fsx::write_atomic(&ctx.paths.state_dir().join(FILE), &text)
}

/// The nonce of the pending line for `items`: a pending line with the
/// same items keeps its nonce and becomes the newest, so a plan read again
/// before the output comes back hands out the same line; else a new line
/// is kept as the newest. Without the reuse, the output of the first line
/// would name a line that a reread pushed out of the last [`KEEP`].
pub(crate) fn register(ctx: &Ctx, items: Vec<Item>) -> Result<String> {
    let _lock = locks::file_lock(&ctx.paths.state_dir().join(LOCK), LOCK_WAIT)?;
    let mut lines = read(ctx);
    let line = match lines.iter().position(|l| l.items == items) {
        Some(at) => lines.remove(at),
        None => Line {
            nonce: shell::nonce()?,
            items,
        },
    };
    let nonce = line.nonce.clone();
    lines.push(line);
    let extra = lines.len().saturating_sub(KEEP);
    lines.drain(..extra);
    write(ctx, &lines)?;
    Ok(nonce)
}

/// The nonces of the markers in `output`: lines that start with
/// `@@podstage-fix-`, 8 hex digits and a space.
fn marked(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix(shell::MARKER_PREFIX)?;
            let nonce = rest.get(..8)?;
            let hex = nonce.bytes().all(|b| b.is_ascii_hexdigit());
            (hex && rest[8..].starts_with(' ')).then_some(nonce)
        })
        .collect()
}

/// Takes the pending line `output` belongs to. With a marker in it: the
/// pending line one of its markers names; when none is pending (taken
/// already, older than the last [`KEEP`], or never handed out),
/// `Code::Invalid` and nothing is taken: marking the newest line instead
/// would report another line's checks, silently. Without any marker (a
/// dismissed `pkexec` prints none): the newest line. None when nothing is
/// pending. A taken line is no longer pending.
pub(crate) fn take(ctx: &Ctx, output: &str) -> Result<Option<Line>> {
    let _lock = locks::file_lock(&ctx.paths.state_dir().join(LOCK), LOCK_WAIT)?;
    let mut lines = read(ctx);
    let nonces = marked(output);
    let at = if nonces.is_empty() {
        match lines.len().checked_sub(1) {
            Some(at) => at,
            None => return Ok(None),
        }
    } else {
        lines
            .iter()
            .rposition(|l| nonces.contains(&l.nonce.as_str()))
            .ok_or_else(|| {
                invalid(
                    "output",
                    "the output names no pending root line: it was reported already or is older than the last 8 lines",
                )
            })?
    };
    let line = lines.remove(at);
    write(ctx, &lines)?;
    Ok(Some(line))
}
