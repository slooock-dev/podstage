//! `podstage desktop`: the application menu entry and login start.

use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use podstage_core::error::Result;
use podstage_core::ops;
use podstage_core::ops::settings::{AppPatch, SettingsPatch};
use podstage_core::run::Caller;
use podstage_core::setup::desktop;
use podstage_core::setup::{self, Install};
use podstage_proto::api::LoginStart;

use super::{Env, run as body};

/// The arguments of `desktop`: `status` without a subcommand.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Menu {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum Autostart {
    On,
    Off,
    Tray,
}

#[derive(Subcommand)]
enum Command {
    /// Show both entries.
    Status,
    /// The application menu entry; prints its state without a value.
    Menu { value: Option<Menu> },
    /// Start the tray at login; on and tray are the same.
    Autostart { value: Option<Autostart> },
    /// Point entries whose program is gone at this install.
    Refresh,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| match args.command {
        None | Some(Command::Status) => status(env),
        Some(Command::Refresh) => refresh(env),
        Some(Command::Menu { value: None }) => {
            let on = settings(env)?.menu_entry;
            println!("{}", if on { "on" } else { "off" });
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Menu { value: Some(value) }) => {
            let on = matches!(value, Menu::On);
            let app = AppPatch {
                menu_entry: Some(on),
                ..AppPatch::default()
            };
            patch(env, app)?;
            let path = desktop::menu_path(&env.ctx.paths).unwrap_or_default();
            let word = if on { "on" } else { "off" };
            println!("menu {word} ({})", path.display());
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Autostart { value: None }) => {
            println!("{}", word(settings(env)?.login_start));
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Autostart { value: Some(value) }) => {
            let mode = match value {
                Autostart::On | Autostart::Tray => LoginStart::Tray,
                Autostart::Off => LoginStart::Off,
            };
            let app = AppPatch {
                login_start: Some(mode),
                ..AppPatch::default()
            };
            patch(env, app)?;
            println!("autostart {}", word(mode));
            Ok(ExitCode::SUCCESS)
        }
    })
}

fn word(mode: LoginStart) -> &'static str {
    match mode {
        LoginStart::Off => "off",
        LoginStart::Tray => "tray",
        LoginStart::Other(_) => "unknown",
    }
}

fn settings(env: &Env) -> Result<podstage_core::ops::settings::AppSettings> {
    Ok(ops::settings::get(&env.ctx, Caller::Local)?.app)
}

fn patch(env: &Env, app: AppPatch) -> Result<()> {
    let patch = SettingsPatch {
        app,
        ..SettingsPatch::default()
    };
    ops::settings::patch(&env.ctx, Caller::Local, patch).map(drop)
}

fn status(env: &Env) -> Result<ExitCode> {
    let app = settings(env)?;
    let shown =
        |p: Option<std::path::PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
    let menu = if app.menu_entry { "on" } else { "off" };
    println!(
        "  {:10} {menu:4}  ({})",
        "menu",
        shown(desktop::menu_path(&env.ctx.paths))
    );
    println!("  {:10} {:4}", "autostart", word(app.login_start));
    Ok(ExitCode::SUCCESS)
}

fn refresh(env: &Env) -> Result<ExitCode> {
    let done = setup::refresh_entries(&env.ctx, &Install::of(&env.ctx.paths))?;
    for path in &done {
        println!("rewrote {}", path.display());
    }
    if done.is_empty() {
        println!("entries already start this install");
    }
    Ok(ExitCode::SUCCESS)
}
