//! The host-wide part of the uninstall: the udev rule and the modules
//! file, the firewall ports of this install's fixes, and mDNS when asked.
//! Planned from what the host holds before anything is removed (the ufw
//! record and the sandboxes' ports live in the folders the run may
//! change); returned as root steps for the caller to run. Only the default
//! instance has one: another instance lists the parts as the default
//! instance's and asks no firewall.
//!
//! A firewall that could not be asked, and a record or config that could
//! not be read, leave the part unread: no step removes a port then, and the
//! inventory and the run list it as not looked at. Reading it as "no
//! firewall" or "no record" would report the ports gone while they stay
//! open, silently.

use podstage_proto::api::{UninstallItem, UninstallKey, UninstallState, UninstallWhy};

use super::super::{record, udev, words};
use super::items::{MDNS, PORTS, UDEV, shown};
use crate::config;
use crate::doctor::Host;
use crate::doctor::firewall::{self, MDNS_RULE, Read, Tool};
use crate::run::Ctx;

/// A part that was looked at, or why not and the file that could not be
/// read (empty for the firewall).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Look<T> {
    Is(T),
    Unread(UninstallWhy, String),
}

/// What the root part removes.
#[derive(Debug, Clone)]
pub(super) struct RootPart {
    /// This is the default instance, whose parts these are.
    own: bool,
    /// The firewall that holds the ports, when one runs.
    tool: Option<Tool>,
    ports: Look<Vec<String>>,
    mdns: Look<bool>,
    /// A rule of podstage or the modules file exists.
    udev: bool,
    /// The files the removal of the rules takes, and its steps.
    files: String,
    rules: Vec<Vec<String>>,
}

impl RootPart {
    /// Asks the firewall and looks at the rule files; changes nothing.
    /// Another instance only looks at the rule files.
    pub(super) fn find(ctx: &Ctx, host: &Host) -> RootPart {
        let own = ctx.paths.instance.is_empty();
        let udev = rules_present(host);
        let (tool, ports, mdns) = if !own {
            (None, Look::Is(Vec::new()), Look::Is(false))
        } else {
            match firewall::running(ctx, host) {
                Read::Unread(why) => {
                    log::warn!("the firewall is not looked at: {why}");
                    (None, silent(), silent())
                }
                Read::Is(None) => (None, Look::Is(Vec::new()), Look::Is(false)),
                Read::Is(Some(tool)) => (Some(tool), ports(ctx, host, tool), mdns(ctx, host, tool)),
            }
        };
        RootPart {
            own,
            tool,
            ports,
            mdns,
            udev,
            files: udev::removed_files(host).join(", "),
            rules: udev::removal_steps(host),
        }
    }

    /// The root steps of `rows` (the inventory's, [`super::items::gated`]):
    /// the rule files with a reload and a trigger (the static nodes get
    /// their distribution's owner back), the ports, mDNS, one firewalld
    /// reload, each only while its row is present and removed. No `sudo`
    /// in them. A part that was not looked at, or that an option or
    /// another instance keeps, adds no step.
    pub(super) fn steps(&self, rows: &[UninstallItem]) -> Vec<Vec<String>> {
        let removes = |key: UninstallKey| {
            rows.iter()
                .any(|r| r.key == key && r.present && r.state == UninstallState::Removed)
        };
        let mut steps = Vec::new();
        if removes(UninstallKey::Udev) {
            steps.extend(self.rules.clone());
        }
        let ports: &[String] = match &self.ports {
            Look::Is(ports) if removes(UninstallKey::Ports) => ports,
            _ => &[],
        };
        let mdns = removes(UninstallKey::Mdns);
        match self.tool {
            Some(Tool::Ufw) => {
                for port in ports {
                    steps.push(words(&["ufw", "delete", "allow", port]));
                }
                if mdns {
                    steps.push(words(&["ufw", "delete", "allow", MDNS_RULE]));
                }
            }
            Some(Tool::Firewalld) => {
                if !ports.is_empty() {
                    let mut remove = words(&["firewall-cmd", "--permanent"]);
                    remove.extend(ports.iter().map(|p| format!("--remove-port={p}")));
                    steps.push(remove);
                }
                if mdns {
                    steps.push(words(&[
                        "firewall-cmd",
                        "--permanent",
                        "--remove-service=mdns",
                    ]));
                }
                if !ports.is_empty() || mdns {
                    steps.push(words(&["firewall-cmd", "--reload"]));
                }
            }
            None => {}
        }
        steps
    }

    /// The inventory's rows: udev, ports and mDNS. Another instance keeps
    /// them for the default one; ports and mDNS are not looked at there and
    /// count as present (they may be).
    pub(super) fn items(&self) -> Vec<UninstallItem> {
        let rules = self.files.clone();
        if !self.own {
            let theirs = UninstallWhy::DefaultInstance;
            return vec![
                UDEV.kept(self.udev, theirs, rules),
                PORTS.kept(true, theirs, String::new()),
                MDNS.kept(true, theirs, MDNS_RULE.to_owned()),
            ];
        }
        let ports = match &self.ports {
            Look::Is(ports) => PORTS.removed(!ports.is_empty(), ports.join(" ")),
            Look::Unread(why, file) => PORTS.unread(*why, file.clone()),
        };
        let mdns = match &self.mdns {
            Look::Is(on) => MDNS.removed(*on, MDNS_RULE.to_owned()),
            Look::Unread(why, file) => MDNS.unread(*why, file.clone()),
        };
        vec![UDEV.removed(self.udev, rules), ports, mdns]
    }
}

/// The root part removes a rule of podstage or the modules file: this is the
/// default instance, and one of them exists. Reads the rule files only, so
/// a guard that needs it asks no firewall.
pub(super) fn removes_rules(ctx: &Ctx, host: &Host) -> bool {
    ctx.paths.instance.is_empty() && rules_present(host)
}

fn rules_present(host: &Host) -> bool {
    udev::removed_files(host)
        .iter()
        .any(|p| host.path(p).exists())
}

/// The ports of this install's fixes that are open. ufw: only what the
/// record names, as exact single-port rules when the rule list can be read
/// (`ufw delete allow` matches nothing else, and a rule the record does not
/// name is the user's own); every recorded one when it cannot; unread when
/// the record cannot be read. firewalld: every port of the sandboxes, the
/// head and the web listener that it lists; unread when it does not list
/// or the config cannot be read.
fn ports(ctx: &Ctx, host: &Host, tool: Tool) -> Look<Vec<String>> {
    match tool {
        Tool::Ufw => {
            let recorded = match record::ports(ctx) {
                Read::Is(recorded) => recorded,
                Read::Unread(_) => return record_unread(ctx),
            };
            Look::Is(match firewall::ufw_single_ports(host) {
                Some(open) => recorded.into_iter().filter(|t| open.contains(t)).collect(),
                None => recorded.into_iter().collect(),
            })
        }
        Tool::Firewalld => {
            let listed = match firewall::firewalld_ports(ctx) {
                Read::Is(listed) => listed,
                Read::Unread(why) => {
                    log::warn!("the firewall ports are not looked at: {why}");
                    return silent();
                }
            };
            let cfg = match config::load(ctx) {
                Ok(cfg) => cfg,
                Err(e) => {
                    log::warn!("the firewall ports are not looked at: {e}");
                    let file = shown(&ctx.paths.config_file());
                    return Look::Unread(UninstallWhy::FileUnreadable, file);
                }
            };
            Look::Is(
                firewall::own_ports(&cfg)
                    .into_iter()
                    .filter(|t| listed.contains(t))
                    .collect(),
            )
        }
    }
}

/// A firewall that gave no answer.
fn silent<T>() -> Look<T> {
    Look::Unread(UninstallWhy::FirewallSilent, String::new())
}

/// mDNS is let in. ufw: the record says a fix opened it, and the rule is
/// there (or the rule list cannot be read).
fn mdns(ctx: &Ctx, host: &Host, tool: Tool) -> Look<bool> {
    match tool {
        Tool::Firewalld => match firewall::firewalld_mdns(ctx) {
            Read::Is(on) => Look::Is(on),
            Read::Unread(why) => {
                log::warn!("mDNS in the firewall is not looked at: {why}");
                silent()
            }
        },
        Tool::Ufw => match record::mdns(ctx) {
            Read::Is(recorded) => Look::Is(
                recorded
                    && firewall::ufw_single_ports(host).is_none_or(|open| open.contains(MDNS_RULE)),
            ),
            Read::Unread(_) => record_unread(ctx),
        },
    }
}

/// The record cannot be read (`record::read` logs why).
fn record_unread<T>(ctx: &Ctx) -> Look<T> {
    Look::Unread(UninstallWhy::FileUnreadable, shown(&record::path(ctx)))
}
