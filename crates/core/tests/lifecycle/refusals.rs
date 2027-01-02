//! Starts that fail: past the gates each refusal carries a code of the
//! route and removes only this start's state; podman silent refuses; the
//! watch after a detached run reports a container that died.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use podstage_core::config;
use podstage_core::locks;
use podstage_core::podman::nvidia;
use podstage_core::podman::ports::Proto;
use podstage_core::run::Outcome;
use podstage_core::session::files;
use podstage_core::session::hostlink::no_codec;
use podstage_core::session::state::{self, Record};
use podstage_proto::Code;
use podstage_proto::api::Origin;
use podstage_testkit::{Chmod, contract, covers};

use super::scene::*;
use super::start::blocker_codes;

const PS: [&str; 8] = [
    "ps",
    "-a",
    "--filter",
    "name=^podstage-session-",
    "--filter",
    "name=^podstage-runtime$",
    "--format",
    "json",
];

/// The look of the watch at `id`.
fn look(id: &str) -> Vec<String> {
    ["container", "inspect", "--format", "{{.State.Status}}", id]
        .iter()
        .map(|w| (*w).to_owned())
        .collect()
}

fn other_record(s: &Scene) -> Record {
    Record {
        owner: "other-start".to_owned(),
        started: 1_700_000_000,
        origin: Origin::Surface,
        kind: podstage_core::session::Kind::Play,
        surface: config::Surface::Podstage,
        resolution: String::new(),
        container: None,
        home: s.home("stream-a"),
        library_rw: false,
        writes: None,
        prefixes: Vec::new(),
        kept: Vec::new(),
        app: None,
        ends_with_app: false,
        mouse_keyboard: true,
        lan: None,
    }
}

/// The codes `play.start` may end with, from the contract.
fn job_codes() -> Vec<String> {
    let contract = contract::client();
    let route = contract
        .routes
        .iter()
        .find(|r| r.id == "play.start")
        .unwrap();
    route
        .job_codes
        .iter()
        .chain(&contract.common_codes)
        .cloned()
        .collect()
}

#[test]
fn test_failed_start_clears_only_its_own_state() {
    covers!("R-RUN-04", "T-RUN-04", "R-RUN-09");
    // stream-b runs; the run of stream-a fails.
    let s = scene(55600);
    s.running("stream-b", &container_id(90));
    s.plant(
        "stream-b",
        "b-owner",
        1_799_999_000,
        Some(&container_id(90)),
    );
    s.w.run()
        .on("podman", ["run"])
        .ran(125, "", "Error: the image cannot start\n");
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::SessionDied);
    assert!(e.detail.contains("exit 125"), "{e}");
    assert!(e.detail.contains("the image cannot start"), "{e}");
    assert!(s.record("stream-a").is_none());
    assert_eq!(s.record("stream-b").unwrap().owner, "b-owner");

    // A state another start wrote meanwhile is not this start's: it stays.
    let s = scene(55600);
    let ctx = s.ctx.clone();
    let theirs = other_record(&s);
    s.w.run().on("podman", ["run"]).answer_with(move |_| {
        state::save(&ctx, &sid("stream-a"), &theirs).unwrap();
        Outcome::Ran {
            status: 1,
            out: String::new(),
            err: "Error: failed\n".to_owned(),
            truncated: false,
        }
    });
    assert_eq!(s.start("stream-a").unwrap_err().code, Code::SessionDied);
    assert_eq!(s.record("stream-a").unwrap().owner, "other-start");
}

/// A driver without graphics libraries, and none fetched: a session would
/// show nothing. The start says so before it does anything, and where they
/// come from.
#[test]
fn test_a_start_without_nvidias_graphics_libraries_is_refused() {
    covers!("F-SET-16");
    let mut s = scene(56250);
    s.runs();
    s.ctx.paths.gpu_vendor_override = Some("nvidia".to_owned());
    put(s.host.root.join("sys/module/nvidia/version"), b"625.10\n");
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::GpuUnknown);
    let problem = no_codec::problem_of(&e).unwrap();
    let why =
        "NVIDIA's graphics libraries for driver 625.10 are missing, Setup offers to fetch them";
    assert_eq!(problem.detail, why);
    assert!(s.record("stream-a").is_none());
    assert!(s.podman_calls().iter().all(|c| c[0] == "image"));
    // Only the 32-bit side is missing: 32-bit games lose the GPU, no more.
    for name in ["libGLX_nvidia.so.625.10", "libEGL_nvidia.so.625.10"] {
        put(
            s.host.root.join("usr/lib64").join(name),
            b"\x7fELF\x02\x01\x01",
        );
    }
    assert_eq!(nvidia::no_picture(&s.ctx, &s.host.root), None);
}

/// After a driver update the graphics libraries podstage fetched do not
/// fit: a session would show nothing. The start says so before it does
/// anything, in the words every surface shows.
#[test]
fn test_a_start_waits_for_the_nvidia_part_of_the_running_driver() {
    covers!("F-SET-16");
    let mut s = scene(56250);
    s.runs();
    s.ctx.paths.gpu_vendor_override = Some("nvidia".to_owned());
    put(s.host.root.join("sys/module/nvidia/version"), b"625.10\n");
    let folder = s.ctx.paths.data_dir.join("nvidia");
    for file in [
        "LICENSE",
        "lib64/libGLX_nvidia.so.0",
        "lib32/libGLX_nvidia.so.0",
    ] {
        put(folder.join("620.85.02").join(file), b"");
    }
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::GpuUnknown);
    assert!(job_codes().contains(&e.code.as_str().to_owned()));
    let why = "NVIDIA's graphics libraries for driver 625.10 are still being fetched, see Setup";
    assert!(e.detail.contains(why), "{e}");
    let problem = no_codec::problem_of(&e).unwrap();
    assert_eq!(problem.detail, why);
    assert!(s.record("stream-a").is_none());
    assert!(s.podman_calls().iter().all(|c| c[0] == "image"));
    // The fetch failed: said, and where the reason is.
    put(folder.join("failed"), b"625.10\nno network\n");
    let e = s.start("stream-a").unwrap_err();
    assert!(e.detail.contains("could not be fetched"), "{e}");
}

#[test]
fn test_refusal_past_the_gates_carries_a_code() {
    covers!("T-GAM-18", "R-RUN-09");
    let allowed = job_codes();
    let refused = |s: &Scene, want: Code| {
        let e = s.start("stream-a").unwrap_err();
        assert_eq!(e.code, want, "{e}");
        assert!(allowed.contains(&e.code.as_str().to_owned()), "{e}");
        assert!(s.record("stream-a").is_none(), "{e}");
        assert!(s.podman_calls().iter().all(|c| c[0] != "run"), "{e}");
        e
    };
    // A stream port is held.
    let s = scene(56200);
    s.runs();
    let cfg = config::load(&s.ctx).unwrap();
    let port = files::ports(&cfg.sandboxes[0])
        .unwrap()
        .into_iter()
        .find(|p| p.proto == Proto::Tcp)
        .unwrap();
    s.procs.hold_port(port);
    refused(&s, Code::PortBusy);
    s.procs.release_port(port);
    // By a connection of some program, which ends: the start goes on.
    s.procs.connect_from(port);
    let procs = Arc::clone(&s.procs);
    let ends = thread::spawn(move || {
        thread::sleep(Duration::from_secs(7));
        procs.release_port(port);
    });
    s.start("stream-a").unwrap();
    ends.join().unwrap();

    // The carry cannot write its record: the start stops before the
    // container (T-GAM-18).
    let s = scene(56200);
    s.runs();
    let target = s.root().join("games/quest/Quest.exe");
    put(&target, b"MZ");
    s.config_with(
        "",
        "",
        &format!(
            "\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"proton\"\n\
             target = \"{}\"\ncompat_tool = \"proton_experimental\"\n\
             prefix_mode = \"parallel\"\n",
            target.display()
        ),
    );
    let state = s.home("stream-a").join(".local/share/podstage");
    fs::create_dir_all(&state).unwrap();
    let closed = Chmod::set(&state, 0o500);
    let e = refused(&s, Code::Internal);
    drop(closed);
    assert!(e.detail.contains("game-appids"), "{e}");

    // podman is not installed for the run.
    let s = scene(56200);
    s.w.run().on("podman", ["run"]).not_found();
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert!(allowed.contains(&e.code.as_str().to_owned()));
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_start_refuses_when_podman_is_silent() {
    covers!("T-RUN-03", "R-RUN-05");
    let s = scene(56800);
    s.runs();
    s.plant("stream-a", "earlier", 1_799_999_000, Some(&container_id(7)));
    s.w.run().on("podman", PS).no_answer();
    let e = s.start("stream-a").unwrap_err();
    assert!(blocker_codes(&e).contains(&Code::NoAnswer), "{e}");
    let found: Vec<podstage_proto::Blocker> =
        serde_json::from_value(e.extra["blockers"].clone()).unwrap();
    let silent = found.iter().find(|b| b.code == Code::NoAnswer).unwrap();
    assert!(silent.detail.contains("podman"), "{silent:?}");
    assert_eq!(s.record("stream-a").unwrap().owner, "earlier");
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));
}

#[test]
fn test_settle_reports_a_container_that_died() {
    covers!("R-RUN-07", "T-RUN-07", "T-SES-08");
    // The container exited right after its run.
    let s = scene(57400);
    s.runs_on("podman", &["run"], "exited", |_| {});
    s.w.run()
        .on("journalctl", [] as [&str; 0])
        .ok("Error: no streamer\n");
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::SessionDied);
    assert!(e.detail.ends_with("start: Error: no streamer"), "{e}");
    assert!(s.record("stream-a").is_none());

    // podman silent about the container: the session stays.
    let s = scene(57400);
    s.runs();
    s.w.run().on("podman", look(&container_id(1))).no_answer();
    s.start("stream-a").unwrap();
    let record = s.record("stream-a").unwrap();
    assert_eq!(record.container.as_deref(), Some(container_id(1).as_str()));

    // A stop holds the lock while the container is gone: the watch
    // leaves the session to it.
    let s = scene(57400);
    s.runs_on("podman", &["run"], "exited", |_| {});
    let ctx = s.ctx.clone();
    let (taken_tx, taken_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let holder = Mutex::new(Some((taken_tx, done_rx)));
    let taken_rx = Mutex::new(taken_rx);
    let stopper = Arc::new(Mutex::new(None));
    let keep = stopper.clone();
    s.w.run()
        .on("podman", look(&container_id(1)))
        .answer_with(move |_| {
            if let Some((taken, done)) = holder.lock().unwrap().take() {
                let ctx = ctx.clone();
                let handle = thread::spawn(move || {
                    let guard = locks::sandbox(&ctx, &sid("stream-a"), Duration::ZERO).unwrap();
                    taken.send(()).unwrap();
                    let _ = done.recv_timeout(Duration::from_secs(20));
                    drop(guard);
                });
                let taken = taken_rx.lock().unwrap();
                taken.recv_timeout(Duration::from_secs(20)).unwrap();
                *keep.lock().unwrap() = Some(handle);
            }
            Outcome::Ran {
                status: 0,
                out: "exited\n".to_owned(),
                err: String::new(),
                truncated: false,
            }
        });
    s.start("stream-a").unwrap();
    assert!(s.record("stream-a").is_some(), "left to the stop");
    done_tx.send(()).unwrap();
    stopper.lock().unwrap().take().unwrap().join().unwrap();
}

/// The folder of the session states: writable, not listable.
fn unlistable(s: &Scene) {
    let dir = s.ctx.paths.state_dir().join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();
}

#[test]
fn test_a_state_folder_that_cannot_be_listed_refuses() {
    covers!("R-RUN-05", "R-RUN-09");
    if rustix::process::getuid().is_root() {
        return;
    }
    // At the gates: the reservations of other starts are not known.
    let s = scene(23600);
    s.runs();
    unlistable(&s);
    let e = s.start("stream-a").unwrap_err();
    assert!(blocker_codes(&e).contains(&Code::NoAnswer), "{e}");
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));

    // After the gates: the folders other sessions write are not known to
    // the link check.
    let s = scene(23600);
    s.config("steam = true", "");
    s.runs();
    let home = s.home("stream-a");
    s.procs
        .add_complete(3001, "steamwebhelper")
        .home(home.to_str().unwrap());
    let (procs, ctx) = (s.procs.clone(), s.ctx.clone());
    s.w.run().on("steam", ["-shutdown"]).answer_with(move |_| {
        procs.remove(3001);
        let dir = ctx.paths.state_dir().join("sessions");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();
        Outcome::Ran {
            status: 0,
            out: String::new(),
            err: String::new(),
            truncated: false,
        }
    });
    let mut answered = req("stream-a");
    answered.surface = Some(podstage_proto::api::Surface::Podstage);
    answered.close_sandbox_steam = true;
    let e = s.start_req(&answered, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::Internal, "{e}");
    assert!(e.detail.contains("sessions"), "{e}");
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));
    assert!(s.record("stream-a").is_none());
}

#[test]
fn test_a_dead_own_container_is_removed_before_the_run() {
    covers!("R-RUN-01");
    for state in ["created", "exited"] {
        let s = scene(24200);
        let name = s.ctx.paths.container_name(&sid("stream-a"));
        let dead = container_id(77);
        s.pod
            .container(&name)
            .id(&dead)
            .state(state)
            .image(IMAGE)
            .session("stream-a")
            .add();
        let pod = s.pod.clone();
        let taken = name.clone();
        // podman refuses a run whose name a container still holds.
        s.runs_with(move |_| assert_eq!(pod.state_of(&taken), None, "the name is taken"));
        s.start("stream-a").unwrap();
        let calls = s.podman_calls();
        let rm = calls
            .iter()
            .position(|c| c[..] == ["rm", "--", dead.as_str()]);
        let run = calls.iter().position(|c| c[0] == "run");
        assert!(rm.is_some() && rm < run, "{state}: {calls:#?}");
    }
}

#[test]
fn test_a_failed_scope_names_the_program_that_ran() {
    covers!("R-RUN-18");
    let mut s = scene(50500);
    s.ctx.paths.under_unit = true;
    s.w.run().on("systemd-run", Vec::<&str>::new()).ran(
        1,
        "",
        "Failed to connect to bus: No medium found\n",
    );
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::SessionDied, "{e}");
    assert!(e.detail.contains("systemd-run"), "{e}");
    assert!(e.detail.contains("Failed to connect to bus"), "{e}");
    assert!(s.record("stream-a").is_none());

    // Plain, it names podman.
    let s = scene(50500);
    s.w.run()
        .on("podman", ["run"])
        .ran(125, "", "Error: the image is gone\n");
    let e = s.start("stream-a").unwrap_err();
    assert!(
        e.detail.starts_with("podman run failed with exit 125"),
        "{e}"
    );
    assert!(!e.detail.contains("systemd-run"), "{e}");
}

#[test]
fn test_a_start_waits_for_a_move_cut_short_and_drops_a_done_rename_record() {
    covers!("R-SBX-02", "R-CFG-15");
    let s = scene(60400);
    s.runs();
    let moves = s.ctx.paths.moves_dir();
    fs::create_dir_all(&moves).unwrap();
    // A rename of stream-a that the config does not hold: refused before
    // anything of the start, the record kept.
    let record = moves.join("rename-stream-a.json");
    fs::write(
        &record,
        r#"{"sids": ["stream-a", "stream-x"], "outcome": {"renamed": {"from": "stream-a", "to": "stream-x"}}, "steps": []}"#,
    )
    .unwrap();
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e}");
    assert!(e.detail.contains("rename sandbox stream-a again"), "{e}");
    assert!(s.record("stream-a").is_none());
    assert!(s.podman_calls().iter().all(|c| c[0] != "run"));
    assert!(record.exists());
    // One the config holds (stream-x renamed to stream-a): the start drops
    // it and runs.
    fs::remove_file(&record).unwrap();
    let done = moves.join("rename-stream-x.json");
    fs::write(
        &done,
        r#"{"sids": ["stream-x", "stream-a"], "outcome": {"renamed": {"from": "stream-x", "to": "stream-a"}}, "steps": []}"#,
    )
    .unwrap();
    s.start("stream-a").unwrap();
    assert!(!done.exists());
}
