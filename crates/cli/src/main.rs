use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use podstage_core::config::SANDBOX_HOME;
use podstage_core::paths::Paths;
use podstage_core::podman::argv::SHARE_TARGET;
use podstage_core::runner::Inside;
use podstage_core::runner::launch::Queued;
use podstage_core::runner::perf::Probe;
use podstage_core::runner::touch;
use podstage_proto::Sid;
use podstage_proto::api::WebPage;
use podstage_proto::session_files::paths::APP_SHARE;

mod cmd;
mod insession;
mod open;
mod serve;

/// Runs isolated Steam sessions in a rootless container.
#[derive(Parser)]
#[command(name = "podstage", version, arg_required_else_help = true)]
struct Cli {
    /// Start the service, which shows the tray, without opening a browser.
    #[arg(long, hide = true)]
    tray: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

/// The roles a session runs; outside a session they are hidden from
/// `--help`.
const IN_SESSION: [&str; 6] = [
    insession::GAME_RUN,
    "saves",
    "healthcheck",
    "perf-probe",
    "touch-pin",
    "launch-when-ready",
];

/// The command table: one line registers one command of `cmd`, which takes
/// its `Args` and a `cmd::Env`. The variant's doc comment is its help.
macro_rules! commands {
    ($($(#[$doc:meta])* $name:ident => $module:ident,)+) => {
        #[derive(Subcommand)]
        enum Command {
            /// Serve the API on the local socket and on TCP: loopback for the
            /// local web session, the LAN address with LAN access on.
            Serve(serve::Args),
            /// Start a game of the session's games list (its stub calls this).
            #[command(name = "game-run")]
            GameRun {
                id: String,
                #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
                args: Vec<String>,
            },
            /// Run the save engine on one vault.
            #[command(subcommand)]
            Saves(insession::Saves),
            /// Check what a session needs of its container, one line per check.
            Healthcheck,
            /// Write the frame rate gamescope reports to perf.json.
            #[command(name = "perf-probe")]
            PerfProbe {
                /// Measure gamescope's focused window: a session without Steam.
                #[arg(long)]
                focused: bool,
            },
            /// Keep gamescope's touch click mode on the pin.
            #[command(name = "touch-pin")]
            TouchPin,
            /// Launch a Steam app once Steam's UI is up.
            #[command(name = "launch-when-ready")]
            LaunchWhenReady { id: String },
            /// Open the web UI in the browser as a local session.
            Open {
                /// The page to open: session, sandboxes, games, setup, logs,
                /// devices, or quit (the quit dialog).
                #[arg(long, value_parser = web_page)]
                page: Option<WebPage>,
            },
            /// Print every command path, one per line.
            #[command(name = "__commands", hide = true)]
            Commands,
            $($(#[$doc])* $name(cmd::$module::Args),)+
        }

        /// Runs a command of the table.
        fn table(env: &cmd::Env, command: Command) -> ExitCode {
            match command {
                $(Command::$name(args) => cmd::$module::run(env, args),)+
                // `main` handles every other variant before the table.
                _ => ExitCode::from(cmd::USAGE),
            }
        }
    };
}

commands! {
    /// Check that a session can run on this machine.
    Doctor => doctor,
    /// Guided host setup; never elevates.
    Setup => setup,
    /// Remove what podstage set up.
    Uninstall => uninstall,
    /// Manage the image and the containers.
    Runtime => runtime,
    /// List or toggle experimental features.
    Experimental => experimental,
    /// Print or set a setting of this host.
    Config => config,
    /// The application menu entry and login start.
    Desktop => desktop,
    /// LAN access and signed-in devices.
    Web => web,
    /// Pair, list and limit the devices that stream.
    Device => device,
    /// Make a Steam app available in a sandbox.
    Provision => provision,
    /// Manage sandboxes (isolated Steam profiles).
    Sandbox => sandbox,
    /// Start, stop and look at sessions.
    Session => session,
    /// Non-Steam games: one list for every sandbox.
    Game => game,
}

/// Every command path of `command`, groups and leaves; hidden ones and the
/// in-session roles are left out.
fn command_paths(command: &clap::Command, prefix: &str, out: &mut Vec<String>) {
    for sub in command.get_subcommands() {
        let name = sub.get_name();
        if sub.is_hide_set() || (prefix.is_empty() && IN_SESSION.contains(&name)) {
            continue;
        }
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix} {name}")
        };
        out.push(path.clone());
        command_paths(sub, &path, out);
    }
}

/// A page id of `--page`.
fn web_page(text: &str) -> Result<WebPage, String> {
    WebPage::ALL
        .iter()
        .copied()
        .find(|p| p.as_str() == text)
        .ok_or_else(|| {
            let ids: Vec<&str> = WebPage::ALL.iter().map(|p| p.as_str()).collect();
            format!("one of {}", ids.join(", "))
        })
}

fn main() -> ExitCode {
    // First: the core reports through `log`, and without a logger every
    // line, errors included, is dropped silently.
    podstage_service::logger::Logger::install();
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == insession::GAME_RUN) {
        return insession::game_run(Paths::from_env(), &inside_env(), &args[2..]);
    }
    let in_session = std::env::var_os("PS_SESSION").is_some_and(|v| !v.is_empty());
    let mut command = Cli::command();
    for role in IN_SESSION {
        command = command.mut_subcommand(role, |c| c.hide(!in_session));
    }
    let cli = Cli::from_arg_matches(&command.get_matches_from(args)).unwrap_or_else(|e| e.exit());
    let launcher = || launcher().unwrap_or_else(|| PathBuf::from("podstage"));
    let Some(command) = cli.command else {
        if cli.tray {
            return open::tray(Paths::from_env(), &launcher());
        }
        let _ = Cli::command().print_help();
        return ExitCode::from(cmd::USAGE);
    };
    match command {
        Command::Serve(args) => serve::run(Paths::from_env(), serve_env(), args),
        Command::Open { page } => open::run(Paths::from_env(), &launcher(), page),
        // `game-run` is taken before clap above, with its arguments as
        // given; the variant lists it in `--help`.
        Command::GameRun { id, args } => {
            let mut all = vec![OsString::from(id)];
            all.extend(args.into_iter().map(OsString::from));
            insession::game_run(Paths::from_env(), &inside_env(), &all)
        }
        Command::Saves(cmd) => insession::saves(Paths::from_env(), &inside_env(), cmd),
        Command::Healthcheck => insession::healthcheck(Paths::from_env(), &inside_env()),
        Command::PerfProbe { focused } => {
            insession::perf_probe(Paths::from_env(), &probe_env(focused))
        }
        Command::TouchPin => insession::touch_pin(Paths::from_env(), &touch_pin_env()),
        Command::LaunchWhenReady { id } => {
            insession::launch_when_ready(Paths::from_env(), &queued_env(), &id)
        }
        Command::Commands => {
            let mut paths = Vec::new();
            command_paths(&Cli::command(), "", &mut paths);
            for path in paths {
                println!("{path}");
            }
            ExitCode::SUCCESS
        }
        command => match cmd::Env::new(Paths::from_env()) {
            Ok(env) => {
                cmd::interrupt::watch(env.interrupt.clone());
                let code = table(&env, command);
                env.interrupt.status(code)
            }
            Err(code) => code,
        },
    }
}

/// What the in-session roles read of the process environment; this is the
/// one place.
fn inside_env() -> Inside {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    Inside {
        // The app folder of the share dir: the one the app sandbox may
        // write. `PS_SHARE_DIR` is set by tests only, as for the image's
        // entrypoint.
        share: var("PS_SHARE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(SHARE_TARGET))
            .join(APP_SHARE),
        pv_rw: var("PRESSURE_VESSEL_FILESYSTEMS_RW"),
        pv_ro: var("PRESSURE_VESSEL_FILESYSTEMS_RO"),
        libraries: var("STEAM_COMPAT_MOUNTS")
            .map(|v| {
                std::env::split_paths(&v)
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        root: PathBuf::from("/"),
        session: var("PS_SESSION").and_then(|v| v.to_str().and_then(|s| Sid::parse(s).ok())),
        vaults: var("PS_SAVES_VAULT")
            .map(|v| {
                std::env::split_paths(&v)
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        data: var("PS_DATA_DIR").map(PathBuf::from),
    }
}

/// What `perf-probe` reads of the process environment; this is the one
/// place.
fn probe_env(focused: bool) -> Probe {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    Probe {
        display: var("GAMESCOPE_WAYLAND_DISPLAY").map(PathBuf::from),
        runtime_dir: var("XDG_RUNTIME_DIR").map(PathBuf::from),
        share: inside_env().share,
        focused,
    }
}

/// What `launch-when-ready` reads of the process environment: Steam's
/// logs below `HOME` (the sandbox HOME without it); the watch of a hold
/// ends with PID 1 of the app's sandbox.
fn queued_env() -> Queued {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(SANDBOX_HOME), PathBuf::from);
    Queued {
        logs: home.join(".local/share/Steam/logs"),
        share: inside_env().share,
        session_pid: 1,
    }
}

/// The pin of `touch-pin`: `PS_TOUCH_CLICK_MODE`, the default without it.
fn touch_pin_env() -> String {
    std::env::var("PS_TOUCH_CLICK_MODE")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| touch::DEFAULT_PIN.to_owned())
}

/// The program that runs now: the AppImage when run from one, else this
/// binary.
fn launcher() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

/// What `serve` reads of the process environment; this is the one place.
fn serve_env() -> serve::Env {
    serve::Env {
        launcher: launcher(),
        system_bus: std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
            .ok()
            .filter(|v| !v.is_empty()),
        lang: env_lang(|name| std::env::var(name).ok()),
    }
}

/// The languages the catalog has, English being its source.
const LANGS: [&str; 2] = ["en", "de"];

/// The language of the environment: the first of `PS_LANG`, `LC_ALL`,
/// `LC_MESSAGES`, `LANG`, `LANGUAGE` whose first two letters name a
/// language of [`LANGS`] (`de_DE.UTF-8`, `de-DE` and `de:en` give `de`);
/// English when none does.
fn env_lang(var: impl Fn(&str) -> Option<String>) -> String {
    ["PS_LANG", "LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"]
        .iter()
        .filter_map(|name| var(name))
        .filter_map(|value| value.get(..2).map(str::to_ascii_lowercase))
        .find(|code| LANGS.contains(&code.as_str()))
        .unwrap_or_else(|| "en".to_owned())
}

#[cfg(test)]
mod tests {
    use super::env_lang;

    #[test]
    fn test_the_environment_names_the_language() {
        podstage_testkit::covers!("F-TRY-01", "F-I18-03");
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(env_lang(env(&[("LANG", "de_DE.UTF-8")])), "de");
        assert_eq!(env_lang(env(&[("LANGUAGE", "de:en")])), "de");
        assert_eq!(
            env_lang(env(&[("LC_ALL", "fr_FR"), ("LANG", "de-DE")])),
            "de"
        );
        assert_eq!(env_lang(env(&[("PS_LANG", "en"), ("LANG", "de_DE")])), "en");
        // The order: LC_ALL, LC_MESSAGES, LANG, LANGUAGE.
        assert_eq!(
            env_lang(env(&[("LC_ALL", "en_US"), ("LC_MESSAGES", "de_DE")])),
            "en"
        );
        assert_eq!(
            env_lang(env(&[("LC_MESSAGES", "de"), ("LANG", "en_US")])),
            "de"
        );
        assert_eq!(env_lang(env(&[("LANG", "en"), ("LANGUAGE", "de")])), "en");
        assert_eq!(env_lang(env(&[("LANG", "C")])), "en");
        assert_eq!(env_lang(env(&[])), "en");
    }
}
