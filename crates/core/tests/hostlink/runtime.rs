//! The runtime session's healthcheck: no contract label asked, no
//! streamer, only while nothing runs, nothing starts beside it, and it
//! ends by its deadline.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use podstage_core::podman::argv::{HEALTHCHECK_LIMIT, Mode};
use podstage_core::run::{Caller, Cmd, Outcome};
use podstage_core::session::lifecycle::{self, RuntimeStart};
use podstage_core::session::state;
use podstage_proto::{Code, DeviceId, Sid};
use podstage_testkit::covers;

use crate::scene::*;
use crate::start::{blocker_codes, calls_of, image_with};

/// A HOME for the runtime session, outside every folder of the program.
pub fn runtime_home(s: &Scene) -> PathBuf {
    let home = s.root().join("rt-home");
    fs::create_dir_all(&home).unwrap();
    home
}

pub fn runtime_record(s: &Scene) -> Option<state::Record> {
    state::load(&s.ctx, &Sid::RUNTIME).unwrap()
}

pub fn runtime_start(home: PathBuf, mode: Mode) -> RuntimeStart {
    RuntimeStart {
        home,
        mode,
        env: BTreeMap::new(),
    }
}

/// A refusal's code and, for `Code::Blocked`, its blockers' codes.
type Refusal = (Code, Vec<Code>);

/// The words that start the runtime container in the foreground.
fn healthcheck_run(s: &Scene) -> Vec<String> {
    let name = s.ctx.paths.container_name(&Sid::RUNTIME);
    ["run", "--rm", "--pull=never", "--name", name.as_str()]
        .map(str::to_owned)
        .to_vec()
}

fn ran(status: i32, out: &str) -> Outcome {
    Outcome::Ran {
        status,
        out: out.to_owned(),
        err: String::new(),
        truncated: false,
    }
}

/// The runner's call of the healthcheck's `podman run`.
fn healthcheck_cmd(s: &Scene) -> Cmd {
    s.w.run()
        .calls()
        .into_iter()
        .rfind(|c| {
            c.program == "podman" && args_of(c).last().map(String::as_str) == Some("healthcheck")
        })
        .expect("the healthcheck ran")
}

#[test]
fn test_runtime_start_works_on_an_image_without_the_label() {
    covers!("F-RUN-02", "R-RUN-07");
    let s = scene(42000);
    image_with(&s, None);
    s.runs();
    // A sandbox start meets the gate.
    let e = s.start("stream-a").unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::ImageMissing]);

    let home = runtime_home(&s);
    let start = runtime_start(home.clone(), Mode::Healthcheck);
    s.w.run()
        .on("podman", healthcheck_run(&s))
        .answer(ran(1, "vulkan: ok\nuinput: missing\n"));
    let lines = Lines::default();
    let ran = lifecycle::runtime_on(&s.ctx, Caller::Local, &start, &lines, &s.host).unwrap();
    // In the foreground: its lines reach the caller, its status is the
    // check's, and nothing stays behind.
    let name = s.ctx.paths.container_name(&Sid::RUNTIME);
    assert_eq!(ran.container, name);
    assert_eq!(ran.exit, Some(1));
    let all = lines.all();
    assert!(all.iter().any(|l| l == "vulkan: ok"), "{all:?}");
    assert!(all.iter().any(|l| l == "uinput: missing"), "{all:?}");
    let run = s.last_run();
    assert_eq!(flag(&run, "--name"), Some("podstage-session-_runtime"));
    assert_eq!(run.last().map(String::as_str), Some("healthcheck"));
    assert!(!run.iter().any(|a| a == "-d" || a == "-it"), "{run:?}");
    let limit = format!("--timeout={}", HEALTHCHECK_LIMIT.as_secs());
    assert!(run.contains(&limit), "{run:?}");
    // The binary the healthcheck runs is staged in the HOME; the share
    // dir holds no session file, only its empty app folder, and no
    // streamer listens.
    assert!(home.join(".local/share/podstage/bin/podstage").is_file());
    let share = s.ctx.paths.share_dir(&Sid::RUNTIME);
    let names: Vec<_> = fs::read_dir(&share)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["app"]);
    assert_eq!(fs::read_dir(share.join("app")).unwrap().count(), 0);
    assert!(s.streamers.lock().unwrap().is_empty());
    assert!(runtime_record(&s).is_none());
    // Not watched: no look at its container.
    let looks = s
        .podman_calls()
        .into_iter()
        .filter(|c| c[..2] == ["container", "inspect"] && c.last() == Some(&name))
        .count();
    assert_eq!(looks, 0, "{:#?}", s.podman_calls());
    assert!(calls_of(&s, "stop").is_empty());
}

#[test]
fn test_healthcheck_that_never_ends_is_stopped_at_its_deadline() {
    covers!("F-RUN-02", "R-RUN-04");
    let s = scene(42600);
    s.runs();
    let name = s.ctx.paths.container_name(&Sid::RUNTIME);
    // The check's container runs and never exits; podman run never
    // returns within the runner's wait.
    let pod = s.pod.clone();
    let (hung, hung_name) = (container_id(7), name.clone());
    s.w.run()
        .on("podman", healthcheck_run(&s))
        .answer_with(move |_| {
            pod.container(&hung_name)
                .id(&container_id(7))
                .image(IMAGE)
                .session("_runtime")
                .add();
            Outcome::NoAnswer
        });
    let start = runtime_start(runtime_home(&s), Mode::Healthcheck);
    let e = lifecycle::runtime_on(&s.ctx, Caller::Local, &start, &Lines::default(), &s.host)
        .unwrap_err();
    assert_eq!(e.code, Code::NoAnswer, "{e}");
    assert_eq!(e.extra["container"], name.as_str());
    // The runner waited past podman's own limit, then the container was
    // stopped by its id and the state removed.
    let cmd = healthcheck_cmd(&s);
    assert_eq!(cmd.timeout, lifecycle::HEALTHCHECK_WAIT);
    assert!(lifecycle::HEALTHCHECK_WAIT > HEALTHCHECK_LIMIT);
    assert_eq!(
        calls_of(&s, "stop"),
        [["stop", "-t", "0", "--", hung.as_str()]]
    );
    assert_eq!(s.pod.state_of(&name).as_deref(), Some("exited"));
    assert!(runtime_record(&s).is_none());
    // Nothing blocks the next start.
    s.start("stream-a").unwrap();
}
#[test]
fn test_runtime_mode_refused_while_anything_runs() {
    covers!("F-RUN-02", "R-RUN-01");
    // A sandbox session runs: the runtime session does not start.
    let s = scene(42100);
    s.runs();
    let started = s.start("stream-a").unwrap();
    let home = runtime_home(&s);
    let start = runtime_start(home.clone(), Mode::Healthcheck);
    let e = lifecycle::runtime_on(&s.ctx, Caller::Local, &start, &Lines::default(), &s.host)
        .unwrap_err();
    assert_eq!(blocker_codes(&e), [Code::OtherSession]);
    assert_eq!(calls_of(&s, "run").len(), 1);
    assert!(runtime_record(&s).is_none());
    lifecycle::stop(&s.ctx, &sid("stream-a"), Some(started.since)).unwrap();

    // The runtime session runs: no sandbox starts, and no second one.
    // Both are asked from another thread while the check runs.
    let seen: Arc<Mutex<Vec<Refusal>>> = Arc::default();
    {
        let (ctx, host, seen, start) = (s.ctx.clone(), s.host.clone(), seen.clone(), start.clone());
        s.w.run()
            .on("podman", healthcheck_run(&s))
            .answer_with(move |_| {
                let (ctx, host, seen, start) =
                    (ctx.clone(), host.clone(), seen.clone(), start.clone());
                thread::spawn(move || {
                    let lines = Lines::default();
                    let note = |e: podstage_core::error::Error| {
                        let blockers = if e.code == Code::Blocked {
                            blocker_codes(&e)
                        } else {
                            Vec::new()
                        };
                        seen.lock().unwrap().push((e.code, blockers));
                    };
                    note(
                        lifecycle::start_on(&ctx, Caller::Local, &req("stream-b"), &lines, &host)
                            .unwrap_err(),
                    );
                    note(
                        lifecycle::runtime_on(&ctx, Caller::Local, &start, &lines, &host)
                            .unwrap_err(),
                    );
                })
                .join()
                .unwrap();
                ran(0, "")
            });
    }
    lifecycle::runtime_on(&s.ctx, Caller::Local, &start, &Lines::default(), &s.host).unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0].1, [Code::OtherSession], "{seen:?}");
    assert_eq!(seen[1].0, Code::Busy, "{seen:?}");
    assert_eq!(calls_of(&s, "run").len(), 2);

    // Only the local caller, and only healthcheck or shell.
    let device = Caller::Device(DeviceId::parse("0a1b2c3d").unwrap());
    let e = lifecycle::runtime_on(&s.ctx, device, &start, &Lines::default(), &s.host).unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    let stream = runtime_start(home, Mode::Stream);
    let e = lifecycle::runtime_on(&s.ctx, Caller::Local, &stream, &Lines::default(), &s.host)
        .unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    // A sandbox start never takes the runtime session's name.
    let mut named = req("stream-a");
    named.sandbox = Sid::RUNTIME;
    let e = s.start_req(&named, &Lines::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
}
