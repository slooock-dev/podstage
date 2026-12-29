//! `podstage doctor`.

use std::process::ExitCode;

use podstage_core::ops;
use podstage_core::run::Caller;
use podstage_proto::api::{CheckStatus, DoctorCheck};

use super::{Env, Quiet, colour};

/// The arguments of `doctor`: none.
#[derive(clap::Args)]
pub struct Args {}

pub fn run(env: &Env, _args: Args) -> ExitCode {
    let report = ops::setup::doctor(&env.ctx, Caller::Local, &Quiet);
    render(&report.checks, "podstage doctor");
    old_config_note(env);
    let count = |status| report.checks.iter().filter(|c| c.status == status).count();
    let (fails, warns) = (count(CheckStatus::Fail), count(CheckStatus::Warn));
    println!();
    if fails > 0 {
        let text = format!("{fails} blocking issue(s); streaming will not work until fixed.");
        println!("{}", colour(&text, "31"));
        println!("Guided fixes: podstage setup");
        return ExitCode::FAILURE;
    }
    if warns > 0 {
        let text = format!("Ready with {warns} warning(s) to verify during bring-up.");
        println!("{}", colour(&text, "33"));
        println!("Guided fixes: podstage setup");
    } else {
        println!("{}", colour("All checks passed.", "32"));
    }
    ExitCode::SUCCESS
}

/// Printed while the config of an older version exists and its hint was not
/// dismissed (the web UI dismisses it).
pub fn old_config_note(env: &Env) {
    match ops::settings::hint(&env.ctx, Caller::Local) {
        Ok(true) => println!("\n{}", colour(OLD_CONFIG_NOTE, "33")),
        Ok(false) => {}
        Err(e) => log::warn!("the hint on an old config cannot be read: {e}"),
    }
}

const OLD_CONFIG_NOTE: &str = "An older version's config.toml exists. This version starts with \
empty settings:\ncreate each sandbox again (its folder is taken over) and add the games again.\n\
Migration guide: \
https://github.com/slooock-dev/podstage/blob/main/docs/migrating-with-an-agent.md";

/// The checks under `title`, one line each.
pub fn render(checks: &[DoctorCheck], title: &str) {
    println!("{}", colour(title, "1"));
    let width = checks.iter().map(|c| c.name.len()).max().unwrap_or(0);
    for c in checks {
        let (glyph, code) = match c.status {
            CheckStatus::Ok => ("\u{2714}", "32"),
            CheckStatus::Warn => ("\u{25b2}", "33"),
            CheckStatus::Fail => ("\u{2716}", "31"),
            CheckStatus::Info | CheckStatus::Other(_) => ("\u{25cb}", "90"),
        };
        println!(
            "  {} {} {:width$}  {}",
            colour(glyph, code),
            colour(&format!("{:4}", c.status.as_str()), code),
            c.name,
            c.detail
        );
    }
}
