//! `podstage sandbox`: the isolated Steam profiles.

use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use podstage_core::error::{Error, Result};
use podstage_core::ops;
use podstage_core::run::{Attached, Caller, Cmd};
use podstage_proto::api::{
    ConnectRequest, HostLoginFinish, HostLoginLaunch, HostLoginPrepare, LoginRequest, LoginState,
    Sandbox, SandboxDelete, SandboxNew, SandboxPatch, Surface,
};
use podstage_proto::{Code, Sid};

use super::device::{MOONLIGHT_CLOSED, moonlight_closed};
use super::{Env, Print, ask, blocked, run as body, sid, usage};

/// The arguments of `sandbox`.
#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum SurfaceArg {
    Bigpicture,
    Podstage,
}

impl From<SurfaceArg> for Surface {
    fn from(s: SurfaceArg) -> Surface {
        match s {
            SurfaceArg::Bigpicture => Surface::Bigpicture,
            SurfaceArg::Podstage => Surface::Podstage,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// List the sandboxes.
    List,
    /// Create a sandbox, or adopt an existing folder with --home.
    Add {
        name: String,
        /// Preset or `WxH@R`, or `ask` to choose at the start.
        #[arg(long, default_value = "1080p60")]
        resolution: String,
        /// The first port of the block; the first free one without it.
        #[arg(long)]
        port: Option<u16>,
        /// Share only these Steam AppIDs (default: the whole library).
        #[arg(long, value_delimiter = ',', value_name = "ID")]
        apps: Vec<u32>,
        /// Always this resolution, not the client's.
        #[arg(long)]
        fixed_resolution: bool,
        /// An extra folder of the host, `PATH[:rw]`; repeatable.
        #[arg(long, value_name = "PATH[:rw]")]
        mount: Vec<String>,
        /// Write the host libraries directly.
        #[arg(long)]
        library_rw: bool,
        /// A sandbox without Steam.
        #[arg(long)]
        no_steam: bool,
        /// An existing folder to adopt as the sandbox's HOME.
        #[arg(long, value_name = "DIR")]
        home: Option<String>,
    },
    /// Change Steam use and surface.
    Edit {
        #[arg(value_parser = sid)]
        name: Sid,
        #[arg(long, conflicts_with = "no_steam")]
        steam: bool,
        #[arg(long)]
        no_steam: bool,
        #[arg(long)]
        surface: Option<SurfaceArg>,
    },
    /// Remove a sandbox.
    Remove {
        #[arg(value_parser = sid)]
        name: Sid,
        /// Delete its HOME and overlay writes too.
        #[arg(long)]
        data: bool,
        /// Skip the confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// Sign into Steam in a window on this desktop.
    Setup {
        #[arg(value_parser = sid)]
        name: Sid,
        /// Close the desktop Steam first.
        #[arg(long)]
        close_desktop_steam: bool,
        /// Close it now and at every later start.
        #[arg(long)]
        always_close_desktop_steam: bool,
    },
    /// Stream Steam's sign-in to a Moonlight device.
    Login {
        #[arg(value_parser = sid)]
        name: Sid,
        /// A preset or `WxH@R`, for a sandbox that asks at start.
        #[arg(long)]
        resolution: Option<String>,
        /// Close the sandbox's Steam on the desktop.
        #[arg(long)]
        close_sandbox_steam: bool,
        /// Close the desktop Steam of the same account.
        #[arg(long)]
        close_desktop_steam: bool,
        /// Close it now and at every later start.
        #[arg(long)]
        always_close_desktop_steam: bool,
    },
    /// Discard the overlay writes.
    ClearOverlay {
        #[arg(value_parser = sid)]
        name: Sid,
    },
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    match args.command {
        Command::List => body(|| list(env)),
        Command::Add {
            name,
            resolution,
            port,
            apps,
            fixed_resolution,
            mount,
            library_rw,
            no_steam,
            home,
        } => body(|| {
            let home = home.map(absolute).transpose()?;
            let new = SandboxNew {
                name,
                home,
                resolution: Some(resolution),
                dynamic_resolution: fixed_resolution.then_some(false),
                port_base: port,
                apps: (!apps.is_empty()).then_some(apps),
                preview_interval_s: None,
                extra_mounts: (!mount.is_empty()).then_some(mount),
                library_rw: library_rw.then_some(true),
                steam: no_steam.then_some(false),
                surface: None,
                fec_percent: None,
                keyboard_layout: None,
                keyboard_variant: None,
                disconnect_grace_min: None,
            };
            add(env, new)
        }),
        Command::Edit {
            name,
            steam,
            no_steam,
            surface,
        } => edit(env, name, steam, no_steam, surface),
        Command::Remove { name, data, yes } => body(|| remove(env, &name, data, yes)),
        Command::Setup {
            name,
            close_desktop_steam,
            always_close_desktop_steam,
        } => {
            let req = HostLoginPrepare {
                confirm_desktop_steam: close_desktop_steam,
                always_close_desktop_steam,
            };
            setup(env, &name, req).unwrap_or_else(|e| blocked(&e))
        }
        Command::Login {
            name,
            resolution,
            close_sandbox_steam,
            close_desktop_steam,
            always_close_desktop_steam,
        } => {
            let req = LoginRequest {
                sandbox: name,
                resolution,
                close_sandbox_steam,
                confirm_desktop_steam: close_desktop_steam,
                always_close_desktop_steam,
            };
            login(env, req).unwrap_or_else(|e| blocked(&e))
        }
        Command::ClearOverlay { name } => body(|| {
            ops::sandboxes::clear_overlay(&env.ctx, Caller::Local, &name, &Print)?;
            println!(
                "Overlay writes of '{name}' cleared; Steam applies game updates again on the \
                 next session."
            );
            Ok(ExitCode::SUCCESS)
        }),
    }
}

/// A streamed login (`ops::play::login`), then what Moonlight adds and
/// opens.
fn login(env: &Env, req: LoginRequest) -> Result<ExitCode> {
    let sid = req.sandbox.clone();
    let started = ops::play::login(&env.ctx, Caller::Local, req, &Print)?;
    let lan = || {
        podstage_service::guards::lan_addresses(&env.ctx)
            .into_iter()
            .map(std::net::IpAddr::V4)
            .collect()
    };
    let info = ops::play::connect(
        &env.ctx,
        Caller::Local,
        ConnectRequest {
            sandbox: sid.clone(),
        },
        lan,
    )?;
    let host = info.addresses.first().unwrap_or(&info.name);
    println!(
        "Login session for '{sid}' started (container {}).",
        started.container
    );
    if moonlight_closed(env) {
        println!("{MOONLIGHT_CLOSED}");
    }
    println!(
        "Moonlight: add {host} (port {}) and open {}; Big Picture shows Steam's sign-in (a QR \
         code for the Steam Mobile App, or the on-screen keyboard).",
        info.port, info.app
    );
    println!("Afterwards: podstage session stop {sid}");
    Ok(ExitCode::SUCCESS)
}

/// A relative folder against the current one; `~` forms pass as written.
fn absolute(dir: String) -> Result<String> {
    if dir.starts_with('~') || dir.starts_with('/') {
        return Ok(dir);
    }
    let path = std::path::PathBuf::from(&dir);
    std::path::absolute(&path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| Error::io("resolve", &path, &e))
}

fn list(env: &Env) -> Result<ExitCode> {
    let list = ops::sandboxes::list(&env.ctx, Caller::Local)?;
    for s in &list.sandboxes {
        println!("{}", row(s));
    }
    Ok(ExitCode::SUCCESS)
}

/// The words the web UI and the client use for the two settings that name no
/// resolution.
const FROM_DEVICE: &str = "Automatic (from the device)";
const AT_START: &str = "Choose at the start";

fn row(s: &Sandbox) -> String {
    let res = if s.dynamic_resolution {
        FROM_DEVICE.to_owned()
    } else if s.resolution == "ask" {
        AT_START.to_owned()
    } else {
        s.resolution.clone()
    };
    let library = if s.apps.is_empty() {
        "whole library".to_owned()
    } else {
        let ids: Vec<String> = s.apps.iter().map(u32::to_string).collect();
        ids.join(",")
    };
    let state = if s.running { "running" } else { "stopped" };
    format!(
        "  {:10} {state:8} {res:27}  {library}  port={}",
        s.name.as_str(),
        s.port_base
    )
}

fn add(env: &Env, new: SandboxNew) -> Result<ExitCode> {
    let dynamic = new.dynamic_resolution != Some(false);
    let steam = new.steam != Some(false);
    let made = ops::sandboxes::add(&env.ctx, Caller::Local, new)?;
    let note = if made.resolution == "ask" {
        AT_START.to_owned()
    } else if dynamic {
        format!("{FROM_DEVICE}, otherwise {}", made.resolution)
    } else {
        made.resolution.clone()
    };
    println!(
        "Sandbox '{}' created (resolution={note}, port={}).",
        made.name, made.port_base
    );
    let next = if steam && made.login != LoginState::LoggedIn {
        format!("podstage sandbox setup {}   (first Steam login)", made.name)
    } else {
        format!("podstage session start {}", made.name)
    };
    println!("Next: {next}");
    Ok(ExitCode::SUCCESS)
}

fn edit(
    env: &Env,
    name: Sid,
    steam: bool,
    no_steam: bool,
    surface: Option<SurfaceArg>,
) -> ExitCode {
    let steam = match (steam, no_steam) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    };
    if steam.is_none() && surface.is_none() {
        return usage("nothing to change: pass --steam, --no-steam or --surface");
    }
    if steam == Some(false) && matches!(surface, Some(SurfaceArg::Bigpicture)) {
        return usage(
            "--no-steam leaves the podstage surface only; --surface bigpicture contradicts it",
        );
    }
    body(|| {
        // One write: a refusal leaves nothing changed. Without Steam the
        // podstage surface is the only one, so none is written.
        let patch = SandboxPatch {
            steam,
            surface: surface.filter(|_| steam != Some(false)).map(Surface::from),
            ..SandboxPatch::default()
        };
        ops::sandboxes::patch(&env.ctx, Caller::Local, &name, patch)?;
        println!("Sandbox '{name}' changed; applied at the next session start.");
        Ok(ExitCode::SUCCESS)
    })
}

fn remove(env: &Env, name: &Sid, data: bool, yes: bool) -> Result<ExitCode> {
    let req = SandboxDelete { delete_data: data };
    // Asked before the question, so a refused removal does not ask first.
    ops::sandboxes::check_delete(&env.ctx, Caller::Local, name, &req)?;
    if data && !yes {
        let answer = ask(&format!(
            "Delete the sandbox HOME of '{name}' (Steam login, saves, overlays)? Type the name \
             to confirm: "
        ));
        if answer != name.as_str() {
            println!("aborted");
            return Ok(ExitCode::FAILURE);
        }
    }
    ops::sandboxes::delete(&env.ctx, Caller::Local, name, req, &Print)?;
    let what = if data {
        "(including data)"
    } else {
        "(sandbox HOME kept)"
    };
    println!("Sandbox '{name}' removed {what}.");
    Ok(ExitCode::SUCCESS)
}

/// The desktop Steam on the sandbox's HOME, attached to this terminal.
fn start_steam(env: &Env, launch: &HostLoginLaunch) -> Result<()> {
    let Some((program, args)) = launch.argv.split_first() else {
        return Err(Error::new(Code::Internal, "the login names no program"));
    };
    let mut cmd = Cmd::new(program).args(args);
    for (key, value) in &launch.env {
        cmd = cmd.env(key, value);
    }
    match env.ctx.run.run_attached(&cmd, None) {
        Attached::Exited(_) => Ok(()),
        Attached::NotStarted(e) | Attached::Unwaited(e) => Err(Error::new(
            Code::Internal,
            format!("cannot run {program}: {e}"),
        )),
    }
}

fn setup(env: &Env, name: &Sid, req: HostLoginPrepare) -> Result<ExitCode> {
    let launch = ops::sandboxes::host_login_prepare(&env.ctx, Caller::Local, name, req, &Print)?;
    println!("Sign into Steam in the window that opens, then close Steam.");
    let started = start_steam(env, &launch);
    // Ends the lease also when Steam did not start.
    let finish = HostLoginFinish {
        lease: launch.lease,
    };
    let done = ops::sandboxes::host_login_finish(&env.ctx, Caller::Local, name, finish, &Print);
    started?;
    let done = done?;
    let login = match done.login {
        LoginState::None => "no Steam login",
        LoginState::Bootstrapped => "Steam set up, not logged in",
        LoginState::LoggedIn => "logged in",
        LoginState::Other(_) => "unknown",
    };
    println!("Sandbox '{}': {login}.", done.sandbox);
    Ok(ExitCode::SUCCESS)
}
