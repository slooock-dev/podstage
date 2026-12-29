//! `podstage web`: LAN access, the signed-in devices and the client package.

use std::net::Ipv4Addr;
use std::process::ExitCode;
use std::time::Duration;

use clap::Subcommand;
use podstage_client::{Client, Transport};
use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::ops;
use podstage_core::ops::settings::{SettingsPatch, WebPatch};
use podstage_core::run::{Caller, Cmd, Outcome};
use podstage_core::setup::{clientpkg, unit};
use podstage_service::guards::{host_name, lan_addresses};

use super::{Env, run as body, stamp};

const SYSTEMCTL_WAIT: Duration = Duration::from_secs(10);
/// What the question to the running service may take.
const ASK_WAIT: Duration = Duration::from_secs(2);

/// The arguments of `web`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Turn LAN access on (no root).
    Enable,
    /// Turn LAN access off.
    Disable,
    /// Show whether LAN access is on and where.
    Status,
    /// Create a one-time code for a new device.
    Invite,
    /// List the signed-in devices.
    Devices,
    /// Sign a device out for good.
    Revoke {
        /// Id or name from `podstage web devices`.
        device: String,
    },
    /// List devices asking for access without a code.
    Requests,
    /// Let a device that asks in.
    Allow { id: String },
    /// Turn a device that asks away.
    Deny { id: String },
    /// Download this version's release AppImage for the clients and verify
    /// its checksum.
    FetchClient,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        match args.command {
            Command::Enable => lan(env, true)?,
            Command::Disable => lan(env, false)?,
            Command::Status => status(env)?,
            Command::Invite => invite(env)?,
            Command::Devices => devices(env)?,
            Command::Revoke { device } => {
                ops::devices::revoke(&env.ctx, Caller::Local, &device)?;
                println!("Revoked {device}.");
            }
            Command::Requests => requests(env)?,
            Command::Allow { id } => {
                ops::devices::allow(&env.ctx, Caller::Local, &id)?;
                println!("Allowed {id}.");
            }
            Command::Deny { id } => {
                ops::devices::deny(&env.ctx, Caller::Local, &id)?;
                println!("Denied {id}.");
            }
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

fn invite(env: &Env) -> Result<()> {
    let invite = ops::devices::invite(&env.ctx, Caller::Local, false)?;
    let code = invite.code.as_str();
    let now = env.ctx.clock.now();
    let left = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| invite.expires.saturating_sub(d.as_secs()));
    println!(
        "Invite code: {code} (valid {} minutes, single use)",
        left.div_ceil(60)
    );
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
        println!("  {}  {}  {}", d.id, stamp(d.created), d.name);
    }
    Ok(())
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
    }
    println!("Compare the check number with the device, then: podstage web allow <id>");
    Ok(())
}
