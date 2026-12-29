//! `fake-streamer --share DIR --contract N [--die-after S]`: the host
//! contract's streamer side with no stream behind it
//! (`podstage_testkit::fake_streamer`). Stops on `stop`, SIGINT or SIGTERM
//! and removes its socket; `--die-after S` ends it after S seconds with
//! status 1 and leaves the socket behind. At its end it prints the peer
//! pid of each connection to stderr.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use podstage_testkit::fake_streamer::{End, Records, parse_args, serve};
use signal_hook::consts::{SIGINT, SIGTERM};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("fake-streamer: {msg}");
            return ExitCode::from(2);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        if let Err(e) = signal_hook::flag::register(signal, stop.clone()) {
            eprintln!("fake-streamer: cannot watch signal {signal}: {e}");
            return ExitCode::FAILURE;
        }
    }
    let records = Records::default();
    let end = serve(&opts, &stop, &records);
    // The peer pid of each connection as this process's pid namespace
    // names it (0: outside it), for a live check of the peer rule.
    for pid in records.peers.lock().map(|p| p.clone()).unwrap_or_default() {
        eprintln!("fake-streamer: peer pid {pid}");
    }
    match end {
        Ok(End::Stopped) => ExitCode::SUCCESS,
        Ok(End::Died) => std::process::exit(1),
        Err(msg) => {
            eprintln!("fake-streamer: {msg}");
            ExitCode::FAILURE
        }
    }
}
