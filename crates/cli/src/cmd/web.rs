//! `podstage web`: LAN access, the signed-in devices and the client package.

use std::net::Ipv4Addr;
use std::process::ExitCode;
use std::time::Duration;

use clap::Subcommand;
use podstage_client::{Client, Transport};
use podstage_core::auth::rights::Sandboxes;
use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::ops;
use podstage_core::ops::devices::Ask;
use podstage_core::ops::settings::{SettingsPatch, WebPatch};
use podstage_core::run::{Caller, Cmd, Outcome};
use podstage_core::setup::{clientpkg, unit};
use podstage_proto::api::DeviceRight;
use podstage_service::guards::{host_name, lan_addresses};

use super::device::{Gets, sandboxes};
use super::{Env, run as body, stamp, take_over, usage};

const SYSTEMCTL_WAIT: Duration = Duration::from_secs(10);
/// What the question to the running service may take.
const ASK_WAIT: Duration = Duration::from_secs(2);

/// The arguments of `web`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

/// What a new device may do: play in the sandboxes it gets, or manage as
/// well, which opens every sandbox.
#[derive(clap::Args)]
struct May {
    /// Let the device manage podstage as well; it opens every sandbox.
    #[arg(long, conflicts_with = "sandbox")]
    manage: bool,
    #[command(flatten)]
    gets: Gets,
}

impl May {
    /// The request, or the text of its refusal ([`Gets::chosen`]).
    fn ask(self, env: &Env) -> Result<std::result::Result<Ask, String>> {
        let (right, sandboxes) = if self.manage {
            (DeviceRight::Manage, Ok(Sandboxes::All))
        } else {
            (DeviceRight::Play, self.gets.chosen(env)?)
        };
        Ok(sandboxes.map(|sandboxes| Ask {
            right: Some(right),
            sandboxes: Some(sandboxes),
        }))
    }
}

/// `ask` in words.
fn granted(ask: &Ask) -> String {
    let right = ask.right.unwrap_or(DeviceRight::Play);
    let opens = ask.sandboxes.as_ref().map(sandboxes);
    format!("{}; it opens: {}", may(right), opens.unwrap_or_default())
}

#[derive(Subcommand)]
enum Command {
    /// Turn LAN access on (no root).
    Enable,
    /// Turn LAN access off.
    Disable,
    /// Show whether LAN access is on and where.
    Status,
    /// Create a one-time code for a new device; it may play.
    Invite {
        #[command(flatten)]
        may: May,
    },
    /// List the signed-in devices.
    Devices,
    /// Sign a device out for good.
    Revoke {
        /// Id or name from `podstage web devices`.
        device: String,
    },
    /// List devices asking for access without a code.
    Requests,
    /// Let a device that asks in; it may play.
    Allow {
        id: String,
        #[command(flatten)]
        may: May,
    },
    /// Turn a device that asks away.
    Deny { id: String },
    /// Take the signed-in devices of another podstage over, once someone
    /// there allowed it. Without an address it searches the network. Lists the
    /// devices and asks before it takes them.
    TakeOver {
        /// Name or address of the other PC, with its port unless it is 47800.
        address: Option<String>,
        /// Take them without the question; needs the address.
        #[arg(long)]
        yes: bool,
        /// Let those that manage the other PC manage this one too; without it
        /// they only play here.
        #[arg(long)]
        manage: bool,
        #[command(flatten)]
        gets: Gets,
    },
    /// Download this version's release AppImage for the clients and verify
    /// it.
    FetchClient,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        match args.command {
            Command::Enable => lan(env, true)?,
            Command::Disable => lan(env, false)?,
            Command::Status => status(env)?,
            Command::Invite { may } => match may.ask(env)? {
                Ok(ask) => invite(env, ask)?,
                Err(text) => return Ok(usage(&text)),
            },
            Command::Devices => devices(env)?,
            Command::Revoke { device } => {
                ops::devices::revoke(&env.ctx, Caller::Local, &device)?;
                println!("Revoked {device}.");
            }
            Command::Requests => requests(env)?,
            Command::Allow { id, may } if hands_over(env, &id)? => {
                if may.manage || may.gets != Gets::default() {
                    return Ok(usage(
                        "another podstage gets the list of the devices and no right here",
                    ));
                }
                ops::handover::hand_over(&env.ctx, &Caller::Local, &id)?;
                println!("Allowed {id}: it gets the names of the devices and what each may do.");
            }
            Command::Allow { id, may } => match may.ask(env)? {
                Ok(ask) => {
                    let told = granted(&ask);
                    ops::devices::allow(&env.ctx, Caller::Local, &id, ask)?;
                    println!("Allowed {id}: {told}.");
                }
                Err(text) => return Ok(usage(&text)),
            },
            Command::Deny { id } => {
                ops::devices::deny(&env.ctx, Caller::Local, &id)?;
                println!("Denied {id}.");
            }
            Command::TakeOver {
                address,
                yes,
                manage,
                gets,
            } => return take_over::run(env, address, yes, manage, gets),
            Command::FetchClient => {
                let file = clientpkg::fetch(&env.ctx, env!("CARGO_PKG_VERSION"))?;
                println!("Client package: {}", file.display());
            }
        }
        Ok(ExitCode::SUCCESS)
    })
}

/// LAN access and the port as the running service serves them, which
/// `serve --bind` and `--port` set over the config; the config's when no
/// service answers.
fn served(env: &Env) -> Result<(bool, u16)> {
    let client = Client::new(Transport::unix(env.ctx.paths.api_socket())).with_timeout(ASK_WAIT);
    if let Ok(status) = client.settings_service() {
        return Ok((status.lan, status.port));
    }
    let web = config::load(&env.ctx)?.web;
    Ok((web.lan == Some(true), web.port))
}

/// Where the web service is reached.
fn urls(env: &Env, lan: bool, port: u16) -> Vec<String> {
    let (ip, addresses) = if lan {
        (Ipv4Addr::UNSPECIFIED, lan_addresses(&env.ctx))
    } else {
        (Ipv4Addr::LOCALHOST, Vec::new())
    };
    ops::devices::base_urls(ip.into(), &addresses, &host_name(), port)
}

fn lan(env: &Env, on: bool) -> Result<()> {
    let patch = SettingsPatch {
        web: WebPatch {
            lan: Some(on),
            ..WebPatch::default()
        },
        ..SettingsPatch::default()
    };
    ops::settings::patch(&env.ctx, Caller::Local, patch)?;
    if on {
        println!("Web service enabled ({}).", env.ctx.paths.unit_name());
        // LAN access was just written; the service follows it a moment
        // later, so only its port is asked.
        for url in urls(env, true, served(env)?.1) {
            println!("  {url}");
        }
        println!("Add a device: podstage web invite");
    } else {
        println!("Web service disabled.");
    }
    Ok(())
}

/// What `systemctl --user <verb> <unit>` says: `yes`, `no`, or `unknown`
/// when it did not answer.
fn asks(env: &Env, verb: &str) -> &'static str {
    let cmd = Cmd::new("systemctl")
        .args(["--user", verb, &env.ctx.paths.unit_name()])
        .timeout(SYSTEMCTL_WAIT);
    match env.ctx.run.run(&cmd) {
        Outcome::Ran { status: 0, .. } => "yes",
        Outcome::Ran { .. } => "no",
        Outcome::NoAnswer | Outcome::NotFound => "unknown",
    }
}

fn status(env: &Env) -> Result<()> {
    let web = config::load(&env.ctx)?.web;
    let decided = match web.lan {
        Some(true) => "on",
        Some(false) => "off",
        None => "not decided",
    };
    let installed = unit::read(&env.ctx.paths)?.is_some();
    println!("Web service: {decided}");
    if installed {
        println!(
            "  unit:   {} (enabled: {}, running: {})",
            env.ctx.paths.unit_name(),
            asks(env, "is-enabled"),
            asks(env, "is-active")
        );
    } else {
        println!("  unit:   {} (not installed)", env.ctx.paths.unit_name());
    }
    let (lan, port) = served(env)?;
    let bind = if lan { "lan" } else { "127.0.0.1" };
    println!("  listen: {bind} port {port}");
    for url in urls(env, lan, port) {
        println!("  url:    {url}");
    }
    Ok(())
}

/// What a device may do, for a line of output.
pub fn may(right: DeviceRight) -> &'static str {
    if right.manages() {
        "may play and manage"
    } else {
        "may play"
    }
}

fn invite(env: &Env, ask: Ask) -> Result<()> {
    let told = granted(&ask);
    let invite = ops::devices::invite(&env.ctx, Caller::Local, false, ask)?;
    let code = invite.code.as_str();
    let now = env.ctx.clock.now();
    let left = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| invite.expires.saturating_sub(d.as_secs()));
    println!(
        "Invite code: {code} (valid {} minutes, single use)",
        left.div_ceil(60)
    );
    println!("The new device {told}.");
    let (lan, port) = served(env)?;
    if lan {
        println!("Open on the new device:");
    } else {
        println!("LAN access is off: no other device reaches the service.");
        println!("Turn it on with: podstage web enable");
        println!("Open on this machine:");
    }
    for url in urls(env, lan, port) {
        println!("  {url}/i/{code}");
    }
    Ok(())
}

fn devices(env: &Env) -> Result<()> {
    let list = ops::devices::list(&env.ctx, Caller::Local)?;
    if list.devices.is_empty() {
        println!("No devices signed in.");
    }
    for d in list.devices {
        println!(
            "  {}  {}  {:6}  {}",
            d.id,
            stamp(d.created),
            d.right.as_str(),
            d.name
        );
    }
    Ok(())
}

/// Whether request `id` is another podstage's.
fn hands_over(env: &Env, id: &str) -> Result<bool> {
    let list = ops::devices::requests(&env.ctx, Caller::Local)?;
    Ok(list.requests.iter().any(|r| r.id == id && r.handover))
}

fn requests(env: &Env) -> Result<()> {
    let list = ops::devices::requests(&env.ctx, Caller::Local)?;
    if list.requests.is_empty() {
        println!("No device is asking for access.");
        return Ok(());
    }
    for r in list.requests {
        println!(
            "  {}  {}  {}  check {}  {}",
            r.id,
            stamp(r.created),
            r.address,
            r.check,
            r.name
        );
        if r.handover {
            println!(
                "    another podstage: it gets the names of the devices here and what each may \
                 do, and they sign in there by themselves"
            );
        }
    }
    println!("Compare the check number with the device, then: podstage web allow <id>");
    Ok(())
}
