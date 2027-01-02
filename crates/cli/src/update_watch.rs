//! `podstage update-watch`: the process of the unit that changes the
//! version of podstage (`setup::selfupdate`). It runs the version before the
//! change. Of the other version it knows what every version keeps: the
//! local socket, and the version in the answer of `hello`, read as plain
//! JSON so that whatever else that answer holds cannot turn it down.

use std::process::ExitCode;
use std::time::Duration;

use podstage_client::{Client, Transport};
use podstage_core::error::Result;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::setup::selfupdate;
use podstage_proto::api::{Empty, ROUTES};
use serde_json::Value;

/// A service that starts may take a connection and answer nothing yet.
const ASK: Duration = Duration::from_secs(5);

#[derive(clap::Args)]
pub struct Args {
    /// Only say by the exit status whether this version can read the
    /// settings and devices that lie here.
    #[arg(long)]
    reads: bool,
}

pub fn run(paths: Result<Paths>, args: Args) -> ExitCode {
    let done = paths.map(Ctx::system).and_then(|ctx| {
        if args.reads {
            return selfupdate::reads(&ctx);
        }
        let client = Client::new(Transport::unix(ctx.paths.api_socket())).with_timeout(ASK);
        selfupdate::watch(&ctx, &|| version(&client))
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// What the service at the local socket says it is.
fn version(client: &Client) -> Option<String> {
    let hello = ROUTES.iter().find(|r| r.id == "open.hello")?;
    let answer: Value = client.call(hello, &Empty {}).ok()?;
    Some(answer.get("version")?.as_str()?.to_owned())
}
