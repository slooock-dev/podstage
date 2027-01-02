//! What the firewall holds now, for setup and the uninstall rather than
//! for a check: which firewall runs, the ports firewalld lists, ufw's exact
//! single-port allows, and every port this install's fixes open. Asked the
//! way the checks ask; nothing here changes the firewall.

use std::collections::BTreeSet;
use std::fs;

use super::super::CALL_TIMEOUT;
use super::{Host, Tool, UFW_RULES, UfwRule, parse_ufw, stream_ports, ufw_enabled};
use crate::config::Config;
use crate::run::{Cmd, Ctx, Outcome};

/// Every port this install's fixes open, as `port/proto`: the stream
/// ports, then the web port whether LAN access is on now or not.
pub(crate) fn own_ports(cfg: &Config) -> Vec<String> {
    let mut wanted = stream_ports(cfg);
    let mut tokens = wanted.tokens();
    if wanted.tcp.insert(cfg.web.port) {
        tokens.push(format!("{}/tcp", cfg.web.port));
    }
    tokens
}

/// An answer of the firewall, or why there is none. `Unread` is never
/// "nothing there": the uninstall leaves what it could not look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Read<T> {
    Is(T),
    Unread(String),
}

/// What `firewall-cmd --state` says of firewalld.
pub(super) enum Firewalld {
    Runs,
    /// It runs and refused the question (exit 253, not authorized), as it
    /// will every other one of this session.
    RootOnly,
    Off,
    NoAnswer,
}

impl Firewalld {
    pub(super) fn of(state: &Outcome) -> Firewalld {
        match state {
            Outcome::NoAnswer => Firewalld::NoAnswer,
            Outcome::Ran { status: 0, out, .. } if out.contains("running") => Firewalld::Runs,
            Outcome::Ran { status: 253, .. } => Firewalld::RootOnly,
            _ => Firewalld::Off,
        }
    }
}

/// The firewall that runs, asked as the checks ask: firewalld when
/// `firewall-cmd --state` says so, else ufw when it is on, else None.
/// `Unread` when `firewall-cmd` gives no answer or ufw's config cannot be
/// read.
pub(crate) fn running(ctx: &Ctx, host: &Host) -> Read<Option<Tool>> {
    match Firewalld::of(&firewall_cmd(ctx, "--state")) {
        Firewalld::NoAnswer => return Read::Unread("firewall-cmd --state gave no answer".into()),
        Firewalld::Runs | Firewalld::RootOnly => return Read::Is(Some(Tool::Firewalld)),
        Firewalld::Off => {}
    }
    match ufw_enabled(host) {
        Ok(true) => Read::Is(Some(Tool::Ufw)),
        Ok(false) => Read::Is(None),
        Err(()) => Read::Unread("the ufw configuration cannot be read".into()),
    }
}

fn firewall_cmd(ctx: &Ctx, arg: &str) -> Outcome {
    let cmd = Cmd::new("firewall-cmd").arg(arg).timeout(CALL_TIMEOUT);
    ctx.run.run(&cmd)
}

fn unread(arg: &str, outcome: &Outcome) -> String {
    match outcome {
        Outcome::NoAnswer => format!("firewall-cmd {arg} gave no answer"),
        Outcome::NotFound => "firewall-cmd is not installed".to_owned(),
        Outcome::Ran { status, .. } => format!("firewall-cmd {arg} failed (exit {status})"),
    }
}

/// The `port/proto` tokens firewalld lists.
pub(crate) fn firewalld_ports(ctx: &Ctx) -> Read<BTreeSet<String>> {
    match firewall_cmd(ctx, "--list-ports") {
        Outcome::Ran { status: 0, out, .. } => {
            Read::Is(out.split_whitespace().map(str::to_owned).collect())
        }
        other => Read::Unread(unread("--list-ports", &other)),
    }
}

/// firewalld lets the mDNS service in: exit 0 with `yes`, exit 1 with
/// `no`; anything else is unread.
pub(crate) fn firewalld_mdns(ctx: &Ctx) -> Read<bool> {
    match firewall_cmd(ctx, "--query-service=mdns") {
        Outcome::Ran { status: 0, out, .. } => Read::Is(out.trim().ends_with("yes")),
        Outcome::Ran { status: 1, .. } => Read::Is(false),
        other => Read::Unread(unread("--query-service=mdns", &other)),
    }
}

/// ufw is installed and on. A config that cannot be read counts as off:
/// nothing is recorded on a guess.
pub(crate) fn ufw_on(host: &Host) -> bool {
    ufw_enabled(host) == Ok(true)
}

/// The `port/proto` of every exact single-port allow rule for everyone in
/// ufw's rule list, which `ufw delete allow <port/proto>` matches; None
/// when the list cannot be read.
pub(crate) fn ufw_single_ports(host: &Host) -> Option<BTreeSet<String>> {
    let text = fs::read_to_string(host.path(UFW_RULES)).ok()?;
    let single = |r: &UfwRule| match r.spans.as_slice() {
        [(lo, hi)] if r.accept && lo == hi => Some(format!("{lo}/{}", r.proto)),
        _ => None,
    };
    Some(parse_ufw(&text).iter().filter_map(single).collect())
}
