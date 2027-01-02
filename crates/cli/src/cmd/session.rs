//! `podstage session`: start, stop and look at sessions, and 0.10's name of
//! the pairing.

use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use podstage_core::error::{Error, Result};
use podstage_core::monitor::{self, SessionSnapshot};
use podstage_core::ops;
use podstage_core::quality;
use podstage_core::run::Caller;
use podstage_core::{config, session::SessionInfo};
use podstage_proto::api::{GameNotice, Quality, StartRequest, StopRequest, Surface};
use podstage_proto::{Code, Sid};

use super::{
    Env, INCOMPLETE, Print, Sessions, blocked, known, run as body, sessions, sid, stamp, usage,
};
use crate::cmd::device::{Gets, pair};
use crate::cmd::interrupt::Interrupt;
use crate::cmd::runtime::{state_of, stop_named};

mod beside;

/// The arguments of `session`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum SurfaceArg {
    Bigpicture,
    Podstage,
}

#[derive(Subcommand)]
enum Command {
    /// Start the session of a sandbox.
    Start {
        #[arg(value_parser = sid)]
        name: Sid,
        /// A preset or `WxH@R`, for a sandbox that asks at start.
        #[arg(long)]
        resolution: Option<String>,
        /// What the session shows.
        #[arg(long)]
        surface: Option<SurfaceArg>,
        /// `--surface podstage`.
        #[arg(long)]
        no_steam: bool,
        /// Start although a desktop game is held or a game is taken over
        /// (left out).
        #[arg(long)]
        force: bool,
        /// Close the sandbox's Steam on the desktop.
        #[arg(long)]
        close_sandbox_steam: bool,
        /// Close the desktop Steam of the same account.
        #[arg(long)]
        close_desktop_steam: bool,
        /// Close it now and at every later start.
        #[arg(long)]
        always_close_desktop_steam: bool,
        /// Start without the taken-over games.
        #[arg(long)]
        leave_out_taken_over: bool,
        /// Launch this Steam app once Steam is up; implies `--surface
        /// bigpicture`.
        #[arg(long, value_name = "APPID", value_parser = app_id)]
        app: Option<u64>,
        /// Follow the session's log until it stops; Ctrl-C stops the
        /// session, a second Ctrl-C exits at once.
        #[arg(long)]
        attach: bool,
    },
    /// Stop the session of a sandbox.
    Stop {
        #[arg(value_parser = sid)]
        name: Sid,
    },
    /// Show whether the session of a sandbox runs.
    Status {
        #[arg(value_parser = sid)]
        name: Sid,
    },
    /// List the sessions.
    List,
    /// Pair a Moonlight for a sandbox, as `device pair --sandbox` does.
    Pair {
        /// The sandbox the device may open.
        #[arg(value_parser = sid)]
        name: Sid,
        pin: Option<String>,
        /// The waiting request the PIN is for.
        #[arg(long, value_name = "ID")]
        request: Option<String>,
    },
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    match args.command {
        Command::Start {
            name,
            resolution,
            surface,
            no_steam,
            force,
            close_sandbox_steam,
            close_desktop_steam,
            always_close_desktop_steam,
            leave_out_taken_over,
            app,
            attach,
        } => {
            let surface = match surface_of(surface, no_steam, app) {
                Ok(surface) => surface,
                Err(text) => return usage(text),
            };
            let req = start_request(StartRequest {
                sandbox: name,
                resolution,
                surface,
                force,
                close_sandbox_steam,
                confirm_desktop_steam: close_desktop_steam,
                always_close_desktop_steam,
                leave_out_taken_over,
                game: None,
            });
            start(env, req, app, attach).unwrap_or_else(|e| blocked(&e))
        }
        Command::Stop { name } => body(|| {
            stop_named(env, name)?;
            Ok(ExitCode::SUCCESS)
        }),
        Command::Status { name } => body(|| status(env, &name)),
        Command::List => body(|| list(env)),
        Command::Pair { name, pin, request } => body(|| {
            known(&env.ctx, &name)?;
            let gets = Gets {
                sandbox: vec![name],
                all_sandboxes: false,
            };
            pair(env, pin.as_deref(), request.as_deref(), gets)
        }),
    }
}

/// The surface the flags ask for: `--app` asks for Big Picture (Steam
/// launches the app). Err: the text of a contradiction, a usage error.
fn surface_of(
    surface: Option<SurfaceArg>,
    no_steam: bool,
    app: Option<u64>,
) -> std::result::Result<Option<Surface>, &'static str> {
    let asked = match (surface, no_steam) {
        (Some(SurfaceArg::Bigpicture), true) => {
            return Err("--no-steam is --surface podstage; --surface bigpicture contradicts it");
        }
        (Some(SurfaceArg::Bigpicture), false) => Some(Surface::Bigpicture),
        (Some(SurfaceArg::Podstage), _) | (None, true) => Some(Surface::Podstage),
        (None, false) => None,
    };
    match (app, asked) {
        (Some(_), Some(Surface::Podstage)) => Err(
            "--app starts a Steam app: it needs the Big Picture surface, not --surface podstage or --no-steam",
        ),
        (Some(_), _) => Ok(Some(Surface::Bigpicture)),
        (None, asked) => Ok(asked),
    }
}

/// A Steam app id: 1 to 20 decimal digits of a `u64` other than 0 (a
/// shortcut's id is 64 bits).
fn app_id(text: &str) -> std::result::Result<u64, String> {
    let digits = !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit());
    match text.parse::<u64>() {
        Ok(id) if digits && id != 0 => Ok(id),
        _ => Err(format!("{text:?} is no Steam app id")),
    }
}

/// The request of the flags: `--force` also leaves the taken-over games out,
/// as 0.10 did.
fn start_request(mut req: StartRequest) -> StartRequest {
    req.leave_out_taken_over |= req.force;
    req
}

/// Starts the session (with `app` queued) and, with `attach`, prints its
/// log until it stops in place of the lines of the start.
fn start(env: &Env, req: StartRequest, app: Option<u64>, attach: bool) -> Result<ExitCode> {
    let started = match app {
        Some(app) => ops::play::start_queued(&env.ctx, Caller::Local, req, app, &Print)?,
        None => ops::play::start(&env.ctx, Caller::Local, req, &Print)?,
    };
    if attach {
        let (sid, since) = (&started.sandbox, started.since);
        return attached(
            &env.interrupt,
            |go_on| {
                ops::play::attach(
                    &env.ctx,
                    sid,
                    since,
                    &mut |line| println!("{}", printable(&line.msg)),
                    go_on,
                )
            },
            || {
                eprintln!("podstage: stopping session '{sid}'; Ctrl-C again exits at once");
                let req = StopRequest {
                    sandbox: sid.clone(),
                    since: Some(since),
                };
                let done = ops::play::stop(&env.ctx, Caller::Local, req)?;
                if done.stopped {
                    println!("Session '{sid}' stopped.");
                }
                Ok(())
            },
        );
    }
    for line in started_lines(&started.sandbox, &started.container) {
        println!("{line}");
    }
    Ok(ExitCode::SUCCESS)
}

/// The follow of an attached start: `follow` until the session stops or
/// a signal comes, which `stop`s the followed session (as 0.10's attached
/// container ended on Ctrl-C) and exits `128 + signal`. The command takes
/// only the first signal: a second one during the stop exits at once, and
/// the stop runs once.
fn attached(
    interrupt: &Interrupt,
    follow: impl FnOnce(&dyn Fn() -> bool) -> Result<()>,
    stop: impl FnOnce() -> Result<()>,
) -> Result<ExitCode> {
    interrupt.defer();
    let followed = follow(&|| interrupt.caught().is_none());
    let Some(signal) = interrupt.caught() else {
        return followed.map(|()| ExitCode::SUCCESS);
    };
    if let Err(e) = followed {
        log::warn!("the follow ended with an error at the interrupt: {e}");
    }
    stop()?;
    Ok(ExitCode::from(u8::try_from(128 + signal).unwrap_or(1)))
}

/// Journal text for the terminal: a game writes it, and an escape
/// sequence in it would retitle the terminal, rewrite earlier lines or set
/// the clipboard, silently. Each control character but tab and newline
/// becomes U+FFFD.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\t' | '\n' => c,
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

fn started_lines(sandbox: &Sid, container: &str) -> [String; 2] {
    [
        format!("Session '{sandbox}' started (container {container})."),
        format!("  Logs: journalctl -f CONTAINER_NAME={container}"),
    ]
}

fn status(env: &Env, name: &Sid) -> Result<ExitCode> {
    known(&env.ctx, name)?;
    let Sessions { listed, silent, .. } = sessions(&env.ctx)?;
    let Some(session) = listed.iter().find(|s| s.sid == *name) else {
        if let Some(why) = silent {
            return Err(Error::new(Code::NoAnswer, why));
        }
        println!("stopped");
        return Ok(ExitCode::SUCCESS);
    };
    println!("{}", state_of(session));
    if let Some(guest) = ops::play::guest(&env.ctx, name, session.started) {
        println!("{}", beside::line(&guest));
    }
    let cfg = config::load(&env.ctx)?;
    if let Some(seen) = monitor::snapshot(&env.ctx, &cfg)
        .sessions
        .into_iter()
        .find(|s| s.sandbox == *name)
    {
        for line in report(&seen) {
            println!("{line}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

const NO_LAN: &str = "warning: LAN games do not find this session (the host's log names the cause)";

/// What `session status` says below the state of a running session.
fn report(seen: &SessionSnapshot) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(quality) = &seen.quality {
        out.push(quality_line(quality));
        out.extend(quality.hint.and_then(quality::sentence).map(str::to_owned));
    }
    out.extend(
        seen.refused
            .iter()
            .map(|n| notice(n, quality::RUNS_IN, "{game} is in use.")),
    );
    out.extend(seen.saves_elsewhere.iter().map(|n| {
        notice(
            n,
            quality::SAVES_IN,
            "Saves of {game} are not synced: they are in use.",
        )
    }));
    if seen.lan == Some(false) {
        out.push(NO_LAN.to_owned());
    }
    if seen.desktop_steam {
        out.push("warning: the desktop Steam runs on the account of this session".to_owned());
    }
    if !seen.desktop_games.is_empty() {
        out.push(format!(
            "warning: a desktop process holds {}",
            seen.desktop_games.join(", ")
        ));
    }
    out
}

fn quality_line(q: &Quality) -> String {
    let mut line = format!(
        "quality: {:.0} fps, {:.0} kbit/s, encode {:.1} ms",
        q.fps, q.bitrate_kbps, q.encode_ms
    );
    if let Some(rtt) = q.round_trip_ms {
        line.push_str(&format!(", round trip {rtt:.1} ms"));
    }
    if let Some(loss) = q.loss_percent {
        line.push_str(&format!(", loss {loss:.1} %"));
    }
    line
}

/// `held` naming the holder, or `unnamed` when no record names one.
fn notice(n: &GameNotice, held: &str, unnamed: &str) -> String {
    let text = match &n.holder {
        Some(holder) => held.replace("{sandbox}", holder.as_str()),
        None => unnamed.to_owned(),
    };
    text.replace("{game}", &n.name)
}

fn list(env: &Env) -> Result<ExitCode> {
    let Sessions {
        listed,
        foreign,
        silent,
    } = sessions(&env.ctx)?;
    if listed.is_empty() && !foreign {
        println!("No session runs.");
    }
    for s in &listed {
        println!("{}", line(s));
    }
    if foreign {
        println!("  -          running    a session of another podstage version");
    }
    if silent.is_some() {
        println!("{INCOMPLETE}");
    }
    Ok(ExitCode::SUCCESS)
}

fn line(s: &SessionInfo) -> String {
    let surface = match s.surface {
        Some(podstage_core::config::Surface::Bigpicture) => "bigpicture",
        Some(podstage_core::config::Surface::Podstage) => "podstage",
        None => "-",
    };
    let since = s.started.map_or_else(|| "-".to_owned(), stamp);
    format!(
        "  {:10} {:10} {surface:10}  {since}",
        s.sid.as_str(),
        state_of(s)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_testkit::covers;

    #[test]
    fn test_attach_prints_no_control_character_of_the_journal() {
        covers!("F-CLI-21a");
        assert_eq!(printable("one\ttwo\nthree"), "one\ttwo\nthree");
        assert_eq!(printable("\x1b]0;x\x07title"), "\u{fffd}]0;x\u{fffd}title");
        assert_eq!(
            printable("\x1b[2J\x1b]52;c;eA==\x1b\\"),
            "\u{fffd}[2J\u{fffd}]52;c;eA==\u{fffd}\\"
        );
        assert_eq!(
            printable("a\u{9b}31mb\rc\x7f"),
            "a\u{fffd}31mb\u{fffd}c\u{fffd}"
        );
        assert_eq!(printable("Example Game ü"), "Example Game ü");
    }

    #[test]
    fn test_ctrl_c_on_an_attached_start_stops_the_session_once() {
        covers!("F-CLI-21a");
        use std::cell::Cell;
        // The session stops by itself: the follow ends, nothing is stopped.
        let stops = Cell::new(0);
        let quiet = Interrupt::default();
        let code = attached(
            &quiet,
            |go_on| {
                assert!(go_on());
                Ok(())
            },
            || {
                stops.set(stops.get() + 1);
                Ok(())
            },
        );
        assert_eq!((code.unwrap(), stops.get()), (ExitCode::SUCCESS, 0));
        // A journal error without an interrupt is the command's error.
        let failed = attached(
            &Interrupt::default(),
            |_| Err(Error::new(Code::NoAnswer, "journalctl gave no answer")),
            || Ok(()),
        );
        assert_eq!(failed.unwrap_err().code, Code::NoAnswer);

        // Ctrl-C: the follow ends at once (its read cut short), the session
        // stops once, the exit is 130; a second signal is not the command's.
        let interrupt = Interrupt::default();
        let code = attached(
            &interrupt,
            |go_on| {
                assert!(interrupt.take(2));
                assert!(!go_on());
                Err(Error::new(
                    Code::Internal,
                    "journalctl failed with exit 137",
                ))
            },
            || {
                stops.set(stops.get() + 1);
                assert!(!interrupt.take(2), "a second Ctrl-C exits at once");
                Ok(())
            },
        );
        assert_eq!((code.unwrap(), stops.get()), (ExitCode::from(130), 1));
    }

    #[test]
    fn test_app_implies_bigpicture() {
        covers!("F-CLI-21a", "T-CLI-09a");
        use SurfaceArg::{Bigpicture, Podstage};
        assert_eq!(
            surface_of(None, false, Some(1234)),
            Ok(Some(Surface::Bigpicture))
        );
        assert_eq!(
            surface_of(Some(Bigpicture), false, Some(1234)),
            Ok(Some(Surface::Bigpicture))
        );
        for (surface, no_steam) in [
            (Some(Podstage), false),
            (None, true),
            (Some(Podstage), true),
        ] {
            let text = surface_of(surface, no_steam, Some(1234)).unwrap_err();
            assert!(text.starts_with("--app starts a Steam app"), "{text}");
        }
        // Without --app the flags keep their meaning.
        assert_eq!(surface_of(None, false, None), Ok(None));
        assert_eq!(surface_of(None, true, None), Ok(Some(Surface::Podstage)));
        assert!(surface_of(Some(Bigpicture), true, None).is_err());
        // An app id is digits of a u64 other than 0.
        assert_eq!(app_id("1234"), Ok(1234));
        assert_eq!(app_id("18446744073709551615"), Ok(u64::MAX));
        for bad in ["", "0", "+12", "12a", "-1", "18446744073709551616", " 12"] {
            assert!(app_id(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn test_force_also_leaves_out_the_taken_over_games() {
        covers!("F-CLI-21", "T-CLI-09");
        let request = |force, leave_out_taken_over| {
            start_request(StartRequest {
                sandbox: Sid::parse("stream-a").unwrap(),
                resolution: None,
                surface: None,
                force,
                close_sandbox_steam: false,
                confirm_desktop_steam: false,
                always_close_desktop_steam: false,
                leave_out_taken_over,
                game: None,
            })
        };
        assert!(request(true, false).leave_out_taken_over);
        assert!(request(false, true).leave_out_taken_over);
        assert!(!request(false, false).leave_out_taken_over);
    }

    #[test]
    fn test_a_start_names_the_container_and_its_logs() {
        covers!("F-CLI-21");
        let sid = Sid::parse("stream-a").unwrap();
        let [first, logs] = started_lines(&sid, "podstage-session-stream-a");
        assert_eq!(
            first,
            "Session 'stream-a' started (container podstage-session-stream-a)."
        );
        assert!(logs.ends_with("CONTAINER_NAME=podstage-session-stream-a"));
    }

    #[test]
    fn test_session_status_prints_the_quality_line() {
        covers!("F-QLT-05", "F-SES-10");
        let mut seen = SessionSnapshot {
            sandbox: Sid::parse("stream-a").unwrap(),
            running: podstage_core::podman::calls::Inspect::Running,
            kind: None,
            surface: None,
            started: None,
            game: None,
            perf: None,
            preview: podstage_proto::api::PreviewState::Off,
            preview_age: None,
            desktop_steam: false,
            desktop_games: Vec::new(),
            logged_in: false,
            quality: None,
            refused: Vec::new(),
            saves_elsewhere: Vec::new(),
            first_frame: None,
            launch: None,
            lan: Some(true),
        };
        assert!(report(&seen).is_empty());
        seen.quality = Some(Quality {
            fps: 59.6,
            bitrate_kbps: 20_000.0,
            encode_ms: 4.25,
            round_trip_ms: Some(3.5),
            loss_percent: Some(2.0),
            hint: Some(podstage_proto::api::Hint::Host),
        });
        assert_eq!(
            report(&seen),
            [
                "quality: 60 fps, 20000 kbit/s, encode 4.2 ms, round trip 3.5 ms, loss 2.0 %",
                "The host GPU cannot keep up.",
            ]
        );
        seen.quality = seen.quality.map(|q| Quality {
            round_trip_ms: None,
            loss_percent: None,
            hint: None,
            ..q
        });
        let game = |holder: Option<&str>| GameNotice {
            game: podstage_proto::GameId::parse("example-game").unwrap(),
            name: "Example Game".to_owned(),
            holder: holder.map(|h| Sid::parse(h).unwrap()),
            at: 0,
        };
        seen.lan = Some(false);
        seen.refused = vec![game(Some("stream-b"))];
        seen.saves_elsewhere = vec![game(None)];
        assert_eq!(
            report(&seen),
            [
                "quality: 60 fps, 20000 kbit/s, encode 4.2 ms",
                "Example Game runs in stream-b.",
                "Saves of Example Game are not synced: they are in use.",
                NO_LAN,
            ]
        );
    }
}
