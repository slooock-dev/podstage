//! The switch of the LAN between the sessions: what it is, its end.

use std::time::Duration;

use podstage_proto::Code;

use super::{ASK_TIMEOUT, failure, is_live, names_absent};
use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome};

/// The switch of the session LAN as podman has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    /// With the host pid of its init process, 0 before it has one.
    Running(u32),
    Dead,
    Absent,
}

/// State, pid and [`super::LAN_LABEL`] of the switch, in one call.
const SWITCH_FORMAT: &str =
    r#"{{.State.Status}} {{.State.Pid}} {{index .Config.Labels "io.podstage.lan"}}"#;

/// This instance's switch, by its name and its label. A container of the
/// user that has the name is an error, as is a podman that does not answer:
/// no caller then replaces, removes or enters it.
pub(crate) fn switch(ctx: &Ctx, timeout: Duration) -> Result<Switch> {
    let name = ctx.paths.lan_container();
    let cmd = Cmd::new("podman")
        .args(["container", "inspect", "--format", SWITCH_FORMAT, &name])
        .timeout(timeout);
    let out = match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, out, .. } => out,
        Outcome::Ran { out, err, .. } if names_absent(&out, &err) => return Ok(Switch::Absent),
        _ => String::new(),
    };
    let mut words = out.split_whitespace();
    let (Some(state), Some(pid)) = (words.next(), words.next().and_then(|p| p.parse().ok())) else {
        return Err(Error::new(
            Code::NoAnswer,
            format!("podman does not say whether {name} runs"),
        ));
    };
    if words.next().is_none() {
        return Err(Error::new(
            Code::Internal,
            format!("the container {name} is not podstage's: rename or remove it"),
        ));
    }
    Ok(match is_live(&state.to_ascii_lowercase()) {
        true => Switch::Running(pid),
        false => Switch::Dead,
    })
}

/// Removes the LAN switch of this instance, running or not. None there is
/// no error. Only for a caller that knows that no session runs: the ones on
/// it would lose their LAN.
pub(crate) fn remove_lan(ctx: &Ctx) -> Result<()> {
    match switch(ctx, ASK_TIMEOUT)? {
        Switch::Absent => Ok(()),
        _ => remove_switch(ctx, &ctx.paths.lan_container()),
    }
}

/// [`remove_lan`] of a `container` the caller knows by its label, without a
/// grace: it holds nothing.
pub(crate) fn remove_switch(ctx: &Ctx, container: &str) -> Result<()> {
    let cmd = Cmd::new("podman")
        .args(["rm", "-f", "-t", "0", "--", container])
        .timeout(ASK_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => Ok(()),
        Outcome::Ran { out, err, .. } if names_absent(&out, &err) => Ok(()),
        other => Err(failure(&cmd, other)),
    }
}
