//! What a pass tells the host and how the host runs one: the per-vault
//! results of a final pass on the first line of its output, and the
//! `podman exec` of the session's binary.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use podstage_proto::Code;

use crate::error::{Error, Result};
use crate::podman::calls;
use crate::run::{Ctx, Outcome};

use super::super::text::py_repr;
use super::super::vault::Vault;

/// The bound of a reconcile the service runs in the session.
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(60);
/// The binary every `podman exec` of the host runs in a session, as the
/// session sees it: the host's `data_dir/bin/podstage`, bound read-only
/// outside the HOME (`podman::argv`). A path the session can write would
/// let a game choose what the host runs with the session's keys.
pub const SESSION_BIN: &str = "/run/podstage-bin/podstage";

/// The start of the line that carries a final pass's [`VaultResult`]s,
/// the first line of `saves reconcile --final` ([`results_line`]).
pub const RESULTS_PREFIX: &str = "podstage-saves-final ";

/// Whether the saves of one vault are on the host after a pass: synced
/// once its running marker is gone (posted, or no post was due). A marker
/// that stays (the post failed or did not run) and a vault that fails are
/// not. The exit status of a pass says none of this: a pass goes on past a
/// failed vault and exits 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultResult {
    /// The vault as [`super::vaults`] spells it.
    pub vault: String,
    pub synced: bool,
    /// Why it did not sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl VaultResult {
    pub fn synced(vault: &Path) -> VaultResult {
        VaultResult {
            vault: vault.to_string_lossy().into_owned(),
            synced: true,
            why: None,
        }
    }

    pub fn failed(vault: &Path, why: impl Into<String>) -> VaultResult {
        VaultResult {
            vault: vault.to_string_lossy().into_owned(),
            synced: false,
            why: Some(why.into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Results {
    vaults: Vec<VaultResult>,
}

/// The line [`RESULTS_PREFIX`] plus `results` as one JSON object.
pub fn results_line(results: &[VaultResult]) -> String {
    let json = serde_json::to_string(&Results {
        vaults: results.to_vec(),
    });
    // Not encoded: a line that does not decode, read as every vault failed.
    format!("{RESULTS_PREFIX}{}", json.unwrap_or_default())
}

/// Splits the output of `saves reconcile --final` into its log lines and
/// its vault results. The results read only when exactly one line starts
/// with [`RESULTS_PREFIX`], it is the first, and it decodes; else None,
/// which a caller counts as every vault failed (a session binary that
/// reports none, a cut output, a log line that looks like one).
pub fn results(out: Vec<String>) -> (Vec<String>, Option<Vec<VaultResult>>) {
    let carrying = out.iter().filter(|l| l.starts_with(RESULTS_PREFIX)).count();
    let read = match carrying {
        1 => out
            .first()
            .and_then(|l| l.strip_prefix(RESULTS_PREFIX))
            .and_then(|json| serde_json::from_str::<Results>(json).ok())
            .map(|r| r.vaults),
        _ => None,
    };
    let lines = out
        .into_iter()
        .filter(|l| !l.starts_with(RESULTS_PREFIX))
        .collect();
    (lines, read)
}

/// What `vault` came to after its pass answered `ran`: read from its state,
/// not from the steps, since a failed post is recorded on the marker and
/// answers Ok.
pub(super) fn result_of(vault: &Vault, ran: &Result<()>) -> VaultResult {
    let dir = vault.path();
    if let Err(e) = ran {
        return VaultResult::failed(dir, e.detail.clone());
    }
    match vault.state() {
        Ok(state) => match state.running {
            None => VaultResult::synced(dir),
            Some(m) => VaultResult::failed(
                dir,
                m.error.unwrap_or_else(|| {
                    format!(
                        "game {} runs or its prefix is in use; not posted",
                        py_repr(&m.game)
                    )
                }),
            ),
        },
        Err(e) => VaultResult::failed(dir, e.detail),
    }
}

/// The argument list of a reconcile in the session: `saves reconcile
/// <roots :-joined> [--final] [--skip <vaults ,-joined>]`.
pub fn argv(roots: &[PathBuf], skip: &[PathBuf], last: bool) -> Vec<String> {
    let mut out = vec![
        SESSION_BIN.to_owned(),
        "saves".into(),
        "reconcile".into(),
        join(roots, ":"),
    ];
    if last {
        out.push("--final".into());
    }
    if !skip.is_empty() {
        out.push("--skip".into());
        out.push(join(skip, ","));
    }
    out
}

/// `paths` as one argument.
pub(in super::super) fn join(paths: &[PathBuf], sep: &str) -> String {
    let paths: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    paths.join(sep)
}

/// Runs a reconcile of `roots` in the running session `container` through
/// `podman exec` (60 s): `last` for the final one at the stop. The service
/// passes in `skip` the vault of every game whose `host_lock` matches on
/// the desktop (R-SAV-17): code in the session cannot see host processes,
/// and its post would write a host folder under the running desktop game.
/// The output lines on success; `Code::NoAnswer` on a timeout,
/// `Code::Internal` with the last lines on a failure. Exit 0 says nothing
/// of a vault: a final pass reports them in its first line ([`results`]).
pub fn in_session(
    ctx: &Ctx,
    container: &str,
    roots: &[PathBuf],
    skip: &[PathBuf],
    last: bool,
) -> Result<Vec<String>> {
    exec(ctx, container, argv(roots, skip, last))
}

/// Runs `podstage <args>` (the session's binary) in `container` and
/// returns its output lines.
pub fn exec(ctx: &Ctx, container: &str, args: Vec<String>) -> Result<Vec<String>> {
    match calls::exec(ctx, container, &args, EXEC_TIMEOUT) {
        Outcome::Ran { status: 0, out, .. } => Ok(out.lines().map(str::to_owned).collect()),
        Outcome::Ran {
            status, out, err, ..
        } => {
            let text = if err.trim().is_empty() { out } else { err };
            let last: Vec<&str> = text.lines().rev().take(5).collect();
            let last: Vec<&str> = last.into_iter().rev().collect();
            Err(Error::new(
                Code::Internal,
                format!(
                    "the save engine in the session exited with {status}: {}",
                    last.join(" | ")
                ),
            ))
        }
        Outcome::NoAnswer => Err(Error::new(
            Code::NoAnswer,
            format!("the save engine in {container} did not answer within 60 s"),
        )
        .with("container", container.to_owned())),
        Outcome::NotFound => Err(Error::new(Code::NotFound, "podman is not installed")),
    }
}
