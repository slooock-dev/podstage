//! `enet-probe --target ADDR:PORT [options]`: connects to a session's control
//! port as a host that is not the client (`podstage_testkit::enet_probe`).
//! Prints one result line. Exit 0: the expectation of `--expect` held, or none
//! was named. Exit 1: it did not. Exit 2: bad arguments or no socket.

use std::process::ExitCode;

use podstage_testkit::enet_probe::{USAGE, parse_args, run};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let opts = match parse_args(&args) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("enet-probe: {msg}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("enet-probe: {e}");
            return ExitCode::from(2);
        }
    };
    match runtime.block_on(run(&opts)) {
        Ok(report) => {
            println!("{report}");
            match opts.expect {
                Some(expect) if !report.meets(expect) => ExitCode::FAILURE,
                _ => ExitCode::SUCCESS,
            }
        }
        Err(msg) => {
            eprintln!("enet-probe: {msg}");
            ExitCode::from(2)
        }
    }
}
