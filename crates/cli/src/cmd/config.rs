//! `podstage config`: print or set one setting of this host.

use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use podstage_core::ops;
use podstage_core::ops::settings::{HostPatch, SettingsPatch};
use podstage_core::run::Caller;
use podstage_core::steam::shared::Place;

use super::{Env, run as body};

/// The arguments of `config`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    key: Key,
}

#[derive(Clone, Copy, ValueEnum)]
enum Switch {
    On,
    Off,
}

/// Without a value the setting is printed.
#[derive(Subcommand)]
enum Key {
    /// Mouse and keyboard of clients reach the session (on by default);
    /// off, a session started afterwards drops them.
    MouseKeyboard { value: Option<Switch> },
    /// Frame figures of the running game.
    PerfMetrics { value: Option<Switch> },
    /// Sessions find each other for LAN games (on by default); counts from
    /// the second sandbox on.
    SessionLan { value: Option<Switch> },
    /// Sessions that may run at once.
    MaxSessions { value: Option<u32> },
    /// Two sessions may run Steam logged into the same account.
    SameAccount { value: Option<Switch> },
    /// The name clients list this host by; "" takes the machine's.
    HostName { value: Option<String> },
    /// The folder games from Steam are installed in for every sandbox, made
    /// if it is not there; "" goes back to podstage's own folder on a host
    /// without a desktop Steam, to the sandbox's with one.
    SteamLibrary { value: Option<String> },
}

/// Where an install goes, as one line.
fn place(place: &Place) -> String {
    match place {
        Place::Shared(folder) => folder.display().to_string(),
        Place::Home => "none, games go into the sandbox they are installed from".to_owned(),
    }
}

fn word(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        let mut host = HostPatch::default();
        let on = |s: Switch| matches!(s, Switch::On);
        let (key, set) = match args.key {
            Key::MouseKeyboard { value } => {
                host.mouse_keyboard = value.map(on);
                (
                    "mouse-keyboard",
                    host.mouse_keyboard.map(|v| word(v).to_owned()),
                )
            }
            Key::PerfMetrics { value } => {
                host.perf_metrics = value.map(on);
                (
                    "perf-metrics",
                    host.perf_metrics.map(|v| word(v).to_owned()),
                )
            }
            Key::SessionLan { value } => {
                host.session_lan = value.map(on);
                ("session-lan", host.session_lan.map(|v| word(v).to_owned()))
            }
            Key::MaxSessions { value } => {
                host.max_sessions = value;
                ("max-sessions", value.map(|v| v.to_string()))
            }
            Key::SameAccount { value } => {
                host.same_account = value.map(on);
                (
                    "same-account",
                    host.same_account.map(|v| word(v).to_owned()),
                )
            }
            Key::HostName { value } => {
                host.name = value.clone();
                ("host-name", value)
            }
            Key::SteamLibrary { value: None } => {
                println!("{}", place(&ops::settings::steam_library(&env.ctx)?));
                return Ok(ExitCode::SUCCESS);
            }
            Key::SteamLibrary { value: Some(dir) } => {
                let now = ops::settings::set_steam_library(&env.ctx, Caller::Local, &dir)?;
                println!(
                    "steam-library {} (applies at the next session start)",
                    place(&now)
                );
                return Ok(ExitCode::SUCCESS);
            }
        };
        let Some(value) = set else {
            let settings = ops::settings::get(&env.ctx, Caller::Local)?;
            let now = settings.host;
            println!(
                "{}",
                match key {
                    "mouse-keyboard" => word(now.mouse_keyboard).to_owned(),
                    "perf-metrics" => word(now.perf_metrics).to_owned(),
                    "session-lan" => word(now.session_lan).to_owned(),
                    "max-sessions" => now.max_sessions.to_string(),
                    "same-account" => word(now.same_account).to_owned(),
                    _ => settings.host_name,
                }
            );
            return Ok(ExitCode::SUCCESS);
        };
        let patch = SettingsPatch {
            host,
            ..SettingsPatch::default()
        };
        let settings = ops::settings::patch(&env.ctx, Caller::Local, patch)?;
        let value = if key == "host-name" {
            settings.host_name
        } else {
            value
        };
        println!("{key} {value} (applies at the next session start)");
        Ok(ExitCode::SUCCESS)
    })
}
