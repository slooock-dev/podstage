//! `fixture-service --socket PATH --scenario NAME`: the API's recorded
//! answers on a unix socket. Stops on SIGINT or SIGTERM and removes its
//! socket. The socket path is the caller's: its parent folders are created
//! and a stale socket there is removed.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use podstage_testkit::fixture_service::{parse_args, serve};
use signal_hook::consts::{SIGINT, SIGTERM};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (socket, scenario) = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("fixture-service: {msg}");
            return ExitCode::from(2);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        if let Err(e) = signal_hook::flag::register(signal, stop.clone()) {
            eprintln!("fixture-service: cannot watch signal {signal}: {e}");
            return ExitCode::FAILURE;
        }
    }
    match serve(&socket, &scenario, &stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("fixture-service: {msg}");
            ExitCode::FAILURE
        }
    }
}
