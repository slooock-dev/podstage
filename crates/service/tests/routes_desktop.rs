//! What needs the host's desktop (F-SET-06, F-API-07): a root line through
//! `pkexec`, a unit of the user manager that waits for a program, Steam
//! opened on the desktop. A local caller reaches them through three local
//! routes; no route a device may call reaches any of them.

mod common;

use std::path::Path;

use common::jobs::wait_done;
use common::manage::{CONFIG, Device, ELEVATING, job_of, programs, sample, serve, serve_with};
use common::{Answer, Request, local, opts, send};
use podstage_core::ops;
use podstage_core::run::{Caller, Cmd, Outcome, Progress};
use podstage_proto::api::{FixRun, ROUTES, UninstallRequest};
use podstage_proto::contract::{Contract, check_sample};
use podstage_proto::{Code, DeviceId, Sid};
use podstage_service::Running;
use podstage_testkit::{World, covers};
use serde_json::{Value, json};

const FIX: &str = "/api/v1/doctor/fix";
const FIX_RUN: &str = "/api/v1/doctor/fix-run";
const UNINSTALL: &str = "/api/v1/uninstall";
const UNINSTALL_RUN: &str = "/api/v1/uninstall/run";
const HOST_LOGIN_RUN: &str = "/api/v1/sandboxes/stream-a/host-login/run";

fn contract() -> Contract {
    Contract::load(include_str!("../../../contracts/client-v2.json")).unwrap()
}

/// The job a local caller started, waited for, as the socket caller reads
/// it; a done job's result is checked against `object`.
fn local_job(svc: &Running, answer: &Answer, object: &str) -> Value {
    let id = job_of(answer);
    wait_done(svc.jobs(), &id);
    let job = local(svc, &Request::get(&format!("/api/v1/jobs/{id}"))).json();
    check_sample(&contract(), "Job", &job).unwrap();
    if job["state"] == "done" {
        check_sample(&contract(), object, &job["result"])
            .unwrap_or_else(|e| panic!("{object}: {e:?} {job}"));
    }
    job
}

/// `pkexec` as a line that went through prints: every item's marker with
/// status 0, read from the line it was given.
fn every_marker(cmd: &Cmd) -> Outcome {
    let line = cmd.args[2].to_string_lossy().into_owned();
    let start = line.find("@@podstage-fix-").unwrap() + "@@podstage-fix-".len();
    let nonce = &line[start..start + 8];
    let out = (0..line.matches("@@podstage-fix-").count())
        .map(|i| format!("@@podstage-fix-{nonce} {i} 0\n"))
        .collect();
    Outcome::Ran {
        status: 0,
        out,
        err: String::new(),
        truncated: false,
    }
}

/// The lines `pkexec` was given, each as `/bin/sh -c <line>`.
fn pkexec_lines(world: &World) -> Vec<String> {
    world
        .run()
        .calls()
        .iter()
        .filter(|c| c.program == "pkexec")
        .map(|c| {
            assert_eq!(c.args[..2], ["/bin/sh", "-c"]);
            c.args[2].to_string_lossy().into_owned()
        })
        .collect()
}

struct Quiet;

impl Progress for Quiet {
    fn step(&self, _line: &str) {}
}

#[test]
fn test_device_caller_is_forbidden() {
    covers!("F-SET-06", "F-API-07");
    crate::calls!(
        "setup.fix_run",
        "setup.uninstall_run",
        "sandboxes.host_login_run"
    );
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    for path in [FIX_RUN, UNINSTALL_RUN, HOST_LOGIN_RUN] {
        device.post(path, "{}").refused(403, "local_only");
    }
    // The core refuses a device as well, before it asks anything.
    let ctx = world.ctx();
    let dev = || Caller::Device(DeviceId::parse("0a1b2c3d").unwrap());
    let sid = Sid::parse("stream-a").unwrap();
    let (fix, keep) = (FixRun::default(), UninstallRequest::default());
    let refusals = [
        ops::setup::fix_run_check(&ctx, dev(), &fix).unwrap_err(),
        ops::setup::fix_run(&ctx, dev(), fix.clone(), &Quiet).unwrap_err(),
        ops::setup::uninstall_run_check(&ctx, dev(), &keep).unwrap_err(),
        ops::setup::uninstall_run(&ctx, dev(), keep.clone(), &Quiet).unwrap_err(),
        ops::sandboxes::host_login_run_check(&ctx, dev(), &sid).unwrap_err(),
        ops::sandboxes::host_login_run(&ctx, dev(), &sid, &Quiet).unwrap_err(),
    ];
    for e in refusals {
        assert_eq!(e.code, Code::LocalOnly, "{e}");
    }
    let desktop = ["pkexec", "systemd-run", "steam"];
    assert!(
        world
            .run()
            .calls()
            .iter()
            .all(|c| !desktop.iter().any(|p| c.program == *p)),
        "{:?}",
        world.run().calls()
    );
}

#[test]
fn test_a_root_fix_runs_through_pkexec_for_a_local_caller() {
    covers!("F-SET-06", "F-API-07", "T-API-21");
    crate::calls!("setup.fix", "setup.fix_run");
    let world = World::new();
    world.run().on("pkexec", [""; 0]).once().ran(
        126,
        "",
        "Error executing command as another user: Request dismissed\n",
    );
    world.run().on("pkexec", [""; 0]).answer_with(every_marker);
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let check = r#"{"check":"stream-firewall"}"#;
    for body in [check, "{}"] {
        device.post(FIX_RUN, body).refused(403, "local_only");
    }
    // The line a device copies for the check is the line pkexec runs.
    let id = job_of(&device.post(FIX, check));
    wait_done(svc.jobs(), &id);
    let fixed = sample(&device.get(&format!("/api/v1/jobs/{id}")), "Job");
    let copied = fixed["result"]["root_shell"].as_str().unwrap().to_owned();
    let job = local_job(
        &svc,
        &local(&svc, &Request::post(FIX_RUN, check)),
        "RootRun",
    );
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["code"], "dismissed", "{job}");
    let job = local_job(
        &svc,
        &local(&svc, &Request::post(FIX_RUN, check)),
        "RootRun",
    );
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["ok"], true, "{job}");
    assert_eq!(job["result"]["done"], json!(["stream-firewall"]), "{job}");
    assert_eq!(pkexec_lines(&world), [copied.clone(), copied]);
    // Without a check: the root items of fix all.
    let job = local_job(&svc, &local(&svc, &Request::post(FIX_RUN, "{}")), "RootRun");
    assert_eq!(job["state"], "done", "{job}");
    let done = job["result"]["done"].as_array().unwrap();
    assert!(done.contains(&json!("stream-firewall")), "{job}");
    // Refused before a job: a check whose fix runs without root, an id no
    // check has, and a request that names anything but a check.
    for body in [r#"{"check":"linger"}"#, r#"{"check":"nope"}"#] {
        local(&svc, &Request::post(FIX_RUN, body)).refused(400, "invalid");
    }
    local(&svc, &Request::post(FIX_RUN, r#"{"line":"id"}"#)).refused(400, "bad_json");
    assert_eq!(pkexec_lines(&world).len(), 3);
}

#[test]
fn test_the_uninstall_root_part_runs_for_a_local_caller() {
    covers!("F-SET-06", "F-SET-07");
    crate::calls!("setup.uninstall_run", "setup.uninstall");
    let world = World::new();
    // The stream port of the sandbox is open: the root part removes it.
    world
        .run()
        .on("firewall-cmd", ["--list-ports"])
        .ok("47989/tcp\n");
    let active = ["--user", "is-active"];
    world.run().on("systemctl", active).once().ok("active\n");
    world
        .run()
        .on("systemctl", active)
        .ran(3, "inactive\ninactive\n", "");
    world.run().on("pkexec", [""; 0]).answer_with(every_marker);
    programs(&world);
    let svc = serve_with(&world, CONFIG, Some("Downloads/podstage.AppImage"), opts());
    let device = Device::new(&world, &svc);
    device.post(UNINSTALL_RUN, "{}").refused(403, "local_only");
    local(&svc, &Request::post(UNINSTALL_RUN, "{}")).refused(409, "uninstall_scheduled");
    local(&svc, &Request::post(UNINSTALL_RUN, r#"{"sandboxes":true}"#)).refused(400, "invalid");
    // A confirmed sandbox the hand-off would refuse is refused before the
    // root part runs: its login lease cannot be read.
    let lease = world.paths().state_dir().join("leases/stream-a.json");
    std::fs::create_dir_all(lease.parent().unwrap()).unwrap();
    std::fs::write(&lease, "{").unwrap();
    let with = r#"{"sandboxes":true,"sandbox_ids":"stream-a"}"#;
    local(&svc, &Request::post(UNINSTALL_RUN, with)).refused(409, "sandbox_steam_open");
    assert!(pkexec_lines(&world).is_empty());
    std::fs::remove_file(&lease).unwrap();
    let run = local(&svc, &Request::post(UNINSTALL_RUN, "{}"));
    let job = local_job(&svc, &run, "RootRun");
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["ok"], true, "{job}");
    let lines = pkexec_lines(&world);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains("firewall-cmd --permanent --remove-port=47989/tcp"),
        "{}",
        lines[0]
    );
    // The hand-off after it names the same root part.
    let handoff = sample(&device.post(UNINSTALL, "{}"), "UninstallHandoff");
    let chain = handoff["root_shell"].as_str().unwrap();
    assert!(
        lines[0].starts_with(&format!("( {chain} ) 2>&1; ")),
        "{}",
        lines[0]
    );
}

/// The host login as one job for a local caller: refused without a display
/// or beside the sandbox's open Steam, else prepare, the unit, the finish.
#[test]
fn test_the_host_login_runs_as_one_job() {
    covers!("F-SBX-09", "F-SET-06");
    crate::calls!("sandboxes.host_login_run");
    let world = World::new();
    let env = ["--user", "show-environment"];
    world.run().on("systemctl", env).once().ok("DISPLAY=\n");
    world
        .run()
        .on("systemctl", env)
        .ok("WAYLAND_DISPLAY=wayland-0\n");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device.post(HOST_LOGIN_RUN, "{}").refused(403, "local_only");
    local(&svc, &Request::post(HOST_LOGIN_RUN, "{}")).refused(409, "no_display");
    let run = local(&svc, &Request::post(HOST_LOGIN_RUN, "{}"));
    let job = local_job(&svc, &run, "HostLoginDone");
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["sandbox"], "stream-a");
    assert_eq!(job["result"]["login"], "none");
    let lease = world.paths().state_dir().join("leases/stream-a.json");
    assert!(!lease.exists());
    let unit: Vec<Cmd> = world
        .run()
        .calls()
        .into_iter()
        .filter(|c| c.program == "systemd-run")
        .collect();
    assert_eq!(unit.len(), 1);
    assert!(unit[0].args.contains(&"--wait".into()), "{:?}", unit[0]);
    // The sandbox's Steam is open on the host: blocked before a job.
    let home = world.paths().data_dir.join("homes/stream-a");
    world
        .procs()
        .add_complete(40, "steam")
        .cmdline(["/usr/lib/steam/steam"])
        .environ([("HOME", home.to_str().unwrap())]);
    let answer = local(&svc, &Request::post(HOST_LOGIN_RUN, "{}"));
    answer.refused(409, "blocked");
    assert_eq!(
        answer.json()["error"]["blockers"][0]["code"],
        "sandbox_steam_open"
    );
}

/// The path of `template` with each capture filled with a value of its
/// kind.
fn filled(template: &str) -> String {
    [
        ("{sid}", "stream-a"),
        ("{game}", "example-game"),
        ("{device}", "0a1b2c3d"),
        ("{request}", "0a1b2c3d"),
        ("{job}", "1"),
        ("{index}", "0"),
        ("{slot}", "0"),
        ("{source}", "steam"),
    ]
    .iter()
    .fold(template.to_owned(), |path, (capture, value)| {
        path.replace(capture, value)
    })
}

#[test]
fn test_no_device_route_reaches_a_desktop_program() {
    covers!("F-SET-06", "F-API-07");
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\n", "");
    // Answered, so a call is recorded and judged below rather than failing
    // where it is made.
    for program in ["pkexec", "steam", "xdg-open", "journalctl"] {
        world.run().on(program, [""; 0]).ok("");
    }
    programs(&world);
    let svc = serve_with(&world, CONFIG, Some("Downloads/podstage.AppImage"), opts());
    let device = Device::new(&world, &svc);
    // The sandbox's delete, and the two routes that end this device's
    // session, go last.
    let last = ["sandboxes.delete", "devices.revoke", "auth.logout"];
    let mut routes: Vec<_> = ROUTES.iter().filter(|r| !last.contains(&r.id)).collect();
    routes.extend(ROUTES.iter().filter(|r| last.contains(&r.id)));
    let mut answered = Vec::new();
    for route in routes {
        let path = filled(route.path);
        let method = route.method.as_str();
        let mut req = Request::new(method, &path);
        if method != "GET" {
            let body: &[u8] = match route.id {
                "setup.fix" => br#"{"check":"stream-firewall"}"#,
                _ => b"{}",
            };
            req = req.header("Content-Type", "application/json").body(body);
        }
        let answer = send(&svc, &req.bearer(&device.token));
        if route.caller.refuses_devices() {
            assert_eq!(answer.status, 403, "{}: {answer:?}", route.id);
            assert_eq!(answer.code(), "local_only", "{}", route.id);
            continue;
        }
        if answer.status < 300 {
            answered.push(route.id);
        }
        if answer.status == 202
            && let Some(id) = answer.json()["job"].as_str()
        {
            wait_done(svc.jobs(), id);
        }
    }
    // The walk got past the doors: the routes that hand a device a root
    // line ran.
    for id in [
        "setup.fix",
        "setup.fix_all",
        "setup.plan_run",
        "setup.uninstall",
    ] {
        assert!(answered.contains(&id), "{id}: {answered:?}");
    }
    for call in world.run().calls() {
        let program = Path::new(&call.program)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let args: Vec<String> = call
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let line = call.display();
        assert!(!ELEVATING.contains(&program.as_str()), "{line}");
        assert!(program != "xdg-open", "{line}");
        // The desktop Steam may be asked to close; none is started.
        assert!(program != "steam" || args == ["-shutdown"], "{line}");
        // The uninstall's hand-off is the one unit a device schedules.
        if program == "systemd-run" {
            assert!(
                args.iter()
                    .any(|a| a.starts_with("--unit=podstage-uninstall"))
                    && !args.iter().any(|a| a == "--wait"),
                "{line}"
            );
        }
    }
}
