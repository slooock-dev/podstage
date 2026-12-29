//! `fake-head --socket PATH --contract N`: the head's side of the head
//! socket with no Moonlight behind it (`podstage_testkit::fake_head`).
//! Stops on SIGINT or SIGTERM and removes its socket.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use podstage_testkit::fake_head::{parse_args, serve};
use signal_hook::consts::{SIGINT, SIGTERM};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("fake-head: {msg}");
            return ExitCode::from(2);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        if let Err(e) = signal_hook::flag::register(signal, stop.clone()) {
            eprintln!("fake-head: cannot watch signal {signal}: {e}");
            return ExitCode::FAILURE;
        }
    }
    match serve(opts, &stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("fake-head: {msg}");
            ExitCode::FAILURE
        }
    }
}
