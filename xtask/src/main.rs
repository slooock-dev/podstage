//! `cargo xtask <command>`: repository checks. Only dispatches; every
//! command lives in `cmd/<name>.rs`, the gate's step table in `gate.rs`.

mod cmd;
mod gate;
mod jslex;
mod rustlex;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("catalog") => cmd::catalog::run(&args.collect::<Vec<_>>()),
        Some("contracts") => cmd::contracts::run(&args.collect::<Vec<_>>()),
        Some("dev-image") => cmd::dev_image::run(&args.collect::<Vec<_>>()),
        Some("embedded") => cmd::embedded::run(&args.collect::<Vec<_>>()),
        Some("features") => cmd::features::run(&args.collect::<Vec<_>>()),
        Some("fs-guard") => cmd::fs_guard::run(&args.collect::<Vec<_>>()),
        Some("gate") => cmd::gate::run(),
        Some("layers") => cmd::layers::run(&args.collect::<Vec<_>>()),
        Some("links") => cmd::links::run(&args.collect::<Vec<_>>()),
        Some("lines") => cmd::lines::run(&args.collect::<Vec<_>>()),
        Some("names") => cmd::names::run(&args.collect::<Vec<_>>()),
        Some("notices") => cmd::notices::run(&args.collect::<Vec<_>>()),
        Some("routes") => cmd::routes::run(&args.collect::<Vec<_>>()),
        Some("surface") => cmd::surface::run(&args.collect::<Vec<_>>()),
        Some("tokens") => cmd::tokens::run(&args.collect::<Vec<_>>()),
        Some("web") => cmd::web::run(&args.collect::<Vec<_>>()),
        other => Err(format!(
            "unknown command {:?}; the commands are the match arms of xtask/src/main.rs",
            other.unwrap_or("")
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("xtask: {msg}");
            ExitCode::FAILURE
        }
    }
}
