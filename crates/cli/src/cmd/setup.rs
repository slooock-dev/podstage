//! `podstage setup`: the guided host steps. Nothing runs with elevated
//! rights: the root part is printed to be run by hand.

use std::process::ExitCode;

use podstage_core::error::Result;
use podstage_core::ops;
use podstage_core::run::{Caller, Ctx};
use podstage_core::setup;
use podstage_core::setup::shell::quote;
use podstage_proto::api::{
    Applied, AppliedRequest, CheckStatus, DoctorCheck, FixAll, LoginStart, SetupPlan,
};

use super::{Env, Quiet, colour, doctor, run as body};

/// The arguments of `setup`.
#[derive(clap::Args)]
pub struct Args {
    /// Record the printed firewall fixes as applied.
    #[arg(long, conflicts_with = "fix_all")]
    applied: bool,
    /// Run the user fixes and print the root ones as one sudo line.
    #[arg(long)]
    fix_all: bool,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        if args.fix_all {
            fix_all(env)
        } else {
            guided(env, args.applied, &System)
        }
    })
}

fn fix_all(env: &Env) -> Result<ExitCode> {
    let res = ops::setup::fix_all(&env.ctx, Caller::Local, &Quiet)?;
    print_fixes(&res);
    Ok(if res.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn print_fixes(res: &FixAll) {
    for name in &res.done {
        println!("{}", colour(&format!("fixed: {name}"), "32"));
    }
    for (name, why) in &res.failed {
        println!("{}", colour(&format!("failed: {name}: {why}"), "31"));
    }
    for (name, why) in &res.skipped {
        println!("skipped: {name} ({why})");
    }
    if let Some(line) = &res.root_shell {
        let names: Vec<&str> = res
            .root
            .iter()
            .flat_map(|r| r.checks.iter().map(String::as_str))
            .collect();
        let head = format!(
            "Run this as your user to finish (root steps: {}):",
            names.join(", ")
        );
        println!("{}", colour(&head, "1"));
        println!("  sudo sh -c {}", quote(line));
        println!("Then verify with: podstage doctor");
    } else if res.done.is_empty() && res.failed.is_empty() && res.skipped.is_empty() {
        println!("{}", colour("Nothing to fix.", "32"));
    }
}

/// The checks `--applied` records: the ones whose fix is marked by hand and
/// that still ask for it.
fn by_hand(checks: &[DoctorCheck]) -> Vec<&str> {
    checks
        .iter()
        .filter(|c| c.fix_by_hand && matches!(c.status, CheckStatus::Warn | CheckStatus::Fail))
        .map(|c| c.id.as_str())
        .collect()
}

/// The two calls of the guided setup that read the host's files. A test
/// answers them from a host tree of its own.
trait HostSteps {
    fn plan(&self, ctx: &Ctx) -> Result<SetupPlan>;
    fn applied(&self, ctx: &Ctx, req: AppliedRequest) -> Result<Applied>;
}

struct System;

impl HostSteps for System {
    fn plan(&self, ctx: &Ctx) -> Result<SetupPlan> {
        ops::setup::plan(ctx, Caller::Local, &Quiet)
    }

    fn applied(&self, ctx: &Ctx, req: AppliedRequest) -> Result<Applied> {
        ops::setup::applied(ctx, Caller::Local, req)
    }
}

fn guided(env: &Env, applied: bool, host: &dyn HostSteps) -> Result<ExitCode> {
    // Every surface starts the unit on demand, so setup installs it.
    if let Err(e) = setup::install_unit(&env.ctx) {
        eprintln!("Web service not set up: {}", e.detail);
    }
    doctor::old_config_note(env);
    let plan = host.plan(&env.ctx)?;
    doctor::render(&plan.checks, "podstage setup: preflight");
    println!();
    if !plan.staged.is_empty() {
        println!("Host udev rules (review them, then install):");
        for (role, path) in &plan.staged {
            println!("  {role}: {path}");
        }
        println!();
    }
    let login = ops::settings::get(&env.ctx, Caller::Local)?.app.login_start;
    if login == LoginStart::Off {
        println!("Start at login: podstage desktop autostart tray");
        println!();
    }
    let pending = by_hand(&plan.checks);
    if applied && !pending.is_empty() {
        for check in &pending {
            let req = AppliedRequest {
                check: Some((*check).to_owned()),
                output: None,
            };
            host.applied(&env.ctx, req)?;
        }
        println!(
            "{}",
            colour(
                &format!("Recorded as applied: {}.", pending.join(", ")),
                "32"
            )
        );
        return Ok(ExitCode::SUCCESS);
    }
    if plan.commands.is_empty() {
        if plan.checks.iter().any(|c| c.status == CheckStatus::Fail) {
            println!("No command to run; the failed checks above need a step of their own.");
        } else {
            println!("{}", colour("Everything is set up; nothing to do.", "32"));
        }
        return Ok(ExitCode::SUCCESS);
    }
    println!("{}", colour("Run these commands to finish setup:", "1"));
    for command in &plan.commands {
        println!("  {command}");
    }
    println!();
    println!("Then verify with: podstage doctor");
    if !pending.is_empty() {
        println!(
            "The firewall keeps its rule list root-only: after running them, `podstage setup \
             --applied` records them so the doctor stops asking."
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_core::doctor::{self as checks, Host};
    use podstage_core::setup::fix;
    use podstage_proto::api::CheckGroup;
    use podstage_testkit::{World, covers};
    use std::fs;

    /// A host tree with ufw on and a rule list only root reads.
    struct Ufw(Host);

    impl HostSteps for Ufw {
        fn plan(&self, ctx: &Ctx) -> Result<SetupPlan> {
            // Only the firewall checks: nothing else is under test.
            let rows = ["stream-firewall", "web-firewall", "mdns-firewall"]
                .iter()
                .map(|id| checks::run_on(ctx, &self.0, id))
                .collect::<Result<Vec<_>>>()?;
            let report = checks::Report { rows, finished: 0 };
            fix::setup_plan(ctx, &self.0, &report)
        }

        fn applied(&self, ctx: &Ctx, req: AppliedRequest) -> Result<Applied> {
            fix::applied(ctx, &self.0, &req)
        }
    }

    #[test]
    fn test_setup_applied_records_the_firewall_fixes_for_the_doctor() {
        covers!("T-CLI-07", "F-CLI-02");
        let w = World::new();
        w.config("schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n");
        w.run().on("id", ["-un"]).ok("player_one\n");
        w.run().on("firewall-cmd", [""; 0]).not_found();
        let root = w.root().join("host");
        for (file, text) in [("usr/sbin/ufw", ""), ("etc/ufw/ufw.conf", "ENABLED=yes\n")] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let env = Env {
            ctx: w.ctx(),
            interrupt: Default::default(),
        };
        let host = Ufw(Host::under(&root));
        let asking = by_hand(&host.plan(&env.ctx).unwrap().checks).join(",");
        assert!(asking.contains("stream-firewall"), "{asking}");

        let _ = guided(&env, true, &host).unwrap();

        let record = fs::read_to_string(env.ctx.paths.data_dir.join("ufw-fix.json")).unwrap();
        assert!(record.contains("47989/tcp"), "{record}");
        assert_eq!(by_hand(&host.plan(&env.ctx).unwrap().checks), [""; 0]);
    }

    #[test]
    fn test_applied_picks_the_checks_marked_by_hand() {
        covers!("F-CLI-02");
        let check = |id: &str, status, by_hand| DoctorCheck {
            id: id.to_owned(),
            group: CheckGroup::Host,
            name: id.to_owned(),
            status,
            detail: String::new(),
            fix: None,
            fix_root: false,
            fix_all: false,
            fix_by_hand: by_hand,
        };
        let checks = [
            check("firewall_a", CheckStatus::Warn, true),
            check("firewall_b", CheckStatus::Fail, true),
            check("firewall_c", CheckStatus::Ok, true),
            check("udev", CheckStatus::Fail, false),
        ];
        assert_eq!(by_hand(&checks), ["firewall_a", "firewall_b"]);
    }
}
