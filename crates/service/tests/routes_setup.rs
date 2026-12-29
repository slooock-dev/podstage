//! The setup routes: doctor, plan, fixes, the image, the update check and
//! the uninstall.

mod common;

use std::fs;

use common::jobs::{held, spec, wait_done};
use common::manage::{
    CONFIG, Device, ELEVATING, job_of, programs, running, sample, serve, serve_with,
};
use common::{Request, local, opts, send};
use podstage_core::locks;
use podstage_proto::Code;
use podstage_proto::api::{JobState, ROUTES};
use podstage_service::Running;
use podstage_testkit::{World, covers, wait};
use serde_json::{Value, json};

const DOCTOR: &str = "/api/v1/doctor";
const PLAN: &str = "/api/v1/setup/plan";
const FIX: &str = "/api/v1/doctor/fix";
const FIX_ALL: &str = "/api/v1/doctor/fix-all";
const APPLIED: &str = "/api/v1/doctor/applied";
const BUILD: &str = "/api/v1/image/build";
const PRUNE: &str = "/api/v1/image/prune";
const UPDATE: &str = "/api/v1/update";
const UNINSTALL: &str = "/api/v1/uninstall";

/// The job of a POST, waited for; its result is checked against `object`.
fn run_job(svc: &Running, device: &Device, path: &str, body: &str, object: &str) -> Value {
    let id = job_of(&device.post(path, body));
    let done = wait_done(svc.jobs(), &id);
    assert_eq!(done.state, JobState::Done, "{done:?}");
    let answer = device.get(&format!("/api/v1/jobs/{id}"));
    let job = sample(&answer, "Job");
    let contract =
        podstage_proto::contract::Contract::load(include_str!("../../../contracts/client-v2.json"))
            .unwrap();
    podstage_proto::contract::check_sample(&contract, object, &job["result"])
        .unwrap_or_else(|e| panic!("{object}: {e:?} {job}"));
    job["result"].clone()
}

#[test]
fn test_caller_classes_of_the_setup_routes() {
    covers!("F-API-07");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    for route in ROUTES.iter().filter(|r| r.id.starts_with("setup.")) {
        let mut req = Request::new(route.method.as_str(), route.path);
        if route.method.as_str() != "GET" {
            req = req.header("Content-Type", "application/json").body(b"{}");
        }
        send(&svc, &req).refused(401, "unauthorized");
    }
}

#[test]
fn test_doctor_and_plan_are_jobs_whose_last_answer_is_read() {
    crate::calls!(
        "setup.doctor_run",
        "setup.doctor",
        "setup.plan_run",
        "setup.plan"
    );
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device.get(DOCTOR).refused(404, "not_found");
    device.get(PLAN).refused(404, "not_found");
    let report = run_job(&svc, &device, DOCTOR, "{}", "DoctorReport");
    assert_eq!(sample(&device.get(DOCTOR), "DoctorReport"), report);
    assert!(report["checks"].as_array().is_some_and(|c| !c.is_empty()));
    let plan = run_job(&svc, &device, PLAN, "{}", "SetupPlan");
    assert_eq!(sample(&device.get(PLAN), "SetupPlan"), plan);
    device.post(DOCTOR, r#"{"x":1}"#).refused(400, "bad_json");

    let (id, release) = held(svc.jobs(), spec("setup.doctor_run", None));
    for path in [DOCTOR, PLAN] {
        let busy = device.post(path, "{}");
        busy.refused(409, "busy");
        assert_eq!(busy.json()["error"]["job"], json!(id));
    }
    drop(release);
    wait_done(svc.jobs(), &id);
}

#[test]
fn test_maintenance_routes_are_busy_while_the_lane_is_held() {
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let (id, release) = held(svc.jobs(), spec("setup.fix_all", None));
    for (path, body) in [
        (FIX, r#"{"check":"stream-firewall"}"#),
        (FIX_ALL, "{}"),
        (BUILD, "{}"),
        (PRUNE, "{}"),
    ] {
        let busy = device.post(path, body);
        busy.refused(409, "busy");
        assert_eq!(busy.json()["error"]["job"], json!(id), "{path}");
    }
    drop(release);
    wait_done(svc.jobs(), &id);
}

#[test]
fn test_a_root_fix_answers_the_line_to_copy() {
    covers!("F-API-07", "T-API-21");
    crate::calls!("setup.fix_plan", "setup.fix", "setup.fix_all");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let plan = sample(
        &device.get(&format!("{FIX}?check=stream-firewall")),
        "FixPlan",
    );
    assert_eq!(plan["root"], true);
    assert!(plan["root_shell"].is_string());
    let result = run_job(
        &svc,
        &device,
        FIX,
        r#"{"check":"stream-firewall"}"#,
        "FixResult",
    );
    assert_eq!(result["done"], false);
    assert!(result["root_shell"].is_string());
    let all = run_job(&svc, &device, FIX_ALL, "{}", "FixAll");
    assert!(all["root_shell"].is_string());
}

#[test]
fn test_fix_refusals() {
    covers!("T-API-21", "F-API-07");
    let world = World::new();
    world.run().on("loginctl", [""; 0]).ok("Linger=yes\n");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    for check in ["unit", "desktop-entries"] {
        device
            .post(FIX, &format!(r#"{{"check":"{check}"}}"#))
            .refused(409, "own_unit");
    }
    device
        .post(FIX, r#"{"check":"linger"}"#)
        .refused(409, "nothing_to_fix");
    device
        .get(&format!("{FIX}?check=linger"))
        .refused(409, "nothing_to_fix");
    device
        .post(FIX, r#"{"check":"nope"}"#)
        .refused(400, "invalid");
    device.get(FIX).refused(400, "invalid");
    device
        .get(&format!("{FIX}?check=linger&more=1"))
        .refused(400, "invalid");
}

#[test]
fn test_applied_marks_checks() {
    crate::calls!("setup.applied");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    sample(&device.post(APPLIED, r#"{"output":""}"#), "Applied");
    device.post(APPLIED, "{}").refused(400, "invalid");
}

#[test]
fn test_the_image_is_built_and_a_failed_build_says_so() {
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    run_job(&svc, &device, BUILD, "{}", "ImageBuilt");

    let world = World::new();
    world.run().on("podman", ["build"]).ran(1, "", "no space");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let id = job_of(&device.post(BUILD, "{}"));
    let done = wait_done(svc.jobs(), &id);
    assert_eq!(done.code, Some(Code::BuildFailed), "{done:?}");
}

#[test]
fn test_images_are_pruned_unless_a_session_runs() {
    crate::calls!("setup.image_prune");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let pruned = run_job(&svc, &device, PRUNE, "{}", "Pruned");
    assert_eq!(pruned["count"], 0);

    let world = World::new();
    running(&world, "podstage-session-stream-a", Some("stream-a"));
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let answer = device.post(PRUNE, "{}");
    answer.refused(409, "session_running");
    assert_eq!(answer.json()["error"]["sandboxes"], json!(["stream-a"]));

    let world = World::new();
    world.run().on("podman", ["ps"]).no_answer();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device.post(PRUNE, "{}").refused(409, "no_answer");
}

#[test]
fn test_the_update_check_is_a_post() {
    covers!("T-API-22");
    crate::calls!("setup.update", "settings.get");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device.get(UPDATE).refused(405, "method_not_allowed");
    assert!(!asked_the_release_server(&world));
    // Nothing else asks it.
    sample(&device.get("/api/v1/settings"), "Settings");
    run_job(&svc, &device, DOCTOR, "{}", "DoctorReport");
    assert!(!asked_the_release_server(&world));
    let info = sample(&device.post(UPDATE, "{}"), "UpdateInfo");
    assert_eq!(info["newer"], true);
    assert!(asked_the_release_server(&world));

    let world = World::new();
    world.run().on("curl", [""; 0]).not_found();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device.post(UPDATE, "{}").refused(502, "update_failed");
}

fn asked_the_release_server(world: &World) -> bool {
    world.run().calls().iter().any(|c| c.program == "curl")
}

fn scheduled(world: &World) -> bool {
    world
        .run()
        .calls()
        .iter()
        .any(|c| c.program == "systemd-run")
}

#[test]
fn test_uninstall_answers_the_commands_before_any_removal() {
    covers!("F-API-06", "T-API-20", "F-API-07");
    crate::calls!("setup.uninstall_inventory", "setup.uninstall");
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\n", "");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    sample(&device.get(UNINSTALL), "UninstallInventory");
    sample(
        &device.get(&format!(
            "{UNINSTALL}?sandboxes=true&shared=false&sandbox_ids=stream-a"
        )),
        "UninstallInventory",
    );
    for bad in ["shared=yes", "sandbox_ids=a%20b", "nope=1"] {
        device
            .get(&format!("{UNINSTALL}?{bad}"))
            .refused(400, "invalid");
    }
    let answer = sample(&device.post(UNINSTALL, "{}"), "UninstallHandoff");
    assert!(answer["commands"].is_array());
    assert!(scheduled(&world));
    // The data is where it was: the transient unit removes, not the route.
    assert!(world.paths().config_file().is_file());
}

#[test]
fn test_uninstall_refusals() {
    covers!("F-API-06", "T-API-20");
    // A second one.
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "is-active"])
        .ok("active\n");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device
        .post(UNINSTALL, "{}")
        .refused(409, "uninstall_scheduled");
    device
        .post(UNINSTALL, r#"{"sandboxes":true}"#)
        .refused(400, "invalid");
    assert!(!scheduled(&world));

    // A job runs.
    let (id, release) = held(svc.jobs(), spec("setup.fix_all", None));
    // The job's thread takes the jobs lock after the start answered.
    wait::until("the job takes the lock", || locks::jobs_busy(&world.ctx()));
    device.post(UNINSTALL, "{}").refused(409, "busy");
    drop(release);
    wait_done(svc.jobs(), &id);

    let failed = World::new();
    failed
        .run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\n", "");
    failed.run().on("systemd-run", [""; 0]).ran(1, "", "no");
    programs(&failed);
    let svc = serve(&failed);
    Device::new(&failed, &svc)
        .post(UNINSTALL, "{}")
        .refused(500, "handoff_failed");

    // A start under way; a session that runs does not refuse, the run
    // stops it.
    let session = World::new();
    programs(&session);
    let svc = serve(&session);
    let _start = session_lock(&session, "stream-a");
    Device::new(&session, &svc)
        .post(UNINSTALL, "{}")
        .refused(409, "session_running");

    let other = World::new();
    running(&other, "podstage-runtime", None);
    programs(&other);
    let svc = serve(&other);
    Device::new(&other, &svc)
        .post(UNINSTALL, r#"{"shared":true}"#)
        .refused(409, "other_session");

    let silent = World::new();
    silent.run().on("podman", ["ps"]).no_answer();
    programs(&silent);
    let svc = serve(&silent);
    Device::new(&silent, &svc)
        .post(UNINSTALL, "{}")
        .refused(409, "no_answer");

    // Steam of the sandbox may run: its login lease cannot be read.
    let open = World::new();
    open.run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\n", "");
    programs(&open);
    let sid = podstage_proto::Sid::parse("stream-a").unwrap();
    let lease = podstage_core::lease::path(&open.ctx(), &sid);
    fs::create_dir_all(lease.parent().unwrap()).unwrap();
    fs::write(&lease, "{").unwrap();
    open.sandbox("stream-a");
    // The process list does not read: the sandbox's Steam may run, so the
    // service start keeps the lease.
    open.procs().fail_listing(true);
    let svc = serve(&open);
    let answer =
        Device::new(&open, &svc).post(UNINSTALL, r#"{"sandboxes":true,"sandbox_ids":"stream-a"}"#);
    answer.refused(409, "sandbox_steam_open");
    assert_eq!(answer.json()["error"]["sandboxes"], json!(["stream-a"]));
}

#[test]
fn test_no_route_of_v2_calls_pkexec() {
    covers!("F-API-07", "T-API-21");
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\n", "");
    programs(&world);
    let svc = serve_with(&world, CONFIG, Some("Downloads/podstage.AppImage"), opts());
    let device = Device::new(&world, &svc);
    for path in [DOCTOR, PLAN, FIX_ALL, BUILD, PRUNE] {
        let id = job_of(&device.post(path, "{}"));
        wait_done(svc.jobs(), &id);
    }
    // Each call is answered by its route, a refusal included, never by a
    // failure inside the service: a 500 would pass the pkexec check below
    // without reaching the code it guards.
    let answered = |answer: &common::Answer, what: &str| {
        assert!(
            answer.status < 500,
            "{what}: {}",
            String::from_utf8_lossy(&answer.body)
        );
    };
    for check in ["udev-rules", "stream-firewall", "ntsync", "linger"] {
        answered(&device.get(&format!("{FIX}?check={check}")), check);
        let answer = device.post(FIX, &format!(r#"{{"check":"{check}"}}"#));
        answered(&answer, check);
        if answer.status == 202 {
            wait_done(svc.jobs(), &job_of(&answer));
        }
    }
    sample(&device.post(APPLIED, r#"{"output":""}"#), "Applied");
    sample(&device.post(UNINSTALL, "{}"), "UninstallHandoff");
    answered(
        &local(&svc, &Request::post(FIX, r#"{"check":"udev-rules"}"#)),
        "local fix",
    );
    for call in world.run().calls() {
        let program = std::path::Path::new(&call.program)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        assert!(!ELEVATING.contains(&program.as_str()), "{}", call.display());
    }
    svc.stop().unwrap();
}

/// The code a job of `path` ended with.
fn job_code(svc: &Running, device: &Device, path: &str, body: &str) -> Option<Code> {
    let id = job_of(&device.post(path, body));
    wait_done(svc.jobs(), &id).code
}

/// The session lock of `sid`, held as a start of it holds it.
fn session_lock(world: &World, sid: &str) -> fs::File {
    let dir = world.paths().data_dir.join("runtime/locks");
    fs::create_dir_all(&dir).unwrap();
    let file = fs::File::create(dir.join(format!("{sid}.lock"))).unwrap();
    file.lock().unwrap();
    file
}

/// The image lock, held as another build or prune holds it.
fn image_lock(world: &World) -> fs::File {
    let dir = world.paths().data_dir.join("setup");
    fs::create_dir_all(&dir).unwrap();
    let file = fs::File::create(dir.join("image.lock")).unwrap();
    file.lock().unwrap();
    file
}

#[test]
fn test_a_fix_that_fails_ends_the_job_fix_failed() {
    let world = World::new();
    world
        .run()
        .on("loginctl", ["enable-linger"])
        .ran(1, "", "denied");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let code = job_code(&svc, &device, FIX, r#"{"check":"linger"}"#);
    assert_eq!(code, Some(Code::FixFailed));
}

#[test]
fn test_a_fix_done_meanwhile_ends_the_job_nothing_to_fix() {
    let world = World::new();
    // The start check finds linger off, the job finds it on.
    world.run().on("loginctl", [""; 0]).once().ok("Linger=no\n");
    world.run().on("loginctl", [""; 0]).ok("Linger=yes\n");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let code = job_code(&svc, &device, FIX, r#"{"check":"linger"}"#);
    assert_eq!(code, Some(Code::NothingToFix));
}

#[test]
fn test_a_held_image_lock_ends_build_and_image_fix_busy() {
    crate::calls!("setup.image_build");
    let world = World::new();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let _held = image_lock(&world);
    assert_eq!(job_code(&svc, &device, BUILD, "{}"), Some(Code::Busy));
    let code = job_code(&svc, &device, FIX, r#"{"check":"image"}"#);
    assert_eq!(code, Some(Code::Busy));
}

#[test]
fn test_prune_job_codes_of_a_change_after_the_start() {
    // The start check's listing answers; the job's does not.
    let empty = |world: &World| world.run().on("podman", ["ps"]).once().ok("[]");

    let silent = World::new();
    empty(&silent);
    silent.run().on("podman", ["ps"]).no_answer();
    programs(&silent);
    let svc = serve(&silent);
    let device = Device::new(&silent, &svc);
    assert_eq!(job_code(&svc, &device, PRUNE, "{}"), Some(Code::NoAnswer));

    let started = World::new();
    empty(&started);
    running(&started, "podstage-session-stream-a", Some("stream-a"));
    programs(&started);
    let svc = serve(&started);
    let device = Device::new(&started, &svc);
    let code = job_code(&svc, &device, PRUNE, "{}");
    assert_eq!(code, Some(Code::SessionRunning));

    let locked = World::new();
    programs(&locked);
    let svc = serve(&locked);
    let device = Device::new(&locked, &svc);
    let _held = image_lock(&locked);
    assert_eq!(job_code(&svc, &device, PRUNE, "{}"), Some(Code::Busy));
}

#[test]
fn test_the_inventory_says_no_answer_when_podman_is_silent() {
    covers!("F-API-06");
    let world = World::new();
    world.run().on("podman", ["images"]).no_answer();
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    device.get(UNINSTALL).refused(409, "no_answer");
}

#[test]
fn test_query_booleans_take_1_and_0() {
    covers!("F-API-06");
    let world = World::new();
    world
        .run()
        .on("systemctl", ["--user", "is-active"])
        .ran(3, "inactive\n", "");
    programs(&world);
    let svc = serve(&world);
    let device = Device::new(&world, &svc);
    let inventory = |query: &str| {
        sample(
            &device.get(&format!("{UNINSTALL}?{query}")),
            "UninstallInventory",
        )
    };
    for (digits, words) in [
        ("sandboxes=1", "sandboxes=true"),
        ("sandboxes=0", "sandboxes=false"),
        ("sandboxes=1&shared=0", "sandboxes=true&shared=false"),
    ] {
        assert_eq!(inventory(digits), inventory(words), "{digits}");
    }
    for bad in ["sandboxes=yes", "sandboxes=", "shared=2"] {
        let answer = device.get(&format!("{UNINSTALL}?{bad}"));
        answer.refused(400, "invalid");
        let field = bad.split('=').next().unwrap();
        assert!(answer.json()["error"]["fields"][field].is_string(), "{bad}");
    }
}
