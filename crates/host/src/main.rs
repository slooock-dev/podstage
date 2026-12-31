//! `podstage-host`: the stream host of the session image. Only dispatches;
//! each mode lives in its own module.

use std::process::ExitCode;

use podstage_core::podman::argv::LAN_ENV;
use podstage_host::{caps, engine, head, identity, session};

fn main() -> ExitCode {
    // The stream library starts its sandbox and device helpers as this
    // program again; such a start runs the helper and exits here, before
    // any thread exists.
    moonshine::sandbox::run_helper_if_requested();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    // Diagnostics of the stream library and of the modes go to stderr; stdout
    // carries a mode's output (`caps` prints its JSON there).
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .init();
    let result = match args.first().map(String::as_str) {
        Some("session") => {
            let app = engine::AppEnv {
                bus: std::env::var(engine::SESSION_BUS).ok(),
                home: std::env::var(engine::APP_HOME).ok(),
            };
            let input = engine::input_limit(std::env::var(engine::MOUSE_KEYBOARD).ok().as_deref());
            let lan = std::env::var(LAN_ENV).ok();
            lan.map(|cidr| session::gate::LanRange::parse(&cidr))
                .transpose()
                .and_then(|lan| session::run(rest, app, input, lan, build()))
        }
        Some("head") => head::run(rest),
        Some("caps") => caps::run(rest),
        Some("identity") => identity::run(rest),
        _ => Err(format!(
            "usage: podstage-host session|head|caps|identity ({})",
            build()
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("podstage-host: {msg}");
            ExitCode::FAILURE
        }
    }
}

/// The version and the linked stream library, for the usage line and
/// `hello`'s `build`.
fn build() -> String {
    // Names the library in the binary of every mode: a build that drops it
    // fails here instead of at the first session.
    std::hint::black_box(moonshine::session::manager::SessionManager::new as *const ());
    format!("{}, stream library linked", env!("CARGO_PKG_VERSION"))
}
