//! `podstage steam`: the games of a sandbox's Steam account, installed,
//! updated and removed without a stream.
//!
//! An order is written down and then watched. While a service runs, that
//! one works on it: the command only tells how far it is, and may end.
//! Without a service the command does the work itself and ends Steam with
//! Ctrl-C; the order stays either way.

use std::process::ExitCode;
use std::time::Duration;

use clap::Subcommand;
use podstage_client::{Client, Transport};
use podstage_core::error::Result;
use podstage_core::ops::steam;
use podstage_core::ops::steam::run::{self, Worked};
use podstage_core::podman::argv::Host;
use podstage_core::session::{lifecycle, way};
use podstage_proto::Sid;
use podstage_proto::api::{
    LibraryUpdate, SteamAction, SteamGame, SteamOrder, SteamOrderRequest, SteamOrderState,
    SteamPlace, SteamRun, SteamWait, SteamWork,
};

use super::game::size;
use super::{Env, Print, run as body, sid};

/// What the question to the running service may take.
const ASK_WAIT: Duration = Duration::from_secs(2);
/// One look at the orders per this.
const LOOK: Duration = Duration::from_secs(1);
/// One look at Ctrl-C per this while the command does the work.
const CAUGHT: Duration = Duration::from_millis(100);

/// The arguments of `steam`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct Of {
    /// The sandbox whose Steam account is meant; needed when several are
    /// signed in.
    #[arg(long, value_parser = sid)]
    sandbox: Option<Sid>,
}

#[derive(Subcommand)]
enum Command {
    /// List the games the account owns.
    List {
        #[command(flatten)]
        of: Of,
        /// Only the installed ones.
        #[arg(long)]
        installed: bool,
    },
    /// Install a game; Steam runs without a window once nobody plays.
    Install {
        /// The Steam AppID, from `podstage steam list`.
        app_id: u32,
        #[command(flatten)]
        of: Of,
    },
    /// Update one installed game, or every one.
    Update {
        /// The Steam AppID; without it every game podstage installed, and
        /// those of the desktop's Steam the sandbox may update and that wait.
        app_id: Option<u32>,
        #[command(flatten)]
        of: Of,
    },
    /// Remove an installed game.
    Remove {
        /// The Steam AppID.
        app_id: u32,
        /// Remove the sandbox's Proton prefix of the game too, and the
        /// saves in it.
        #[arg(long)]
        prefix: bool,
        #[command(flatten)]
        of: Of,
    },
    /// Show the orders and what Steam does.
    Status,
    /// Take an order away; what it loaded goes too.
    Cancel {
        /// The Steam AppID.
        app_id: u32,
    },
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    let order = |action, appid, of: Of, prefix| {
        body(|| {
            let ask = SteamOrderRequest {
                action,
                appid,
                sandbox: of.sandbox,
                prefix,
            };
            ordered(env, &ask)
        })
    };
    match args.command {
        Command::List { of, installed } => body(|| list(env, of.sandbox.as_ref(), installed)),
        Command::Install { app_id, of } => order(SteamAction::Install, Some(app_id), of, false),
        Command::Update { app_id, of } => order(SteamAction::Update, app_id, of, false),
        Command::Remove { app_id, prefix, of } => {
            order(SteamAction::Remove, Some(app_id), of, prefix)
        }
        Command::Status => body(|| {
            match steam::state(&env.ctx, plays(env)) {
                Some(work) => print!("{}", status(&work)),
                None => println!("Nothing is ordered."),
            }
            Ok(ExitCode::SUCCESS)
        }),
        Command::Cancel { app_id } => body(|| {
            steam::cancel(&env.ctx, app_id)?;
            println!("The order of {app_id} is taken away.");
            Ok(ExitCode::SUCCESS)
        }),
    }
}

/// A session of this host runs or starts.
fn plays(env: &Env) -> bool {
    lifecycle::listing(&env.ctx).0.iter().any(|s| s.counts())
}

fn list(env: &Env, sandbox: Option<&Sid>, installed: bool) -> Result<ExitCode> {
    let all = steam::games(&env.ctx, sandbox)?;
    let Some(of) = &all.sandbox else {
        println!("No sandbox is signed in to Steam.");
        return Ok(ExitCode::SUCCESS);
    };
    let shown: Vec<&SteamGame> = all
        .games
        .iter()
        .filter(|g| g.installed || !installed)
        .collect();
    for game in &shown {
        println!("{}", row(game));
    }
    let free = all
        .free_bytes
        .map(|n| format!(", {} free", size(n)))
        .unwrap_or_default();
    println!("{} game(s) of sandbox '{of}'{free}", shown.len());
    if all.unnamed > 0 {
        println!(
            "{} more without a name yet: Steam tells it at its next start",
            all.unnamed
        );
    }
    if all.sandboxes.len() > 1 {
        let names: Vec<&str> = all.sandboxes.iter().map(Sid::as_str).collect();
        println!("signed in to Steam: {}", names.join(", "));
    }
    Ok(ExitCode::SUCCESS)
}

fn row(game: &SteamGame) -> String {
    let about = if game.size_estimated { "~" } else { "" };
    let bytes = game
        .size_bytes
        .map(|n| format!("{about}{}", size(n)))
        .unwrap_or_default();
    let place = match game.place {
        None => "",
        Some(SteamPlace::Desktop) => "desktop",
        Some(_) => "installed",
    };
    let update = match game.update {
        Some(LibraryUpdate::Waiting) => ", update waits",
        Some(LibraryUpdate::Running) => ", updates",
        _ => "",
    };
    format!(
        "{:>10}  {bytes:>10}  {:<23}  {}",
        game.appid,
        format!("{place}{update}"),
        game.name
    )
}

/// Writes the order down and follows it to its end.
fn ordered(env: &Env, ask: &SteamOrderRequest) -> Result<ExitCode> {
    let work = steam::order(&env.ctx, ask)?;
    let mine: Vec<u32> = match ask.appid {
        Some(appid) => vec![appid],
        None => work.orders.iter().map(|o| o.appid).collect(),
    };
    if mine.is_empty() {
        println!("Nothing to update.");
        return Ok(ExitCode::SUCCESS);
    }
    let came = match serves(env) {
        true => follow(env, &mine)?,
        false => drive(env)?,
    };
    if let Some(code) = came {
        return Ok(code);
    }
    let left = steam::state(&env.ctx, false).map_or_else(Vec::new, |w| w.orders);
    let failed: Vec<&SteamOrder> = left.iter().filter(|o| mine.contains(&o.appid)).collect();
    for order in &failed {
        eprintln!(
            "podstage: {}: {}",
            order.name,
            order.why.as_deref().unwrap_or("not done")
        );
    }
    if failed.is_empty() {
        println!("Done.");
    }
    Ok(ExitCode::from(u8::from(!failed.is_empty())))
}

fn serves(env: &Env) -> bool {
    Client::new(Transport::unix(env.ctx.paths.api_socket()))
        .with_timeout(ASK_WAIT)
        .settings_service()
        .is_ok()
}

/// Tells how far the service is until `mine` are done or failed. Ctrl-C
/// ends the command only.
fn follow(env: &Env, mine: &[u32]) -> Result<Option<ExitCode>> {
    let mut said = String::new();
    println!("The service works on it; Ctrl-C leaves it to the service.");
    while let Some(work) = steam::state(&env.ctx, plays(env)) {
        let open = |o: &&SteamOrder| mine.contains(&o.appid) && o.state != SteamOrderState::Failed;
        if !work.orders.iter().any(|o| open(&o)) {
            break;
        }
        let now = status(&work);
        if now != said {
            print!("{now}");
            said = now;
        }
        env.ctx.clock.sleep(LOOK);
    }
    Ok(None)
}

/// Does the work here, for want of a service. The first Ctrl-C ends Steam
/// the way a start does that goes first.
fn drive(env: &Env) -> Result<Option<ExitCode>> {
    let ctx = &env.ctx;
    env.interrupt.defer();
    let came = std::thread::scope(|scope| {
        let work = scope.spawn(|| run::work(ctx, &Host::this(ctx), &Print));
        while !work.is_finished() {
            if env.interrupt.caught().is_some() {
                println!("Steam ends; the order stays.");
                drop(way::first(ctx, &Print)?);
                break;
            }
            ctx.clock.sleep(CAUGHT);
        }
        work.join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })?;
    if let Some(signal) = env.interrupt.caught() {
        let status = u8::try_from(128 + signal).unwrap_or(1);
        return Ok(Some(ExitCode::from(status)));
    }
    Ok(match came {
        Worked::Done => None,
        Worked::Waits(why) => {
            eprintln!(
                "podstage: the order waits: {}. The service goes on with it, or this command \
                 once more.",
                waits(why)
            );
            Some(ExitCode::FAILURE)
        }
        Worked::Elsewhere => {
            println!("Another podstage command works on the orders.");
            Some(ExitCode::SUCCESS)
        }
    })
}

/// The orders, one per line, and why nothing works on the open ones.
fn status(work: &SteamWork) -> String {
    let mut lines: Vec<String> = work.orders.iter().map(line).collect();
    lines.extend(match (work.run, work.waits) {
        (SteamRun::Starting, _) => Some("Steam starts".to_owned()),
        (SteamRun::Running, _) => Some("Steam works on it".to_owned()),
        (SteamRun::Ending, _) => Some("Steam ends".to_owned()),
        (_, Some(why)) => Some(format!("waits: {}", waits(why))),
        _ => None,
    });
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn line(order: &SteamOrder) -> String {
    let state = match (order.state, order.done_bytes, order.total_bytes) {
        (SteamOrderState::Failed, ..) => {
            format!("failed: {}", order.why.as_deref().unwrap_or("no reason"))
        }
        (SteamOrderState::Running, Some(done), Some(total)) => {
            format!("{} of {}", size(done), size(total))
        }
        (state, ..) => state.as_str().to_owned(),
    };
    format!(
        "{:>10}  {:<7}  {}: {state}",
        order.appid,
        order.action.as_str(),
        order.name
    )
}

fn waits(why: SteamWait) -> &'static str {
    match why {
        SteamWait::Session => "a session runs",
        SteamWait::DesktopSteam => "Steam is open on the desktop",
        SteamWait::SandboxSteam => "the sandbox's Steam is open on the desktop",
        SteamWait::Soon | SteamWait::Other(_) => "Steam starts in a moment",
    }
}
