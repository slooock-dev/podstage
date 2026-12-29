//! `podstage uninstall`. It never elevates: the root steps are printed to
//! be run by hand. The service hands off to `uninstall --yes [--sandboxes
//! --sandbox-ids=a,b] [--shared]`.

use std::process::ExitCode;

use podstage_core::config;
use podstage_core::doctor::Host;
use podstage_core::error::Result;
use podstage_core::setup::shell;
use podstage_core::setup::uninstall::{self, why_text};
use podstage_proto::Sid;
use podstage_proto::api::{SidList, UninstallItem, UninstallRequest, UninstallState, UninstallWhy};

use super::{Env, Print, ask, colour, run as body, usage};

/// The arguments of `uninstall`.
#[derive(clap::Args)]
pub struct Args {
    /// Only show what would be removed.
    #[arg(long)]
    dry_run: bool,
    /// Skip the confirmation.
    #[arg(long)]
    yes: bool,
    /// Also remove the sandboxes with their data (Steam logins, saves).
    #[arg(long)]
    sandboxes: bool,
    /// Also remove the shared pieces (mDNS firewall service).
    #[arg(long)]
    shared: bool,
    /// The sandboxes to remove, `a,b`; all configured ones without it.
    #[arg(long, requires = "sandboxes", value_name = "IDS")]
    sandbox_ids: Option<String>,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    let ids = match args.sandbox_ids.as_deref().map(parse_ids).transpose() {
        Ok(ids) => ids,
        Err(e) => return usage(&format!("--sandbox-ids: {e}")),
    };
    body(|| uninstall_now(env, &args, ids))
}

fn parse_ids(text: &str) -> std::result::Result<Vec<Sid>, String> {
    text.split(',')
        .filter(|s| !s.is_empty())
        .map(|s| Sid::parse(s).map_err(|e| e.to_string()))
        .collect()
}

fn uninstall_now(env: &Env, args: &Args, ids: Option<Vec<Sid>>) -> Result<ExitCode> {
    // Without ids the person confirms the configured ones, listed below.
    let ids = match ids {
        Some(ids) => Some(ids),
        None if args.sandboxes => Some(
            config::load(&env.ctx)?
                .sandboxes
                .iter()
                .map(|s| s.name.clone())
                .collect(),
        ),
        None => None,
    };
    let names = ids
        .as_deref()
        .map(|ids| ids.iter().map(Sid::as_str).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    let req = UninstallRequest {
        sandboxes: args.sandboxes,
        shared: args.shared,
        sandbox_ids: ids.map(SidList),
    };
    let found = uninstall::inventory(&env.ctx, &Host::system(), &req)?;
    println!("podstage uninstall: detected parts");
    for item in &found.to_api().items {
        println!("{}", row(item));
    }
    if args.dry_run {
        print_root(&shell::sudo(&found.root_steps()));
        println!("\nDry run: nothing removed.");
        return Ok(ExitCode::SUCCESS);
    }
    if !args.yes {
        let mut question = "Remove the parts above".to_owned();
        if !names.is_empty() {
            question.push_str(&format!(
                " INCLUDING the sandboxes {names} (Steam logins, saves)"
            ));
        }
        if !ask(&format!("{question}? Type 'yes': ")).eq_ignore_ascii_case("yes") {
            println!("Aborted.");
            return Ok(ExitCode::FAILURE);
        }
    }
    let done = uninstall::run(&env.ctx, &Host::system(), &req, &Print)?;
    for item in &done.removed {
        println!("  {}: removed", item.label);
    }
    for item in &done.left {
        println!("  {}: {}", item.label, why(item));
    }
    for id in &done.gone {
        println!("  sandbox {id}: already gone");
    }
    print_root(&done.root);
    if done.left.iter().any(leftover) {
        return Ok(ExitCode::FAILURE);
    }
    let text = if done.root.is_empty() {
        "\npodstage removed."
    } else {
        "\nUser-level removal complete."
    };
    println!("{}", colour(text, "32"));
    Ok(ExitCode::SUCCESS)
}

fn print_root(commands: &[String]) {
    if !commands.is_empty() {
        println!("\nRoot steps (run these to finish):");
        for command in commands {
            println!("  {command}");
        }
    }
}

fn why(item: &UninstallItem) -> String {
    match item.why {
        Some(why) => format!("kept: {}", why_text(why)),
        None => "kept".to_owned(),
    }
}

/// A part the request meant to remove and could not tell or remove.
fn leftover(item: &UninstallItem) -> bool {
    matches!(
        item.why,
        Some(
            UninstallWhy::Failed
                | UninstallWhy::NoAnswer
                | UninstallWhy::FileUnreadable
                | UninstallWhy::FirewallSilent
                | UninstallWhy::Unjudged
        )
    )
}

fn row(item: &UninstallItem) -> String {
    let mark = if item.present {
        colour("\u{2022}", "33")
    } else {
        "-".to_owned()
    };
    let mut line = format!("  {mark} {:22}", item.label);
    if item.present {
        if !item.detail.is_empty() {
            line.push_str(&format!("  {}", item.detail));
        }
        if item.state != UninstallState::Removed {
            line.push_str(&format!("  [{}]", why(item)));
        }
    }
    line.trim_end().to_owned()
}
