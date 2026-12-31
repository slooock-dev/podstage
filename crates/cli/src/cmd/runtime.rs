//! `podstage runtime`: the session image and the container directly.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use podstage_core::error::{Error, Result};
use podstage_core::ops;
use podstage_core::podman::argv::Mode;
use podstage_core::podman::image::{self, HostBuild};
use podstage_core::run::Caller;
use podstage_core::session::SessionInfo;
use podstage_core::session::lifecycle::{self, RuntimeStart};
use podstage_proto::api::StopRequest;
use podstage_proto::{Code, Sid};

use super::{Env, INCOMPLETE, Print, Sessions, blocked, run as body, sessions, sid, usage};

/// The arguments of `runtime`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start a container for a HOME outside the sandboxes, without a
    /// stream.
    Start {
        /// The host folder holding the isolated Steam HOME.
        #[arg(long)]
        home: PathBuf,
        /// healthcheck runs the checks and ends; shell is a shell in the
        /// container.
        #[arg(long)]
        mode: RuntimeMode,
        /// A variable for the container, `K=V`; repeatable.
        #[arg(long = "env", value_name = "K=V", value_parser = pair)]
        env: Vec<(String, String)>,
    },
    /// Build the session image.
    Build,
    /// Write what `build` hands podman into an empty folder, for
    /// tools/build_appimage.sh: prints the source hash, then `prebuilt` or
    /// `source` as the way `build` would take.
    #[command(hide = true)]
    Recipe { dir: PathBuf },
    /// Remove images left over from earlier builds.
    PruneImages,
    /// Stop a session: NAME, --all, or the only one that runs.
    Stop {
        #[arg(value_parser = stop_name, conflicts_with = "all")]
        name: Option<Sid>,
        /// Every session.
        #[arg(long)]
        all: bool,
    },
    /// Show the sessions that run.
    Status,
}

#[derive(Clone, Copy, ValueEnum)]
enum RuntimeMode {
    Healthcheck,
    Shell,
}

fn pair(text: &str) -> std::result::Result<(String, String), String> {
    match text.split_once('=') {
        Some((key, value)) if !key.is_empty() => Ok((key.to_owned(), value.to_owned())),
        _ => Err("expected K=V".to_owned()),
    }
}

/// A sandbox, or `_runtime` for the session of `runtime start`.
fn stop_name(text: &str) -> std::result::Result<Sid, String> {
    if text == Sid::RUNTIME.as_str() {
        Ok(Sid::RUNTIME)
    } else {
        sid(text)
    }
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    match args.command {
        Command::Start {
            home,
            mode,
            env: vars,
        } => start(env, home, mode, vars),
        Command::Build => body(|| {
            let built = ops::setup::build_image(&env.ctx, Caller::Local, &Print)?;
            println!("{} ({})", built.message, built.image);
            Ok(ExitCode::SUCCESS)
        }),
        Command::Recipe { dir } => body(|| {
            let (hash, host) = image::write_recipe(&env.ctx, &dir)?;
            println!("{hash}\n{}", host.stage());
            if let HostBuild::Source(why) = host {
                eprintln!("{why}");
            }
            Ok(ExitCode::SUCCESS)
        }),
        Command::PruneImages => body(|| prune(env)),
        Command::Stop { name, all } => body(|| stop(env, name, all)),
        Command::Status => body(|| status(env)),
    }
}

fn start(env: &Env, home: PathBuf, mode: RuntimeMode, vars: Vec<(String, String)>) -> ExitCode {
    let run = || -> Result<ExitCode> {
        let home = std::path::absolute(&home).map_err(|e| Error::io("resolve", &home, &e))?;
        let mode = match mode {
            RuntimeMode::Healthcheck => Mode::Healthcheck,
            RuntimeMode::Shell => Mode::Shell,
        };
        let start = RuntimeStart {
            home,
            mode,
            env: vars.into_iter().collect::<BTreeMap<_, _>>(),
        };
        let ran = lifecycle::runtime(&env.ctx, Caller::Local, &start, &Print)?;
        let (text, code) = ended(mode, ran.exit);
        println!("{text}");
        Ok(code)
    };
    run().unwrap_or_else(|e| blocked(&e))
}

/// What a run that ended says, and its exit status.
fn ended(mode: Mode, exit: Option<i32>) -> (String, ExitCode) {
    let ok = exit == Some(0);
    let what = match mode {
        Mode::Healthcheck => "healthcheck",
        _ => "shell",
    };
    let status = exit.map_or_else(|| "no status".to_owned(), |n| format!("exit {n}"));
    let text = match (mode, ok) {
        (Mode::Healthcheck, true) => "healthcheck passed".to_owned(),
        (Mode::Healthcheck, false) => format!("healthcheck failed ({status})"),
        (_, true) => format!("{what} ended"),
        (_, false) => format!("{what} ended ({status})"),
    };
    let code = if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    (text, code)
}

fn prune(env: &Env) -> Result<ExitCode> {
    let pruned = ops::setup::prune_images(&env.ctx, Caller::Local)?;
    if pruned.count == 0 {
        println!("No superseded podstage images.");
    } else {
        println!(
            "Removed {} superseded podstage image(s), {:.1} GB.",
            pruned.count,
            pruned.freed as f64 / 1e9
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// [`stop_one`] for a name the person gave: the stop gate first, which
/// refuses a name that is no session before its lock file is made.
pub fn stop_named(env: &Env, sid: Sid) -> Result<()> {
    let req = StopRequest {
        sandbox: sid,
        since: None,
    };
    ops::play::stop_gate(&env.ctx, &Caller::Local, &req)?;
    stop_one(env, req.sandbox)
}

/// Stops the session of `sid` and says what happened.
pub fn stop_one(env: &Env, sid: Sid) -> Result<()> {
    let req = StopRequest {
        sandbox: sid,
        since: None,
    };
    let done = ops::play::stop(&env.ctx, Caller::Local, req)?;
    let what = if done.stopped {
        "stopped"
    } else {
        "was not running"
    };
    println!("Session '{}' {what}.", done.sandbox);
    Ok(())
}

fn stop(env: &Env, name: Option<Sid>, all: bool) -> Result<ExitCode> {
    if let Some(sid) = name {
        stop_named(env, sid)?;
        return Ok(ExitCode::SUCCESS);
    }
    if all {
        let stopped = lifecycle::stop_all(&env.ctx)?;
        if stopped.is_empty() {
            if sessions(&env.ctx)?.foreign {
                println!("{FOREIGN}");
            } else {
                println!("No session runs.");
            }
        }
        for sid in stopped {
            println!("Session '{sid}' stopped.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let Sessions {
        listed,
        foreign,
        silent,
    } = sessions(&env.ctx)?;
    // "The only session" cannot be told from a partial list.
    if let Some(why) = silent {
        return Err(Error::new(Code::NoAnswer, why));
    }
    match listed.as_slice() {
        [] if foreign => Err(Error::new(
            Code::OtherSession,
            "a session of another podstage version runs; stop it there",
        )),
        [] => {
            println!("was not running");
            Ok(ExitCode::SUCCESS)
        }
        [one] => {
            stop_one(env, one.sid.clone())?;
            Ok(ExitCode::SUCCESS)
        }
        many => {
            let names: Vec<&str> = many.iter().map(|s| s.sid.as_str()).collect();
            Ok(usage(&format!(
                "several sessions run ({}): name one or pass --all",
                names.join(", ")
            )))
        }
    }
}

fn status(env: &Env) -> Result<ExitCode> {
    let Sessions {
        listed,
        foreign,
        silent,
    } = sessions(&env.ctx)?;
    if listed.is_empty() && !foreign {
        println!("stopped");
    }
    for s in &listed {
        println!(
            "{}  ({})  sandbox={}",
            state_of(s),
            s.container
                .clone()
                .unwrap_or_else(|| env.ctx.paths.container_name(&s.sid)),
            s.sid
        );
    }
    if foreign {
        println!("{FOREIGN}");
    }
    if silent.is_some() {
        println!("{INCOMPLETE}");
    }
    Ok(ExitCode::SUCCESS)
}

/// The line of a session of another version.
const FOREIGN: &str = "running  (a session of another podstage version)";

/// The word for a session's state.
pub fn state_of(s: &SessionInfo) -> &'static str {
    use podstage_core::podman::calls::Inspect;
    match s.running {
        Inspect::Running => "running",
        Inspect::NoAnswer => "no_answer",
        _ => "reserved",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_testkit::covers;

    #[test]
    fn test_an_ended_run_says_how() {
        covers!("F-CLI-04");
        assert_eq!(ended(Mode::Healthcheck, Some(0)).0, "healthcheck passed");
        assert_eq!(
            ended(Mode::Healthcheck, Some(2)).0,
            "healthcheck failed (exit 2)"
        );
        assert_eq!(ended(Mode::Shell, Some(0)).0, "shell ended");
        assert_eq!(ended(Mode::Shell, None).0, "shell ended (no status)");
    }
}
