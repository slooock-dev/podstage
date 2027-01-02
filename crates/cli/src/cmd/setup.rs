//! `podstage setup`: the guided host steps. Nothing runs with elevated
//! rights: the root part is printed to be run by hand.

use std::io::IsTerminal;
use std::process::ExitCode;

use podstage_core::doctor::{Host, fix_by_hand, has_desktop};
use podstage_core::error::Result;
use podstage_core::ops;
use podstage_core::run::{Caller, Ctx};
use podstage_core::setup;
use podstage_core::setup::shell::quote;
use podstage_proto::api::{
    Applied, AppliedRequest, CheckStatus, DoctorCheck, FixAll, FixRequest, FixResult, LoginStart,
    RootItem, SetupPlan,
};

use super::{Env, Print, Quiet, ask, colour, doctor, run as body};

/// The arguments of `setup`.
#[derive(clap::Args)]
pub struct Args {
    /// Record the printed firewall fixes as applied.
    #[arg(long, conflicts_with = "fix_all")]
    applied: bool,
    /// Run the user fixes and print the root ones as one sudo line.
    #[arg(long)]
    fix_all: bool,
    /// Download NVIDIA's graphics libraries from NVIDIA without a question,
    /// for a host whose driver came without them.
    // Hidden: `podstage setup` names it on the one host it is for.
    #[arg(long, hide = true, conflicts_with_all = ["fix_all", "applied"])]
    nvidia_graphics: bool,
}

pub fn run(env: &Env, args: Args) -> ExitCode {
    body(|| {
        if args.fix_all {
            fix_all(env)
        } else if args.nvidia_graphics {
            println!("{NVIDIA_TERMS}");
            fetch_nvidia(env, &System)?;
            Ok(ExitCode::SUCCESS)
        } else {
            let answer = |question: &str| match std::io::stdin().is_terminal() {
                true => ask(question),
                false => String::new(),
            };
            guided(env, args.applied, &System, &answer)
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
    if !res.root.is_empty() {
        let names: Vec<&str> = res
            .root
            .iter()
            .flat_map(|r| r.checks.iter().map(String::as_str))
            .collect();
        let head = format!(
            "Run this line to finish; it asks for your password ({}):",
            names.join(", ")
        );
        println!("{}", colour(&head, "1"));
        println!("  {}", root_line(&res.root));
        println!("Then verify with: podstage doctor");
        if names.iter().any(|check| fix_by_hand(check)) {
            println!(
                "Where the doctor cannot look into the firewall, record it then with: \
                 podstage setup --applied"
            );
        }
    } else if res.done.is_empty() && res.failed.is_empty() && res.skipped.is_empty() {
        println!("{}", colour("Nothing to fix.", "32"));
    }
}

/// The root part as one line for a person: each item a chain of its own,
/// so a failed one does not stop the next. The core's `root_shell` is not
/// for reading: it prints a mark after each item, for a caller that reads
/// them back.
fn root_line(items: &[RootItem]) -> String {
    let chain = |item: &RootItem| {
        let steps = item.commands.iter();
        let bare: Vec<&str> = steps
            .map(|c| c.strip_prefix("sudo ").unwrap_or(c))
            .collect();
        format!("( {} )", bare.join(" && "))
    };
    let all: Vec<String> = items.iter().map(chain).collect();
    format!("sudo sh -c {}", quote(&all.join("; ")))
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

/// The doctor's check of NVIDIA's graphics part. Its row exists only on a
/// host whose driver came without the part.
const NVIDIA_CHECK: &str = "nvidia-graphics";

/// What the step does and whose licence applies, before the question. The
/// web UI's step says the same (`web/js/manage/setup_checks.mjs`).
const NVIDIA_TERMS: &str = "\
NVIDIA graphics part: this host's NVIDIA driver came without libraries that a
session needs. podstage can fetch them: it downloads NVIDIA's installer from
NVIDIA (about 550 MB) and keeps the libraries in its own folder (about 660 MB).
Nothing is installed on the system. After a driver update podstage fetches the
matching version by itself.
NVIDIA's driver licence applies:
  https://www.nvidia.com/en-us/drivers/nvidia-license/linux/";

/// Whether the owner agrees to the download; only asked where the row
/// offers it. Anything but a yes, a closed input included, is no.
fn agrees(checks: &[DoctorCheck], answer: &dyn Fn(&str) -> String) -> bool {
    let offered =
        |c: &DoctorCheck| c.id == NVIDIA_CHECK && c.fix.is_some() && c.status != CheckStatus::Ok;
    if !checks.iter().any(offered) {
        return false;
    }
    println!("{NVIDIA_TERMS}");
    let yes = answer("Type 'yes' to agree and download: ").eq_ignore_ascii_case("yes");
    println!();
    if !yes {
        println!("Not fetched. To agree and download later: {NVIDIA_LATER}");
        println!();
    }
    yes
}

/// Agrees without a question: also the way of a shell without a terminal.
const NVIDIA_LATER: &str = "podstage setup --nvidia-graphics";

/// The tray's autostart is offered where it is off and there is a desktop
/// to log in to.
fn offers_autostart(login: LoginStart, desktop: bool) -> bool {
    login == LoginStart::Off && desktop
}

fn fetch_nvidia(env: &Env, host: &dyn HostSteps) -> Result<()> {
    let done = host.fix(&env.ctx, NVIDIA_CHECK)?;
    println!("{}", colour(&done.output, "32"));
    Ok(())
}

/// The calls of the guided setup that read the host's files. A test
/// answers them from a host tree of its own.
trait HostSteps {
    fn plan(&self, ctx: &Ctx) -> Result<SetupPlan>;
    fn applied(&self, ctx: &Ctx, req: AppliedRequest) -> Result<Applied>;
    fn fix(&self, ctx: &Ctx, check: &str) -> Result<FixResult>;
    fn desktop(&self) -> bool;
}

struct System;

impl HostSteps for System {
    fn plan(&self, ctx: &Ctx) -> Result<SetupPlan> {
        ops::setup::plan(ctx, Caller::Local, &Quiet)
    }

    fn applied(&self, ctx: &Ctx, req: AppliedRequest) -> Result<Applied> {
        ops::setup::applied(ctx, Caller::Local, req)
    }

    fn fix(&self, ctx: &Ctx, check: &str) -> Result<FixResult> {
        let req = FixRequest {
            check: check.to_owned(),
        };
        ops::setup::fix(ctx, Caller::Local, req, &Print)
    }

    fn desktop(&self) -> bool {
        has_desktop(&Host::system())
    }
}

fn guided(
    env: &Env,
    applied: bool,
    host: &dyn HostSteps,
    answer: &dyn Fn(&str) -> String,
) -> Result<ExitCode> {
    // Every surface starts the unit on demand, so setup installs it.
    if let Err(e) = setup::install_unit(&env.ctx) {
        eprintln!("Web service not set up: {}", e.detail);
    }
    doctor::old_config_note(env);
    let mut plan = host.plan(&env.ctx)?;
    doctor::render(&plan.checks, "podstage setup: preflight");
    println!();
    if !applied && agrees(&plan.checks, answer) {
        // The rest of setup goes on without it; its command stays listed.
        match fetch_nvidia(env, host) {
            Ok(()) => plan = host.plan(&env.ctx)?,
            Err(e) => eprintln!("{}", colour(&format!("Not fetched: {}", e.detail), "31")),
        }
        println!();
    }
    if !plan.staged.is_empty() {
        println!("Host udev rules (review them, then install):");
        for (role, path) in &plan.staged {
            println!("  {role}: {path}");
        }
        println!();
    }
    let login = ops::settings::get(&env.ctx, Caller::Local)?.app.login_start;
    if offers_autostart(login, host.desktop()) {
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
    use podstage_core::doctor as checks;
    use podstage_core::error::Error;
    use podstage_core::setup::fix;
    use podstage_proto::Code;
    use podstage_proto::api::CheckGroup;
    use podstage_testkit::{World, covers};
    use std::cell::Cell;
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

        fn fix(&self, _: &Ctx, check: &str) -> Result<FixResult> {
            panic!("no fix is asked: {check}")
        }

        fn desktop(&self) -> bool {
            has_desktop(&self.0)
        }
    }

    /// Setup on a host whose rows are `checks`; the calls of the fix, and
    /// what it answers.
    struct Rows {
        checks: Vec<DoctorCheck>,
        works: bool,
        fetched: Cell<u32>,
    }

    impl HostSteps for Rows {
        fn plan(&self, _: &Ctx) -> Result<SetupPlan> {
            Ok(SetupPlan {
                checks: self.checks.clone(),
                commands: Vec::new(),
                root_shell: None,
                staged: Default::default(),
                finished: 0,
            })
        }

        fn applied(&self, _: &Ctx, _: AppliedRequest) -> Result<Applied> {
            panic!("nothing is applied")
        }

        fn fix(&self, _: &Ctx, check: &str) -> Result<FixResult> {
            self.fetched.set(self.fetched.get() + 1);
            if !self.works {
                return Err(Error::new(Code::FixFailed, "no network"));
            }
            Ok(FixResult {
                check: check.to_owned(),
                done: true,
                output: "fetched".to_owned(),
                root_shell: None,
            })
        }

        fn desktop(&self) -> bool {
            false
        }
    }

    fn nvidia_row(status: CheckStatus) -> DoctorCheck {
        DoctorCheck {
            id: NVIDIA_CHECK.to_owned(),
            group: CheckGroup::Host,
            name: "nvidia graphics".to_owned(),
            status,
            detail: String::new(),
            fix: (status != CheckStatus::Ok).then(|| "nvidia.fetch".to_owned()),
            fix_root: false,
            fix_all: false,
            fix_by_hand: false,
        }
    }

    /// Only a typed yes downloads, only where the row is offered; a fetch
    /// that fails leaves the rest of setup.
    #[test]
    fn test_setup_asks_before_it_fetches_nvidias_part() {
        covers!("F-SET-14", "F-CLI-02");
        let w = World::new();
        w.run().on("systemctl", ["--user"]).ok("");
        let env = Env {
            ctx: w.ctx(),
            interrupt: Default::default(),
        };
        let fail = || vec![nvidia_row(CheckStatus::Fail)];
        let cases = [
            (fail(), "yes", 1, 1),
            (fail(), "YES", 1, 1),
            (vec![nvidia_row(CheckStatus::Warn)], "yes", 1, 1),
            (fail(), "y", 1, 0),
            (fail(), "", 1, 0),
            (vec![nvidia_row(CheckStatus::Ok)], "yes", 0, 0),
            (Vec::new(), "yes", 0, 0),
        ];
        for (checks, said, asked, fetched) in cases {
            for works in [true, false] {
                let host = Rows {
                    checks: checks.clone(),
                    works,
                    fetched: Cell::new(0),
                };
                let questions = Cell::new(0);
                let answer = |_: &str| {
                    questions.set(questions.get() + 1);
                    said.to_owned()
                };
                let _ = guided(&env, false, &host, &answer).unwrap();
                assert_eq!(questions.get(), asked, "{said:?}");
                assert_eq!(host.fetched.get(), fetched, "{said:?}");
            }
        }
        assert!(NVIDIA_TERMS.contains(podstage_core::setup::nvidia::LICENCE_URL));
        // The help of a host that has the part names none.
        let mut help = <Args as clap::Args>::augment_args(clap::Command::new("setup"));
        assert!(!help.render_long_help().to_string().contains("nvidia"));
        // What a no is told to run is a command there is.
        let words = NVIDIA_LATER.split(' ').skip(1);
        assert!(help.try_get_matches_from(words).is_ok());
    }

    #[test]
    fn test_a_host_without_a_desktop_is_offered_no_autostart() {
        covers!("F-CLI-02");
        let w = World::new();
        let host = Host::under(&w.root().join("host"));
        assert!(!offers_autostart(LoginStart::Off, has_desktop(&host)));
        let sessions = host.path("/usr/share/wayland-sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::write(sessions.join("a.desktop"), "").unwrap();
        assert!(offers_autostart(LoginStart::Off, has_desktop(&host)));
        assert!(!offers_autostart(LoginStart::Tray, has_desktop(&host)));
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

        let _ = guided(&env, true, &host, &|q| panic!("asked: {q}")).unwrap();

        let record = fs::read_to_string(env.ctx.paths.data_dir.join("ufw-fix.json")).unwrap();
        assert!(record.contains("47989/tcp"), "{record}");
        assert_eq!(by_hand(&host.plan(&env.ctx).unwrap().checks), [""; 0]);
    }

    /// The line is for a person: every item in it, also after one that
    /// failed, and none of the marks a root part run by podstage prints.
    #[test]
    fn test_the_root_line_is_plain_shell() {
        covers!("F-CLI-02");
        let item = |commands: &[&str]| RootItem {
            checks: vec!["a".to_owned()],
            commands: commands.iter().map(|c| c.to_string()).collect(),
        };
        let items = [
            item(&["sudo udevadm control --reload", "sudo sh -c 'a || true'"]),
            item(&["sudo firewall-cmd --reload"]),
        ];
        assert_eq!(
            root_line(&items),
            "sudo sh -c '( udevadm control --reload && sh -c '\"'\"'a || true'\"'\"' ); \
             ( firewall-cmd --reload )'"
        );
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
