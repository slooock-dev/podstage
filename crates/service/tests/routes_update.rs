//! podstage updates itself over the API: what a press starts, what a
//! service that starts again finds, and that nothing of it happens without
//! a press. The steps themselves are tested in the core (`selfupdate`).

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use podstage_core::locks::{self, FileGuard};
use podstage_core::run::{Ctx, Outcome};
use podstage_core::setup::install_unit;
use podstage_core::setup::release::{RELEASE_PAGES, asset_name};
use podstage_proto::Code;
use podstage_proto::api::JobState;
use podstage_service::Running;
use podstage_testkit::{World, browser, covers, put, wait};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::common::jobs::wait_done;
use crate::common::local_session::ticket;
use crate::common::manage::{CONFIG, Device, job_of, programs, sample, serve_with};
use crate::common::opts;

const UPDATE: &str = "/api/v1/update";
const INSTALL: &str = "/api/v1/update/install";
const BACK: &str = "/api/v1/update/back";
const SERVICE: &str = "/api/v1/service";
const OWN: &str = env!("CARGO_PKG_VERSION");
/// Newer than any version of this program.
const NEW: &str = "999.1.0";
const APPIMAGE: &str = "apps/podstage.AppImage";

fn ran(status: i32, out: String) -> Outcome {
    Outcome::Ran {
        status,
        out,
        err: String::new(),
        truncated: false,
    }
}

/// A PC whose own unit runs this process from its AppImage, and a release
/// server with NEW.
struct Pc {
    world: World,
    ctx: Ctx,
    /// The watcher's lock while it "runs".
    watcher: Arc<Mutex<Option<FileGuard>>>,
}

fn pc() -> Pc {
    let world = World::new();
    // The first answer that fits counts: before those of `programs`.
    release(&world);
    programs(&world);
    let mut ctx = world.ctx();
    let file = world.root().join(APPIMAGE);
    put(&file, b"appimage");
    ctx.paths.appimage = Some(file.clone());
    install_unit(&ctx).unwrap();
    let show = format!(
        "MainPID={}\nExecStart={{ path={} ; }}\n",
        std::process::id(),
        file.display()
    );
    let run = world.run();
    run.on("systemctl", ["--user", "show"]).ok(&show);
    for (file, version) in [
        (file.clone(), OWN),
        (work(&file).join(asset_name(NEW)), NEW),
    ] {
        run.on(file.as_os_str(), ["--version"])
            .ok(&format!("podstage {version}\n"));
        run.on(file.as_os_str(), ["update-watch", "--reads"]).ok("");
    }
    let watcher: Arc<Mutex<Option<FileGuard>>> = Arc::default();
    let (held, lock) = (
        watcher.clone(),
        ctx.paths.data_dir.join("runtime/update.lock"),
    );
    run.on("systemd-run", ["--user"]).answer_with(move |_| {
        *held.lock().unwrap() = locks::file_lock(&lock, Duration::ZERO).ok();
        ran(0, String::new())
    });
    Pc {
        world,
        ctx,
        watcher,
    }
}

fn work(file: &std::path::Path) -> PathBuf {
    file.parent().unwrap().join(".podstage-update")
}

fn release(world: &World) {
    let bytes = b"the next version";
    let asset = asset_name(NEW);
    let sum: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let files = [
        (asset.clone(), bytes.to_vec()),
        (format!("{asset}.sha256"), sum.into_bytes()),
    ];
    let named: Vec<Value> = files.iter().map(|(n, _)| json!({"name": n})).collect();
    let latest = json!({"tag_name": format!("v{NEW}"),
        "html_url": format!("{RELEASE_PAGES}tag/v{NEW}"), "assets": named});
    world.run().on("curl", [""; 0]).answer_with(move |cmd| {
        let Some(at) = cmd.args.iter().position(|a| a == "--output") else {
            return ran(0, latest.to_string());
        };
        let url = cmd.args.last().unwrap().to_str().unwrap();
        let (_, body) = files
            .iter()
            .find(|(name, _)| url.ends_with(&format!("/{name}")))
            .unwrap();
        fs::write(&cmd.args[at + 1], body).unwrap();
        ran(0, String::new())
    });
}

impl Pc {
    fn serve(&self) -> Running {
        serve_with(&self.world, CONFIG, Some(APPIMAGE), opts())
    }

    fn called(&self, program: &str) -> bool {
        self.world
            .run()
            .calls()
            .iter()
            .any(|c| c.program == program)
    }

    fn record(&self) -> PathBuf {
        self.ctx.paths.state_dir().join("update.json")
    }
}

#[test]
fn test_a_press_updates_and_nothing_does_without_one() {
    covers!("F-UPD-05");
    crate::calls!("setup.update_install", "settings.service");
    let pc = pc();
    let svc = pc.serve();
    let device = Device::new(&pc.world, &svc);
    // A page that is opened and polls, and the doctor.
    for path in ["/api/v1/state", "/api/v1/settings", "/api/v1/hello"] {
        assert_eq!(device.get(path).status, 200, "{path}");
    }
    let doctor = job_of(&device.post("/api/v1/doctor", "{}"));
    wait_done(svc.jobs(), &doctor);
    let service = sample(&device.get(SERVICE), "ServiceStatus");
    assert!(service.get("update").is_none(), "{service}");
    assert!(!pc.called("curl"), "a lookup nobody asked for");
    assert!(!pc.called("systemd-run"), "a unit nobody asked for");
    assert!(!pc.record().exists());

    // The look installs nothing.
    let info = sample(&device.post(UPDATE, "{}"), "UpdateInfo");
    assert_eq!(
        (&info["latest"], &info["install"]),
        (&json!(NEW), &json!(true))
    );
    assert!(!pc.called("systemd-run"));
    assert!(!pc.record().exists());

    // Only the version the person saw.
    let other = job_of(&device.post(INSTALL, r#"{"version":"999.2.0"}"#));
    let done = wait_done(svc.jobs(), &other);
    assert_eq!(done.code, Some(Code::UpdateFailed), "{done:?}");
    assert!(!pc.called("systemd-run"));
    device.post(INSTALL, "{}").refused(400, "bad_json");

    let id = job_of(&device.post(INSTALL, &format!(r#"{{"version":"{NEW}"}}"#)));
    let done = wait_done(svc.jobs(), &id);
    assert_eq!(done.state, JobState::Done, "{done:?}");
    assert_eq!(Value::from(done.result), json!({"version": NEW}));
    assert!(pc.watcher.lock().unwrap().is_some());
    let service = sample(&device.get(SERVICE), "ServiceStatus");
    assert_eq!(service["update"]["running"], NEW);
    // A second press meanwhile.
    device
        .post(INSTALL, &format!(r#"{{"version":"{NEW}"}}"#))
        .refused(409, "busy");
}

/// The page at its own service: as soon as a newer release is found the
/// button is there, and a press on it gets as far as the watcher.
#[test]
fn test_the_page_offers_the_button_and_a_press_installs() {
    covers!("F-UPD-05", "F-UI-09");
    let Some(browser) = browser::open() else {
        return;
    };
    let pc = pc();
    let svc = pc.serve();
    let page = browser.page();
    page.goto(&ticket(&svc, r#"{"page":"setup"}"#).1);
    // By script: the checks that load above move the card under a mouse, and
    // hold its buttons while they run.
    let press = |action: &str| {
        let button = format!("document.querySelector('[data-action=\"{action}\"]:enabled')");
        page.wait_until(&button);
        page.eval(&format!("{button}.click()"));
    };
    press("setup.update");
    page.wait_for("[data-action=\"setup.open_release\"]");
    let said = page.text(".m-panel:has([data-action=\"setup.open_release\"])");
    assert!(said.contains(&format!("Update to {NEW}")), "{said}");
    assert!(!pc.called("systemd-run"), "{said}");
    press("setup.update_install");
    wait::until("the watcher", || pc.watcher.lock().unwrap().is_some());
    assert!(pc.record().is_file());
}

#[test]
fn test_back_needs_a_kept_version() {
    covers!("F-UPD-06");
    crate::calls!("setup.update_back");
    let pc = pc();
    let svc = pc.serve();
    let device = Device::new(&pc.world, &svc);
    device.post(BACK, "{}").refused(404, "not_found");
    device.post(BACK, r#"{"x":1}"#).refused(400, "bad_json");

    let kept = pc.world.root().join("apps").join(asset_name("0.0.9"));
    put(&kept, b"older");
    let sum: String = Sha256::digest(b"older")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let record = json!({"previous": {"version": "0.0.9", "file": kept, "sha256": sum}});
    put(pc.record(), record.to_string().as_bytes());
    let run = pc.world.run();
    run.on(kept.as_os_str(), ["--version"])
        .ok("podstage 0.0.9\n");
    run.on(kept.as_os_str(), ["update-watch", "--reads"]).ok("");
    let service = sample(&device.get(SERVICE), "ServiceStatus");
    assert_eq!(service["update"], json!({"previous": "0.0.9"}));
    let id = job_of(&device.post(BACK, "{}"));
    let done = wait_done(svc.jobs(), &id);
    assert_eq!(Value::from(done.result), json!({"version": "0.0.9"}));
    assert!(!pc.called("curl"), "the way back asks no server");
}

/// A config that lets a device in and calls this PC `name`.
fn named(name: &str) -> String {
    format!("schema = 1\n\n[web]\nlan = true\n\n[host]\nname = \"{name}\"\n")
}

// The service itself undoes what a power cut left, before it reads the
// config: the other version may have written it.
#[test]
fn test_a_service_that_starts_undoes_an_update_cut_short() {
    covers!("F-UPD-06");
    let pc = pc();
    let state = pc.ctx.paths.state_dir();
    let build =
        |version: &str, file: PathBuf| json!({"version": version, "file": file, "sha256": "00"});
    let record = json!({"run": {
        "from": build(OWN, pc.world.root().join(APPIMAGE)),
        "to": build(NEW, pc.world.root().join("apps").join(asset_name(NEW))),
        "back": false, "stage": "switched"}});
    put(pc.record(), record.to_string().as_bytes());
    put(
        state.join("update-copies/podstage.toml"),
        named("as before").as_bytes(),
    );
    let other = named("by the other one");
    let svc = serve_with(&pc.world, &other, Some(APPIMAGE), opts());
    let device = Device::new(&pc.world, &svc);
    let settings = sample(&device.get("/api/v1/settings"), "Settings");
    assert_eq!(settings["host"]["name"], "as before");
    let service = sample(&device.get(SERVICE), "ServiceStatus");
    assert_eq!(service["update"]["failed"]["version"], NEW);
    assert!(!state.join("update-copies").exists());
}
