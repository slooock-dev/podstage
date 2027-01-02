//! The service's look at NVIDIA's fetched graphics part at its start: a
//! driver update starts the fetch as a job, any other host sees no job and
//! no request. curl and podman are scripted.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use podstage_core::doctor::Host;
use podstage_core::fsx;
use podstage_core::podman::nvidia;
use podstage_core::run::Cmd;
use podstage_proto::Code;
use podstage_proto::api::{Job, JobKind, JobState};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::fake_run::{failed, ran};
use podstage_testkit::files::put;
use podstage_testkit::wait::until_some;
use podstage_testkit::{World, covers};

use crate::common::jobs::{held, spec};
use crate::common::{Request, local, opts};

const OLD: &str = "620.85.02";
const NEW: &str = "625.10";
const RUN: &[u8] = b"the installer";

fn root(w: &World) -> PathBuf {
    w.root().join("host")
}

/// An NVIDIA card whose driver `v` came without graphics libraries.
fn compute_only(w: &World, v: &str) {
    put(
        root(w).join("sys/class/drm/card0/device/vendor"),
        "0x10de\n",
    );
    put(root(w).join("sys/module/nvidia/version"), format!("{v}\n"));
}

/// The part `v` as a fetch leaves it.
fn fetched(w: &World, v: &str) {
    let dir = w.paths().data_dir.join("nvidia").join(v);
    for file in [
        "LICENSE",
        "lib64/libGLX_nvidia.so.0",
        "lib32/libGLX_nvidia.so.0",
    ] {
        put(dir.join(file), v);
    }
}

fn arg<'a>(cmd: &'a Cmd, flag: &str) -> &'a str {
    let at = cmd.args.iter().position(|a| a == flag).unwrap() + 1;
    cmd.args[at].to_str().unwrap()
}

/// NVIDIA's server and the unpacking of [`NEW`]; no network while
/// `online` is false.
fn offered(w: &World, online: &Arc<AtomicBool>) {
    let image = w.paths().session_image();
    let podman = w.run().podman();
    podman.image("aaaaaaaaaaaa0001").name(&image).add();
    let on = online.clone();
    w.run().on("curl", [""; 0]).answer_with(move |cmd| {
        if !on.load(Ordering::SeqCst) {
            return failed(6, "curl: (6) Could not resolve host");
        }
        let url = cmd.args.last().unwrap().to_str().unwrap();
        let sum = fsx::sha256(&mut std::io::Cursor::new(RUN)).unwrap();
        let bytes = match url.ends_with(".sha256sum") {
            true => format!("{}  installer\n", fsx::hex(&sum)).into_bytes(),
            false => RUN.to_vec(),
        };
        put(Path::new(arg(cmd, "--output")), bytes);
        ran(0, "")
    });
    w.run().on("id", ["-un"]).ok("player1\n");
    w.run().on("podman", ["run"]).answer_with(|cmd| {
        let work = arg(cmd, "-v").strip_suffix(":/unpack").unwrap();
        let tree = Path::new(work).join("unpacked");
        for name in [
            "libGLX_nvidia",
            "libEGL_nvidia",
            "libnvidia-glcore",
            "libnvidia-eglcore",
            "libnvidia-glsi",
            "libnvidia-tls",
            "libnvidia-glvkspirv",
        ] {
            put(tree.join(format!("{name}.so.{NEW}")), "64");
            put(tree.join(format!("32/{name}.so.{NEW}")), "32");
        }
        for name in ["nvidia_icd.json", "10_nvidia.json", "LICENSE"] {
            put(tree.join(name), "text");
        }
        ran(0, "")
    });
}

fn serve(w: &World) -> Running {
    let opts = ServeOpts {
        nvidia_part: Some(Host::under(&root(w))),
        ..opts()
    };
    podstage_service::start(w.ctx(), opts).expect("start the service")
}

fn ended(svc: &Running) -> Job {
    until_some("the end of the fetch", || {
        svc.shared().jobs.last_finished(JobKind::SetupFix)
    })
}

fn curls(w: &World) -> usize {
    w.run()
        .calls()
        .iter()
        .filter(|c| c.program == "curl")
        .count()
}

#[test]
fn a_driver_update_fetches_the_new_part_at_the_service_start() {
    covers!("F-SET-16");
    let w = World::new();
    compute_only(&w, NEW);
    fetched(&w, OLD);
    let online = Arc::new(AtomicBool::new(false));
    offered(&w, &online);
    // Without network the job says so once and the service serves on.
    let svc = serve(&w);
    let job = ended(&svc);
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.code, Some(Code::FixFailed));
    let answer = local(&svc, &Request::get("/api/v1/state"));
    assert_eq!(answer.status, 200);
    assert_eq!(curls(&w), 1, "one try per start");
    svc.stop().unwrap();
    assert_eq!(nvidia::fetched(&w.paths())[0].to_string(), OLD);

    // The next start has it.
    online.store(true, Ordering::SeqCst);
    let svc = serve(&w);
    let job = ended(&svc);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    let kept: Vec<String> = nvidia::fetched(&w.paths())
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(kept, [NEW]);
    svc.stop().unwrap();
    let before = curls(&w);
    let svc = serve(&w);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(svc.shared().jobs.last_finished(JobKind::SetupFix).is_none());
    svc.stop().unwrap();
    assert_eq!(curls(&w), before, "it fits: no request");
}

#[test]
fn a_running_job_only_delays_the_fetch() {
    covers!("F-SET-16");
    let w = World::new();
    compute_only(&w, NEW);
    fetched(&w, OLD);
    offered(&w, &Arc::new(AtomicBool::new(true)));
    // The lane is held before the look: the service starts without it.
    let svc = podstage_service::start(w.ctx(), opts()).unwrap();
    let (_, release) = held(&svc.shared().jobs, spec("setup.fix_all", None));
    let shared = svc.shared().clone();
    let host = Host::under(&root(&w));
    let look = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(podstage_service::nvidia_part::run(shared, host));
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(curls(&w), 0);
    release.send(()).unwrap();
    assert_eq!(ended(&svc).state, JobState::Done);
    look.join().unwrap();
    svc.stop().unwrap();
}

/// First rule: a host with its own graphics part, one that was never
/// asked and one with another card start no job, run no program for it
/// and leave no file.
#[test]
fn any_other_host_sees_no_job_and_no_request() {
    covers!("F-SET-16");
    type Prepare = fn(&World);
    let hosts: [(&str, Prepare); 4] = [
        ("no NVIDIA card", |_| {}),
        ("never fetched", |w| compute_only(w, NEW)),
        ("its own part", |w| {
            compute_only(w, NEW);
            for name in ["libGLX_nvidia.so.0", "libEGL_nvidia.so.0"] {
                put(root(w).join("usr/lib64").join(name), b"\x7fELF\x02");
            }
            put(root(w).join("usr/lib/libGLX_nvidia.so.0"), b"\x7fELF\x01");
        }),
        ("the matching part", |w| {
            compute_only(w, OLD);
            fetched(w, OLD);
        }),
    ];
    for (what, prepare) in hosts {
        let w = World::new();
        w.run().podman();
        prepare(&w);
        let had = w.paths().data_dir.join("nvidia").exists();
        let svc = serve(&w);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(svc.shared().jobs.running().is_empty(), "{what}");
        assert!(
            svc.shared().jobs.last_finished(JobKind::SetupFix).is_none(),
            "{what}"
        );
        svc.stop().unwrap();
        assert_eq!(curls(&w), 0, "{what}");
        assert_eq!(w.paths().data_dir.join("nvidia").exists(), had, "{what}");
        assert!(fs::exists(root(&w)).unwrap() || what == "no NVIDIA card");
    }
}
