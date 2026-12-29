//! `podstage open [--page <id>]`: the web UI in the browser as a local
//! session. The service is made to answer (`client::ensure_service`), a
//! ticket is asked over the unix socket, and the browser opens the address
//! that trades it (`setup::browser::open`). Without a desktop the address
//! is printed: it trades once, within a minute, on this machine only.
//!
//! Both starts of a copy (`open`, the AppImage without arguments, and
//! `--tray`) first take over the unit and the entries of a gone launcher
//! and rewrite this copy's older ones (`setup::take_over`): a unit of a
//! moved AppImage starts nothing, and the service would not answer.

use std::path::Path;
use std::process::ExitCode;

use podstage_client::{Client, Transport, ensure_service};
use podstage_core::error::Error;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::served;
use podstage_core::setup;
use podstage_core::setup::browser::{self, Opened};
use podstage_proto::api::{LocalTicketRequest, WebPage};

/// `podstage --tray`, as an older autostart entry calls it: the service
/// answers (and shows the tray); no browser opens.
pub fn tray(paths: Result<Paths, Error>, launcher: &Path) -> ExitCode {
    let paths = match paths {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("podstage --tray: {}", e.detail);
            return ExitCode::FAILURE;
        }
    };
    let ctx = Ctx::system(paths);
    setup::take_over(&ctx);
    let restart = || served::restarted_for_client(&ctx, launcher);
    match ensure_service(&ctx.paths, ctx.run.as_ref(), launcher, &restart) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podstage --tray: the service does not answer: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn run(paths: Result<Paths, Error>, launcher: &Path, page: Option<WebPage>) -> ExitCode {
    let paths = match paths {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("podstage open: {}", e.detail);
            return ExitCode::FAILURE;
        }
    };
    let ctx = Ctx::system(paths);
    setup::take_over(&ctx);
    let restart = || served::restarted_for_client(&ctx, launcher);
    if let Err(e) = ensure_service(&ctx.paths, ctx.run.as_ref(), launcher, &restart) {
        eprintln!("podstage open: the service does not answer: {e}");
        return ExitCode::FAILURE;
    }
    let client = Client::new(Transport::unix(ctx.paths.api_socket()));
    let ticket = match client.auth_local_ticket(&LocalTicketRequest { page }) {
        Ok(ticket) => ticket,
        Err(e) => {
            eprintln!("podstage open: no ticket: {e}");
            return ExitCode::FAILURE;
        }
    };
    match browser::open(&ctx, &ticket.url) {
        Opened::Started => ExitCode::SUCCESS,
        Opened::NotStarted(why) => {
            eprintln!(
                "podstage open: no browser started ({why}); open this address once, within a minute:"
            );
            println!("{}", ticket.url);
            ExitCode::SUCCESS
        }
    }
}
