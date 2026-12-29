//! `podstage provision`: share one app of the desktop Steam into a sandbox.

use std::process::ExitCode;

use podstage_core::ops;
use podstage_core::run::Caller;
use podstage_proto::Sid;

use super::{Env, run as body, sid};

/// The arguments of `provision`.
#[derive(clap::Args)]
pub struct Args {
    /// The Steam AppID.
    app_id: u32,
    /// The sandbox.
    #[arg(value_parser = sid)]
    sandbox: Sid,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        let res = ops::sandboxes::provision(&env.ctx, Caller::Local, &args.sandbox, args.app_id)?;
        println!(
            "Provisioned {} ({}) into '{}'.",
            res.appid, res.installdir, args.sandbox
        );
        println!("  shared game files:   {}", res.source.display());
        println!("  separate prefix:     {}", res.compatdata.display());
        println!("  shared compat tools: {}", res.steam_tools.len());
        Ok(ExitCode::SUCCESS)
    })
}
