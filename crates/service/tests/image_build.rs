//! The service's look at the session image at its start: after an update
//! the build starts by itself, once and with no session running; the
//! previous image comes back without one; any other host sees no job.

use podstage_core::doctor::Host;
use podstage_core::podman::image::{self, IMAGE_LABEL, SRC_HASH_LABEL};
use podstage_core::podman::renew;
use podstage_proto::Code;
use podstage_proto::api::{Job, JobKind, JobState};
use podstage_service::{Running, ServeOpts};
use podstage_testkit::wait::until_some;
use podstage_testkit::{PodmanFake, World, covers};

use crate::common::jobs::{held, spec, wait_done};
use crate::common::manage::programs;
use crate::common::{Request, local, opts};

/// The image of the version before, and the one before that.
const OLD: &str = "aaaaaaaaaaaa0001";
const OLDER: &str = "bbbbbbbbbbbb0002";
/// Long enough for the look at the start, which asks the fake only.
const LOOK: std::time::Duration = std::time::Duration::from_millis(400);

fn put(w: &World, p: &PodmanFake, id: &str, tag: &str, source: &str) {
    p.image(id)
        .name(tag)
        .label(IMAGE_LABEL, &w.paths().session_image())
        .label(SRC_HASH_LABEL, source)
        .add();
}

/// The first start after an update.
fn updated() -> (World, PodmanFake) {
    let w = World::new();
    programs(&w);
    let p = w.run().podman();
    put(&w, &p, OLD, &w.paths().session_image(), "old");
    (w, p)
}

fn serve(w: &World) -> Running {
    let opts = ServeOpts {
        image_build: Some(Host::under(&w.root().join("host"))),
        ..opts()
    };
    podstage_service::start(w.ctx(), opts).expect("start the service")
}

fn ended(svc: &Running, kind: JobKind) -> Job {
    until_some("the end of the job", || {
        svc.shared().jobs.last_finished(kind)
    })
}

fn builds(w: &World) -> usize {
    let calls = w.run().calls();
    calls
        .iter()
        .filter(|c| c.args.iter().any(|a| a == "build"))
        .count()
}

/// No build ran or runs.
fn quiet(svc: &Running, w: &World, what: &str) {
    std::thread::sleep(LOOK);
    let jobs = &svc.shared().jobs;
    assert!(
        jobs.running()
            .iter()
            .all(|j| j.kind != JobKind::SetupImageBuild),
        "{what}"
    );
    assert!(
        jobs.last_finished(JobKind::SetupImageBuild).is_none(),
        "{what}"
    );
    assert_eq!(builds(w), 0, "{what}");
}

#[test]
fn an_update_builds_the_image_once() {
    covers!("F-RUN-07");
    let (w, p) = updated();
    let svc = serve(&w);
    let job = ended(&svc, JobKind::SetupImageBuild);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    assert!(!image::is_stale(&w.ctx()).unwrap());
    assert_eq!(p.tagged(&w.paths().previous_image()).as_deref(), Some(OLD));
    // The checks ran again: what Setup and the tray say is of the image
    // that is there now.
    let doctor = ended(&svc, JobKind::SetupDoctorRun);
    let report = serde_json::to_string(&doctor.result).unwrap();
    assert!(report.contains("latest is current"), "{report}");
    svc.stop().unwrap();

    let svc = serve(&w);
    std::thread::sleep(LOOK);
    assert!(
        svc.shared()
            .jobs
            .last_finished(JobKind::SetupDoctorRun)
            .is_none()
    );
    svc.stop().unwrap();
    assert_eq!(builds(&w), 1);
}

#[test]
fn a_build_waits_for_the_last_session_and_for_the_lane() {
    covers!("F-RUN-07");
    let (w, p) = updated();
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .image(OLD)
        .session("stream-a")
        .add();
    let svc = serve(&w);
    quiet(&svc, &w, "a session runs");
    // Its end frees the image build, but another job has the lane.
    let jobs = &svc.shared().jobs;
    let (_, release) = held(jobs, spec("setup.fix_all", None));
    p.set_state("podstage-session-stream-a", "exited");
    let (stop, done) = held(jobs, spec("play.stop", Some("stream-a")));
    done.send(()).unwrap();
    wait_done(jobs, &stop);
    quiet(&svc, &w, "the lane is taken");
    release.send(()).unwrap();
    let job = ended(&svc, JobKind::SetupImageBuild);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    svc.stop().unwrap();
    assert_eq!(builds(&w), 1);
}

#[test]
fn a_failed_build_is_not_repeated() {
    covers!("F-RUN-07");
    let (w, p) = updated();
    p.build_ends(1, "podstage: the packages did not arrive.");
    let svc = serve(&w);
    let job = ended(&svc, JobKind::SetupImageBuild);
    assert_eq!(job.code, Some(Code::BuildFailed), "{job:?}");
    assert_eq!(p.tagged(&w.paths().session_image()).as_deref(), Some(OLD));
    let doctor = ended(&svc, JobKind::SetupDoctorRun);
    let report = serde_json::to_string(&doctor.result).unwrap();
    assert!(report.contains("the packages did not arrive."), "{report}");
    svc.stop().unwrap();

    let svc = serve(&w);
    std::thread::sleep(LOOK);
    assert_eq!(builds(&w), 1, "one try per version");
    // The button tries again.
    p.build_ends(0, "STEP 1/1: FROM scratch");
    let answer = local(&svc, &Request::post("/api/v1/image/build", "{}"));
    assert_eq!(answer.status, 202);
    let job = ended(&svc, JobKind::SetupImageBuild);
    assert_eq!(job.state, JobState::Done, "{job:?}");
    assert_eq!(renew::failed(&w.ctx()), None);
    svc.stop().unwrap();
}

#[test]
fn the_appimage_before_gets_its_image_back() {
    covers!("F-RUN-07");
    let (w, p) = updated();
    let (image, previous) = (w.paths().session_image(), w.paths().previous_image());
    put(&w, &p, OLDER, &previous, &image::source_hash());
    let svc = serve(&w);
    ended(&svc, JobKind::SetupDoctorRun);
    assert_eq!(p.tagged(&image).as_deref(), Some(OLDER));
    assert_eq!(p.tagged(&previous).as_deref(), Some(OLD));
    quiet(&svc, &w, "swapped");
    svc.stop().unwrap();
}

/// First rule: a host whose image is of this version, a first install and
/// one with the switch off start no job and leave no file.
#[test]
fn any_other_host_sees_no_job() {
    covers!("F-RUN-07");
    type Prepare = fn() -> World;
    let hosts: [(&str, Prepare); 3] = [
        ("current", || {
            let w = World::new();
            programs(&w);
            let p = w.run().podman();
            put(
                &w,
                &p,
                OLD,
                &w.paths().session_image(),
                &image::source_hash(),
            );
            w
        }),
        ("a first install", || {
            let w = World::new();
            programs(&w);
            w
        }),
        ("switched off", || {
            let (w, _) = updated();
            w.config("schema = 1\n\n[app]\nbuild_image = false\n");
            w
        }),
    ];
    for (what, prepare) in hosts {
        let w = prepare();
        let svc = serve(&w);
        quiet(&svc, &w, what);
        let doctor = svc.shared().jobs.last_finished(JobKind::SetupDoctorRun);
        assert!(doctor.is_none(), "{what}");
        svc.stop().unwrap();
        let note = w.paths().data_dir.join("setup/image.failed");
        assert!(!note.exists(), "{what}");
    }
}
