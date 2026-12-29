//! The web checks: the port, the unit, linger and discovery. All are quiet
//! while LAN access is off: there is no TCP listener then.

use std::time::Duration;

use podstage_proto::Code;

use super::old::{property, unit_state};
use super::{Env, Finding, Lan};
use crate::podman::ports::{self, Port, Proto};
use crate::run::Outcome;
use crate::setup::{self, Install, Starts};

/// The web port binds, or the unit holds it. A port held by a program
/// other than the unit is a warning, which is also what a `podstage serve`
/// started outside its unit reads as.
pub(super) fn web_port(env: &Env) -> Finding {
    let port = match env.lan() {
        Ok(Lan::On(port)) => port,
        Ok(Lan::Off(text)) => return Finding::info(text),
        Err(f) => return f,
    };
    let probe = [Port {
        proto: Proto::Tcp,
        port,
    }];
    match ports::probe_on(&*env.ctx.procs, &probe, Duration::ZERO) {
        Ok(()) => Finding::ok(format!("{port}/tcp free")),
        Err(e) if e.code == Code::PortBusy => {
            let unit = env.unit_name();
            match unit_state(env, &unit, true) {
                Err(f) => f,
                Ok(state) if state.active => Finding::ok(format!("{port}/tcp held by {unit}")),
                Ok(_) => Finding::warn(format!(
                    "{port}/tcp is in use by a program other than {unit}; the web service cannot listen (unless that program is podstage serve started outside its unit)"
                ))
                .without_fix(),
            }
        }
        Err(_) => Finding::unknown("a socket to probe the web port cannot be created"),
    }
}

/// The user unit: installed always (a local session starts it), enabled and running
/// while LAN access is on, and starting this install with the text this
/// build writes. A unit that starts a program that is gone fails at every
/// start; one that starts another podstage install is said as such, and
/// its fix takes it over; one of this install with an older text is
/// rewritten by the fix (and by the next sync).
pub(super) fn unit(env: &Env) -> Finding {
    let lan = match env.lan() {
        Ok(lan) => lan,
        Err(f) => return f,
    };
    let name = env.unit_name();
    let installed = match setup::unit::read(&env.ctx.paths) {
        Ok(installed) => installed,
        Err(_) => return Finding::unknown(format!("{name} cannot be read")),
    };
    if let Some(launcher) = installed.and_then(|u| u.launcher) {
        match Install::of(&env.ctx.paths).starts(&launcher) {
            Starts::Gone => {
                return Finding::warn(format!(
                    "{name} starts {}, which is gone",
                    env.show(&launcher)
                ));
            }
            Starts::Other => {
                return Finding::info(format!(
                    "{name} starts another podstage install ({})",
                    env.show(&launcher)
                ))
                .with_fix();
            }
            Starts::This => match setup::unit::outdated(&env.ctx.paths) {
                Ok(Some(_)) => {
                    return Finding::warn(format!(
                        "{name} has an older text than this build writes"
                    ));
                }
                Ok(None) => {}
                Err(_) => return Finding::unknown(format!("{name} cannot be read")),
            },
            Starts::Unsure => {}
        }
    }
    let state = match unit_state(env, &name, true) {
        Ok(state) => state,
        Err(f) => return f,
    };
    match lan {
        Lan::On(_) if !state.loaded => Finding::warn(format!(
            "{name} is not installed, LAN access needs it running"
        )),
        Lan::On(_) if !state.enabled => Finding::warn(format!(
            "{name} is not enabled, the web service does not start at login"
        )),
        Lan::On(_) if !state.active => Finding::warn(format!(
            "{name} is enabled but not running, see journalctl --user -u {name}"
        )),
        Lan::On(_) => Finding::ok(format!("{name} is enabled and running")),
        Lan::Off(_) if !state.loaded => Finding::info(format!(
            "{name} is not installed, setup installs it; a local session starts the service without it"
        ))
        .with_fix(),
        Lan::Off(_) if state.enabled && state.active => {
            Finding::ok(format!("{name} is enabled and running"))
        }
        Lan::Off(_) if state.active => Finding::ok(format!("{name} is running")),
        Lan::Off(_) if state.enabled => Finding::ok(format!("{name} is enabled, not running")),
        Lan::Off(_) => Finding::ok(format!("{name} is installed, starts on demand")),
    }
}

/// Without linger the user manager, and with it the unit, runs only while
/// the user is logged in: no web service after a reboot until then.
pub(super) fn linger(env: &Env) -> Finding {
    match env.lan() {
        Ok(Lan::On(_)) => {}
        Ok(Lan::Off(text)) => return Finding::info(text),
        Err(f) => return f,
    }
    let uid = rustix::process::getuid().as_raw().to_string();
    match env.ask("loginctl", &["show-user", &uid, "--property=Linger"]) {
        Outcome::NoAnswer => Finding::unknown_optional("loginctl gave no answer"),
        Outcome::Ran { status: 0, out, .. } => match property(&out, "Linger") {
            Some("yes") => Finding::ok("linger on: the web service starts at boot"),
            Some("no") => Finding::warn(
                "linger off: the web service stops with your last logout and does not start at boot",
            ),
            _ => Finding::unknown_optional("loginctl did not report linger"),
        },
        _ => Finding::unknown_optional("loginctl cannot report linger"),
    }
}

/// The service publishes `_podstage._tcp` through avahi's D-Bus interface
/// while LAN access is on; without a running avahi nothing is published
/// and devices find the host by address only.
pub(super) fn discovery(env: &Env) -> Finding {
    match env.lan() {
        Ok(Lan::On(_)) => {}
        Ok(Lan::Off(text)) => return Finding::info(text),
        Err(f) => return f,
    }
    let out = match env.ask(
        "systemctl",
        &[
            "show",
            "avahi-daemon.service",
            "--property=LoadState,ActiveState",
        ],
    ) {
        Outcome::Ran { status: 0, out, .. } => out,
        Outcome::NoAnswer => return Finding::unknown("systemctl gave no answer"),
        Outcome::NotFound => return Finding::unknown("systemctl is not installed"),
        Outcome::Ran { status, .. } => {
            return Finding::unknown(format!("systemctl failed (exit {status})"));
        }
    };
    if property(&out, "LoadState") != Some("loaded") {
        return Finding::warn(
            "avahi is not installed, nothing is published: devices find this host by address only",
        )
        .without_fix();
    }
    if property(&out, "ActiveState") == Some("active") {
        Finding::ok("avahi-daemon is running")
    } else {
        Finding::warn("avahi-daemon is not running, nothing is published")
    }
}
