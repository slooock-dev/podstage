//! What each fix id of the doctor does: the root steps of a root fix (run
//! by nobody here), and the user part of a user fix, run in process or
//! through `ctx.run`. A fix id this module does not know is an error that
//! names it, never a fix that silently does nothing.

use std::path::PathBuf;
use std::time::Duration;

use podstage_proto::Code;

use super::pending::Opened;
use super::{Install, desktop, install_unit, refresh_entries, systemctl, udev, unit};
use crate::doctor::firewall::{self, Gaps, Tool};
use crate::doctor::{
    self, AVAHI_ENABLE, DESKTOP_REFRESH, FIREWALL_OPEN, Fix, Host, IMAGE_BUILD, IMAGE_PRUNE,
    LINGER_ENABLE, NTSYNC_LOAD, OLD_IMAGES_REMOVE, OLD_UNIT, OLD_UNIT_DISABLE, UDEV_INSTALL,
    UNIT_INSTALL,
};
use crate::error::{Error, Result};
use crate::fsx;
use crate::podman::image;
use crate::podman::prune::{self, KeptWhy, Pruned};
use crate::run::{Caller, Cmd, Ctx, Outcome, Progress};

const MDNS: &str = "5353/udp";
const NTSYNC_FILE: &str = "/etc/modules-load.d/ntsync.conf";
const REMOVE_TIMEOUT: Duration = Duration::from_secs(300);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// The root part of one fix.
pub(crate) struct RootWork {
    pub(crate) steps: Vec<Vec<String>>,
    pub(crate) opened: Option<Opened>,
    /// Staged files by role, for the setup plan.
    pub(crate) staged: Vec<(String, PathBuf)>,
}

/// The fixes that rewrite the service's own unit or the host's entries:
/// never run for a device.
pub(crate) fn own_unit(fix: Fix) -> bool {
    fix.id == UNIT_INSTALL.id || fix.id == DESKTOP_REFRESH.id
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| (*w).to_owned()).collect()
}

/// The root steps of `fix` for the check `check`, from what is true now:
/// the staged rule files, the ports the firewall closes. `Code::NothingToFix`
/// when the firewall opens everything by now.
pub(crate) fn root(ctx: &Ctx, host: &Host, check: &str, fix: Fix) -> Result<RootWork> {
    let plain = |steps| RootWork {
        steps,
        opened: None,
        staged: Vec::new(),
    };
    match fix.id {
        id if id == UDEV_INSTALL.id => {
            let staged = udev::stage(ctx, host)?;
            Ok(RootWork {
                steps: staged.install_steps(),
                opened: None,
                staged: vec![
                    ("owner".to_owned(), staged.owner_rule.clone()),
                    ("modules".to_owned(), staged.modules.clone()),
                ],
            })
        }
        id if id == FIREWALL_OPEN.id => {
            let gaps = firewall::gaps_on(ctx, host, check)?;
            Ok(RootWork {
                steps: firewall_steps(&gaps),
                opened: Some(Opened::of(&gaps)),
                staged: Vec::new(),
            })
        }
        id if id == NTSYNC_LOAD.id => {
            let staged = ctx.paths.data_dir.join("setup").join("ntsync.conf");
            fsx::write_if_changed(&staged, b"ntsync\n")?;
            Ok(RootWork {
                steps: vec![
                    vec![
                        "install".into(),
                        "-m".into(),
                        "644".into(),
                        staged.to_string_lossy().into_owned(),
                        NTSYNC_FILE.into(),
                    ],
                    words(&["modprobe", "ntsync"]),
                ],
                opened: None,
                staged: vec![("ntsync".to_owned(), staged)],
            })
        }
        id if id == AVAHI_ENABLE.id => Ok(plain(vec![words(&[
            "systemctl",
            "enable",
            "--now",
            "avahi-daemon.service",
        ])])),
        id => Err(Error::new(
            Code::Internal,
            format!("the fix {id} has no root steps"),
        )),
    }
}

fn firewall_steps(gaps: &Gaps) -> Vec<Vec<String>> {
    let ports = || {
        gaps.tcp
            .iter()
            .map(|p| format!("{p}/tcp"))
            .chain(gaps.udp.iter().map(|p| format!("{p}/udp")))
    };
    match gaps.tool {
        Tool::Firewalld => {
            let mut add = words(&["firewall-cmd", "--permanent"]);
            if gaps.mdns {
                add.push("--add-service=mdns".into());
            } else {
                add.extend(ports().map(|p| format!("--add-port={p}")));
            }
            vec![add, words(&["firewall-cmd", "--reload"])]
        }
        Tool::Ufw if gaps.mdns => vec![words(&["ufw", "allow", MDNS])],
        Tool::Ufw => ports().map(|p| words(&["ufw", "allow", &p])).collect(),
    }
}

/// The commands the user part of `fix` runs, for a plan; runs nothing but
/// the listings it names images from.
pub(crate) fn user_commands(ctx: &Ctx, fix: Fix) -> Vec<String> {
    let unit = ctx.paths.unit_name();
    match fix.id {
        id if id == UNIT_INSTALL.id => {
            let switch = match unit::wanted(ctx) {
                Ok(true) => format!("systemctl --user enable --now {unit}"),
                _ => format!("systemctl --user disable {unit}"),
            };
            vec!["systemctl --user daemon-reload".to_owned(), switch]
        }
        id if id == LINGER_ENABLE.id => vec!["loginctl enable-linger".to_owned()],
        id if id == OLD_UNIT_DISABLE.id => {
            vec![format!("systemctl --user disable --now {OLD_UNIT}")]
        }
        id if id == OLD_IMAGES_REMOVE.id => doctor::older_images(ctx)
            .unwrap_or_default()
            .iter()
            .map(|i| format!("podman image rm -- {}", i.id))
            .collect(),
        id if id == IMAGE_BUILD.id => {
            let name = ctx.paths.session_image();
            vec![format!(
                "podman build -t {name} --build-arg SRC_HASH={} --label {}={name} {}",
                image::source_hash(),
                image::IMAGE_LABEL,
                ctx.paths.data_dir.join("setup/image").display()
            )]
        }
        id if id == IMAGE_PRUNE.id => prune::superseded_builds(ctx)
            .unwrap_or_default()
            .iter()
            .map(|(id, _)| format!("podman image rm -- {id}"))
            .collect(),
        id if id == DESKTOP_REFRESH.id => {
            let mut commands = Vec::new();
            if desktop::autostart_ours(ctx).unwrap_or(false) {
                commands.push("systemctl --user daemon-reload".to_owned());
                commands.push(format!("systemctl --user enable --now {unit}"));
            }
            commands.extend(
                desktop::menu_path(&ctx.paths)
                    .and_then(|p| p.parent().map(|d| d.display().to_string()))
                    .map(|d| format!("update-desktop-database {d}")),
            );
            commands
        }
        _ => Vec::new(),
    }
}

/// Runs the user part of `fix` and returns what it did, for the person.
/// `Code::FixFailed` when it failed, `Code::BuildFailed` for a failed
/// image build; a busy lock stays `Code::Busy`.
pub(crate) fn run_user(
    ctx: &Ctx,
    caller: &Caller,
    fix: Fix,
    progress: &dyn Progress,
) -> Result<String> {
    let failed = |e: Error| match e.code {
        Code::Busy => e,
        _ => Error::new(Code::FixFailed, e.detail),
    };
    match fix.id {
        id if id == UNIT_INSTALL.id => {
            let enabled = install_unit(ctx).map_err(failed)?;
            let how = if enabled {
                "enabled"
            } else {
                "starts on demand"
            };
            Ok(format!("{} installed, {how}", ctx.paths.unit_name()))
        }
        id if id == DESKTOP_REFRESH.id => {
            let rewritten = refresh_entries(ctx, &Install::of(&ctx.paths)).map_err(failed)?;
            Ok(format!("{} entries rewritten", rewritten.len()))
        }
        id if id == LINGER_ENABLE.id => program(ctx, Cmd::new("loginctl").arg("enable-linger")),
        id if id == OLD_UNIT_DISABLE.id => systemctl(ctx, &["disable", "--now", OLD_UNIT])
            .map(|()| format!("{OLD_UNIT} disabled and stopped"))
            .map_err(|e| Error::new(Code::FixFailed, e)),
        id if id == OLD_IMAGES_REMOVE.id => remove_old_images(ctx),
        id if id == IMAGE_BUILD.id => match image::build(ctx, progress) {
            Ok(()) => Ok(format!("{} built", ctx.paths.session_image())),
            Err(e) if e.code == Code::Busy => Err(e),
            Err(e) => Err(Error::new(Code::BuildFailed, e.detail)),
        },
        id if id == IMAGE_PRUNE.id => {
            let pruned = prune::prune(ctx).map_err(failed)?;
            Ok(pruned_text(&pruned, caller))
        }
        id => Err(Error::new(
            Code::Internal,
            format!("the fix {id} has no user part"),
        )),
    }
}

/// Runs `cmd`; its output on exit 0, else `Code::FixFailed` with it.
fn program(ctx: &Ctx, cmd: Cmd) -> Result<String> {
    let cmd = cmd.timeout(CALL_TIMEOUT);
    match ctx.run.run(&cmd) {
        Outcome::Ran {
            status: 0,
            out,
            err,
            ..
        } => Ok(format!("{out}{err}").trim().to_owned()),
        Outcome::Ran {
            status, out, err, ..
        } => Err(Error::new(
            Code::FixFailed,
            format!(
                "{} failed (exit {status}): {}",
                cmd.display(),
                format!("{out}{err}").trim()
            ),
        )),
        Outcome::NoAnswer => Err(Error::new(
            Code::FixFailed,
            format!("{} gave no answer", cmd.display()),
        )),
        Outcome::NotFound => Err(Error::new(
            Code::FixFailed,
            format!("{} is not installed", cmd.display()),
        )),
    }
}

/// Removes exactly the images the check `old-images` lists, by id, one
/// call each, without force. podman's refusal (a container uses the image)
/// is reported per image, never overridden.
fn remove_old_images(ctx: &Ctx) -> Result<String> {
    let images = doctor::older_images(ctx).map_err(|why| Error::new(Code::FixFailed, why))?;
    let mut removed = 0;
    let mut refused = Vec::new();
    for old in &images {
        let cmd = Cmd::new("podman")
            .args(["image", "rm", "--", &old.id])
            .timeout(REMOVE_TIMEOUT);
        match ctx.run.run(&cmd) {
            Outcome::Ran { status: 0, .. } => removed += 1,
            Outcome::Ran { out, err, .. } => refused.push(format!(
                "{} ({}): {}",
                old.id,
                old.names.join(", "),
                format!("{out}{err}").trim()
            )),
            Outcome::NoAnswer => refused.push(format!("{}: podman gave no answer", old.id)),
            Outcome::NotFound => refused.push(format!("{}: podman is not installed", old.id)),
        }
    }
    let done = format!("{removed} image(s) of an older version removed");
    if refused.is_empty() {
        Ok(done)
    } else {
        Err(Error::new(
            Code::FixFailed,
            format!("{done}; kept: {}", refused.join("; ")),
        ))
    }
}

/// What a prune did. A device learns how many builds stay, not which
/// containers keep them: those are names of this host's podman.
fn pruned_text(pruned: &Pruned, caller: &Caller) -> String {
    let mut text = format!(
        "{} superseded build(s) removed, {} freed",
        pruned.count,
        doctor::size_text(pruned.freed)
    );
    if pruned.kept.is_empty() {
        return text;
    }
    match caller {
        Caller::Device(_) => text.push_str(&format!("; {} kept", pruned.kept.len())),
        Caller::Local => {
            let kept: Vec<String> = pruned
                .kept
                .iter()
                .map(|k| match &k.why {
                    KeptWhy::InUse { container } => format!("{} (used by {container})", k.id),
                    KeptWhy::UsersUnknown => format!("{} (its users are unknown)", k.id),
                    KeptWhy::Refused => format!("{} (podman refused)", k.id),
                })
                .collect();
            text.push_str(&format!("; kept: {}", kept.join(", ")));
        }
    }
    text
}
