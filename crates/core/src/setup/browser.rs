//! Opening an address in the person's browser, from the service (the tray,
//! in process) or from `podstage open` in a terminal.
//!
//! `xdg-open` runs as a transient unit of the user manager (`systemd-run
//! --user --collect --quiet`), so it gets the manager's display environment
//! (the desktop session's), not the environment the service was started
//! with, which under the unit has no display. Without `systemd-run`, without
//! a user manager or without an answer nothing opens, and the caller shows
//! the address instead.
//!
//! The address carries a local ticket: it is a secret argument of the run
//! (never printed by `Cmd::display`) and the unit gets a fixed description,
//! so the journal's "Started" line holds no ticket. It is still on the
//! command lines of `systemd-run`, `xdg-open` and the browser, which other
//! users of the machine can read; the trade's owner check is what stops
//! them (see `podstage_service::guards::local_rule`).

use std::time::Duration;

use crate::run::{Cmd, Ctx, Outcome};

/// How long `systemd-run` may take to start the unit. It returns once the
/// unit started, not when the browser opened.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What became of the open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// The user manager started `xdg-open`. Whether a browser came up is
    /// not seen from here.
    Started,
    /// Nothing was started, for the reason given: show the address.
    NotStarted(String),
}

/// Opens `url` in the browser through the user manager. Blocks for at most
/// [`TIMEOUT`].
pub fn open(ctx: &Ctx, url: &str) -> Opened {
    let cmd = Cmd::new("systemd-run")
        .args([
            "--user",
            "--collect",
            "--quiet",
            "--description=podstage open",
            "--",
            "xdg-open",
        ])
        .secret_arg(url)
        .timeout(TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Opened::Started,
        Outcome::Ran { status, err, .. } => {
            Opened::NotStarted(format!("systemd-run exited with {status}: {}", err.trim()))
        }
        Outcome::NotFound => Opened::NotStarted("systemd-run is not installed".to_owned()),
        Outcome::NoAnswer => Opened::NotStarted("systemd-run gave no answer".to_owned()),
    }
}
