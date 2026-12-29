//! `podstage experimental`: list or toggle the experimental features.

use std::collections::BTreeMap;
use std::process::ExitCode;

use clap::Subcommand;
use podstage_core::config::EXPERIMENTAL;
use podstage_core::ops;
use podstage_core::ops::settings::SettingsPatch;
use podstage_core::run::Caller;

use super::{Env, run as body};

/// The arguments of `experimental`: `list` without a subcommand.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Show every feature and whether it is on.
    List,
    /// Turn a feature on.
    Enable { feature: String },
    /// Turn a feature off.
    Disable { feature: String },
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        let (feature, on) = match args.command {
            None | Some(Command::List) => {
                let settings = ops::settings::get(&env.ctx, Caller::Local)?;
                for e in EXPERIMENTAL {
                    let state = match settings.experimental.get(e.key) {
                        Some(true) => "enabled ",
                        _ => "disabled",
                    };
                    println!("  {:20} {state}  ({})", e.key, e.env);
                }
                return Ok(ExitCode::SUCCESS);
            }
            Some(Command::Enable { feature }) => (feature, true),
            Some(Command::Disable { feature }) => (feature, false),
        };
        let patch = SettingsPatch {
            experimental: BTreeMap::from([(feature.clone(), on)]),
            ..SettingsPatch::default()
        };
        ops::settings::patch(&env.ctx, Caller::Local, patch)?;
        let what = if on { "enabled" } else { "disabled" };
        println!("{feature} {what} (applies at the next session start)");
        Ok(ExitCode::SUCCESS)
    })
}
