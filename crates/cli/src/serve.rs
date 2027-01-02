//! `podstage serve`: the service in the foreground until SIGTERM or
//! SIGINT. A refusal prints `podstage serve: <code>: <detail>` and exits
//! 1; a clean stop exits 0 and removes the socket.
//!
//! The tray is always asked for: it shows when the session bus answers,
//! and without one it is a single log line (the control container and a
//! headless host run this way). The companion always runs: it keeps the
//! head container that Moonlight reaches. While a device streams, the
//! desktop, else logind, holds off automatic sleep. Where podstage fetched
//! NVIDIA's graphics libraries, it keeps them at the driver's version.

use std::process::ExitCode;

use podstage_core::doctor::Host;
use podstage_core::error::Error;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_service::ServeOpts;
use podstage_service::companion::{CompanionOpts, Timing};
use podstage_service::discovery::{Links, Responder};
use podstage_service::server::{AwakeOpts, Bus, DiscoveryOpts};
use podstage_service::tray::TrayOpts;
use std::path::PathBuf;

/// Where the system bus listens when `DBUS_SYSTEM_BUS_ADDRESS` is unset.
const SYSTEM_BUS: &str = "unix:path=/var/run/dbus/system_bus_socket";

/// What `serve` takes from the environment of the process; `main` reads it.
pub struct Env {
    /// The binary or AppImage that runs: the build the unit records.
    pub launcher: Option<PathBuf>,
    /// `DBUS_SYSTEM_BUS_ADDRESS`.
    pub system_bus: Option<String>,
    /// The language of the environment, for a config that says `auto`.
    pub lang: String,
}

/// Where to listen instead of what `[web]` says.
#[derive(clap::Args)]
pub struct Args {
    /// Listen on every interface or loopback only (default: [web] lan).
    #[arg(long, value_parser = ["lan", "127.0.0.1"])]
    bind: Option<String>,
    /// TCP port (default: [web] port, 47800).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    port: Option<u16>,
}

pub fn run(paths: Result<Paths, Error>, env: Env, args: Args) -> ExitCode {
    let system_bus = env.system_bus.unwrap_or_else(|| SYSTEM_BUS.to_owned());
    let opts = ServeOpts {
        lan: args.bind.map(|bind| bind == "lan"),
        port: args.port,
        launcher: env.launcher,
        discovery: Some(DiscoveryOpts {
            bus: Bus::Address(system_bus.clone()),
            node: None,
        }),
        responder: Some(Responder {
            group: podstage_client::mdns::GROUP,
            links: Links::Lan,
        }),
        search: Some(podstage_client::mdns::GROUP),
        companion: Some(CompanionOpts {
            lang: env.lang.clone(),
            timing: Timing::default(),
        }),
        awake: Some(AwakeOpts {
            session: Bus::Session,
            system: Bus::Address(system_bus),
            lang: env.lang.clone(),
        }),
        tray: Some(TrayOpts {
            bus: Bus::Session,
            lang: env.lang,
            doctor: podstage_service::tray::run::system_doctor(),
        }),
        nvidia_part: Some(Host::system()),
        image_build: Some(Host::system()),
        steam_work: true,
        ..ServeOpts::default()
    };
    let served = paths.and_then(|paths| podstage_service::run(Ctx::system(paths), opts));
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podstage serve: {}: {}", e.code.as_str(), e.detail);
            ExitCode::FAILURE
        }
    }
}
