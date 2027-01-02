//! A build beside the active image: the switch of the tags, the offline
//! check before it, the way back to the image before, and what goes
//! afterwards. Driven through the podman table: what its tags name after
//! each way out is what a session start would get.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use podstage_core::error::Result;
use podstage_core::locks::{self, Mode};
use podstage_core::podman::image::{self, IMAGE_LABEL, SRC_HASH_LABEL};
use podstage_core::podman::renew::{self, Due};
use podstage_core::run::{Cmd, Ctx, Outcome, Runner, Stream};
use podstage_proto::Code;
use podstage_testkit::fake_run::failed;
use podstage_testkit::{PodmanFake, Quiet, World, covers};

use crate::fixtures::IMAGE;

const PREVIOUS: &str = "localhost/podstage-session:previous";
const NEXT: &str = "localhost/podstage-session:next";

/// The image of another version, the active one before a build.
const OLD: &str = "aaaaaaaaaaaa0001";
/// The one before that.
const OLDER: &str = "bbbbbbbbbbbb0002";

fn put(p: &PodmanFake, id: &str, tag: Option<&str>, source: &str) {
    let image = p
        .image(id)
        .label(IMAGE_LABEL, IMAGE)
        .label(SRC_HASH_LABEL, source);
    match tag {
        Some(tag) => image.name(tag).add(),
        None => image.add(),
    }
}

/// An update: the active image is of the version before, `:previous` of
/// the one before that.
fn updated() -> (World, PodmanFake) {
    let w = World::new();
    let p = w.run().podman();
    put(&p, OLD, Some(IMAGE), "old");
    put(&p, OLDER, Some(PREVIOUS), "older");
    (w, p)
}

fn built(w: &World) -> usize {
    let calls = w.run().calls();
    calls
        .iter()
        .filter(|c| c.args.first().is_some_and(|a| a == "build"))
        .count()
}

fn session_on(p: &PodmanFake, image: &str, state: &str) {
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .state(state)
        .image(image)
        .session("stream-a")
        .add();
}

#[test]
fn test_a_build_becomes_the_active_image_and_the_active_one_the_previous() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    renew::image(&w.ctx(), &Quiet).unwrap();
    let new = p.tagged(IMAGE).unwrap();
    assert!(new != OLD && new != OLDER);
    assert!(!image::is_stale(&w.ctx()).unwrap());
    assert_eq!(p.tagged(PREVIOUS).as_deref(), Some(OLD));
    // The build's own tag and the image before the previous one are gone.
    assert_eq!(p.tagged(NEXT), None);
    assert_eq!(p.image_ids(), [OLD.to_owned(), new]);

    // A first build has nothing to keep.
    let w = World::new();
    let p = w.run().podman();
    renew::image(&w.ctx(), &Quiet).unwrap();
    assert!(p.tagged(IMAGE).is_some());
    assert_eq!((p.tagged(PREVIOUS), p.tagged(NEXT)), (None, None));
}

#[test]
fn test_a_build_that_fails_leaves_both_images() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    p.build_ends(1, "podstage: no network");
    let e = renew::image(&w.ctx(), &Quiet).unwrap_err();
    assert!(e.detail.contains("no network"), "{e}");
    assert_eq!(p.tagged(IMAGE).as_deref(), Some(OLD));
    assert_eq!(p.tagged(PREVIOUS).as_deref(), Some(OLDER));
    assert_eq!(p.image_ids(), [OLD, OLDER]);
}

#[test]
fn test_an_image_that_fails_its_check_is_not_switched_to() {
    covers!("F-RUN-05", "F-RUN-07");
    let sound = podstage_testkit::fake_podman::SOUND_REPORT;
    let with = |line: &str| {
        let kind = line.split('\t').next().unwrap();
        let rest = sound.lines().filter(|l| !l.starts_with(kind));
        rest.chain([line]).collect::<Vec<_>>().join("\n")
    };
    for (status, report, why) in [
        (1, "error\tno bwrap on PATH\n".to_owned(), "no bwrap"),
        (1, with("error\tvulkaninfo failed"), "vulkaninfo failed"),
        (0, with("sandbox\tfail\tbwrap cannot nest"), "cannot nest"),
        (0, with("audio\tfail\tno pipewire on PATH"), "no pipewire"),
        (0, with("kcmp\tfail\terrno 22"), "errno 22"),
        (0, with("encoder\terror\tno stream host"), "no stream host"),
        // A report cut short is no pass.
        (0, "device\t0\tcpu\tnone\tllvmpipe\n".to_owned(), "kcmp"),
        (127, String::new(), "127"),
    ] {
        let (w, p) = updated();
        p.check_ends(status, &report);
        let e = renew::image(&w.ctx(), &Quiet).unwrap_err();
        assert!(e.detail.contains(why), "{why}: {e}");
        assert_eq!(p.tagged(IMAGE).as_deref(), Some(OLD), "{why}");
        assert_eq!(p.tagged(PREVIOUS).as_deref(), Some(OLDER), "{why}");
        // What failed does not stay on the disk.
        assert_eq!(p.image_ids(), [OLD, OLDER], "{why}");
    }
}

/// A process that ends before its call number `left`: the call does not
/// come and nothing after it does.
struct Ends {
    inner: Arc<dyn Runner>,
    left: AtomicUsize,
}

impl Runner for Ends {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        let left = self
            .left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        assert!(left.is_ok(), "the process ends here");
        self.inner.run_lines(cmd, on_line)
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32> {
        self.inner.spawn_detached(cmd)
    }
}

/// `build` with the process ending before each of its podman calls in
/// turn: the active image is at every point the one before or `after`,
/// and the next build and prune come to the same end.
fn ends_at_every_call(scene: fn() -> (World, PodmanFake), fits: &dyn Fn(&str) -> bool) {
    let mut n = 0;
    loop {
        let (w, p) = scene();
        let ctx = Ctx {
            run: Arc::new(Ends {
                inner: w.ctx().run,
                left: AtomicUsize::new(n),
            }),
            ..w.ctx()
        };
        let whole = catch_unwind(AssertUnwindSafe(|| renew::image(&ctx, &Quiet))).is_ok();
        let active = p.tagged(IMAGE);
        let active = active.unwrap_or_else(|| panic!("no active image after {n} calls"));
        assert!(active == OLD || fits(&active), "{n}: {active}");

        // The next start builds or swaps if it still has to.
        if image::is_stale(&w.ctx()).unwrap() {
            renew::image(&w.ctx(), &Quiet).unwrap();
        }
        image::prune(&w.ctx()).unwrap();
        assert!(!image::is_stale(&w.ctx()).unwrap(), "{n}");
        assert!(p.image_ids().len() <= 2, "{n}: {:?}", p.image_ids());
        assert_eq!(
            p.tagged(NEXT).filter(|id| *id != p.tagged(IMAGE).unwrap()),
            None
        );
        if whole {
            assert!(n > 4, "the build made {n} calls only");
            return;
        }
        n += 1;
    }
}

#[test]
fn test_why_a_build_failed_is_kept_until_an_image_is_there() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    let ctx = w.ctx();
    assert_eq!(renew::failed(&ctx), None);
    p.build_ends(1, "error: a\npodstage: no network\nError: building");
    renew::image(&ctx, &Quiet).unwrap_err();
    assert_eq!(renew::failed(&ctx).as_deref(), Some("no network"));
    // Without a word of the recipe: podman's last line.
    p.build_ends(1, "STEP 1/2: FROM scratch\nError: no space left");
    renew::image(&ctx, &Quiet).unwrap_err();
    assert_eq!(renew::failed(&ctx).as_deref(), Some("Error: no space left"));
    p.build_ends(0, "");
    p.check_ends(1, "error\tno bwrap on PATH\n");
    renew::image(&ctx, &Quiet).unwrap_err();
    let why = renew::failed(&ctx).unwrap();
    assert!(why.ends_with("no bwrap on PATH"), "{why}");
    // A build another one holds off is no failed one.
    let held = image_lock(&w);
    let e = renew::image(&ctx, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::Busy);
    assert_eq!(renew::failed(&ctx), Some(why));
    drop(held);
    // That of another version's sources is none of this one.
    let note = ctx.paths.data_dir.join("setup/image.failed");
    std::fs::write(&note, "0123\nno network\n").unwrap();
    assert_eq!(renew::failed(&ctx), None);
    p.check_ends(0, podstage_testkit::fake_podman::SOUND_REPORT);
    renew::image(&ctx, &Quiet).unwrap();
    assert!(!note.exists());
    // A build that fails beside an image of this version: none is missing.
    p.build_ends(1, "podstage: no network");
    renew::image(&ctx, &Quiet).unwrap_err();
    assert_eq!(renew::failed(&ctx), None);
    assert!(!note.exists());
}

fn image_lock(w: &World) -> podstage_core::locks::FileGuard {
    let path = w.paths().data_dir.join("setup/image.lock");
    podstage_core::locks::file_lock(&path, Duration::ZERO).unwrap()
}

/// What the service does about the image at its start, and that the look
/// itself builds nothing.
#[test]
fn test_what_is_due_about_the_image() {
    covers!("F-RUN-05", "F-RUN-07");
    let due = |w: &World| {
        let due = renew::due(&w.ctx()).unwrap();
        assert_eq!(built(w), 0);
        due
    };
    let (w, p) = updated();
    assert_eq!(due(&w), Due::Build);
    let held = image_lock(&w);
    assert_eq!(renew::due(&w.ctx()).unwrap_err().code, Code::Busy);
    drop(held);
    // Once per version: a failed build is not due again.
    p.build_ends(1, "podstage: no network");
    renew::image(&w.ctx(), &Quiet).unwrap_err();
    assert_eq!(renew::due(&w.ctx()).unwrap(), Due::Nothing);

    // Switched off: no build, but the way back costs nothing.
    let off = "schema = 1\n\n[app]\nbuild_image = false\n";
    let (w, _) = updated();
    w.config(off);
    assert_eq!(due(&w), Due::Nothing);
    let (w, p) = went_back();
    w.config(off);
    assert_eq!(due(&w), Due::Swapped);
    assert_eq!(p.tagged(IMAGE).as_deref(), Some(OLDER));
    assert_eq!(due(&w), Due::Nothing);

    // A first install: the person starts that build.
    let w = World::new();
    w.run().podman();
    assert_eq!(due(&w), Due::Nothing);

    // An image of this version: two podman calls and no file.
    let w = World::new();
    let p = w.run().podman();
    put(&p, OLD, Some(IMAGE), &image::source_hash());
    assert_eq!(due(&w), Due::Nothing);
    assert_eq!(w.run().calls().len(), 2);
    assert!(!w.paths().data_dir.join("setup").exists());

    // A development variant is the developer's.
    let w = World::new();
    let p = w.run().podman();
    p.image(OLD)
        .name(IMAGE)
        .label(image::DEV_VARIANT_LABEL, "fake")
        .add();
    assert_eq!(due(&w), Due::Nothing);
}

#[test]
fn test_no_build_starts_by_itself_beside_a_session() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    renew::quiet(&w.ctx()).unwrap();
    session_on(&p, OLD, "running");
    assert_eq!(
        renew::quiet(&w.ctx()).unwrap_err().code,
        Code::SessionRunning
    );
    p.set_state("podstage-session-stream-a", "exited");
    renew::quiet(&w.ctx()).unwrap();
    // A start holds the global lock shared before its container is there.
    let start = locks::global(&w.ctx(), Mode::Shared, Duration::ZERO).unwrap();
    let ctx = w.ctx();
    let asked = std::thread::spawn(move || renew::quiet(&ctx).unwrap_err().code);
    assert_eq!(asked.join().unwrap(), Code::Busy);
    drop(start);
}

/// The command lines: the check gets nothing of the host, and a build
/// nobody waits for a low weight, its steps' containers too.
#[test]
fn test_the_check_is_offline_and_the_quiet_build_light() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, _) = updated();
    renew::image_low(&w.ctx(), true, &Quiet).unwrap();
    let calls: Vec<String> = w.run().calls().iter().map(Cmd::display).collect();
    let check = calls.iter().find(|c| c.starts_with("podman run")).unwrap();
    assert_eq!(
        check,
        "podman run --rm --pull=never --entrypoint /usr/local/bin/podstage-healthcheck \
         --log-driver=none --timeout 120 --security-opt label=disable --userns=keep-id \
         --security-opt unmask=/proc/* --network none --tmpfs /run:rw,mode=1777 \
         localhost/podstage-session:next"
    );
    let build = |calls: &[String]| calls.iter().find(|c| c.contains(" build ")).cloned();
    let plain = build(&calls).unwrap();
    assert!(
        plain.starts_with("podman build --cpu-shares 256 -t "),
        "{plain}"
    );

    // Under the unit the build leaves its cgroup, for one of low weight.
    let (w, p) = updated();
    w.run().on("systemd-run", ["--user"]).answer_with(|cmd| {
        assert!(cmd.timeout >= Duration::from_secs(7200));
        failed(1, "podstage: no network")
    });
    let mut ctx = w.ctx();
    ctx.paths.under_unit = true;
    renew::image_low(&ctx, false, &Quiet).unwrap_err();
    let calls: Vec<String> = w.run().calls().iter().map(Cmd::display).collect();
    let scoped = build(&calls).unwrap();
    let want = "systemd-run --user --scope --quiet --collect --nice=19 -p CPUWeight=20 \
                -p IOWeight=20 -- podman build -t localhost/podstage-session:next ";
    assert!(scoped.starts_with(want), "{scoped}");
    assert_eq!(renew::failed(&ctx).as_deref(), Some("no network"));
    // The button's build is not held back.
    renew::image(&ctx, &Quiet).unwrap();
    assert!(p.tagged(IMAGE).is_some_and(|id| id != OLD));

    // No systemd-run: it runs plain.
    let (w, _) = updated();
    w.run().on("systemd-run", ["--user"]).not_found();
    let mut ctx = w.ctx();
    ctx.paths.under_unit = true;
    renew::image_low(&ctx, false, &Quiet).unwrap();
    assert_eq!(built(&w), 1);
}

#[test]
fn test_a_stop_at_any_point_leaves_a_usable_image() {
    covers!("F-RUN-05", "F-RUN-07");
    ends_at_every_call(updated, &|id| id.starts_with("b017d"));
    ends_at_every_call(went_back, &|id| id == OLDER);
}

/// The AppImage before was started: `:previous` is of its sources.
fn went_back() -> (World, PodmanFake) {
    let w = World::new();
    let p = w.run().podman();
    put(&p, OLD, Some(IMAGE), "newer");
    put(&p, OLDER, Some(PREVIOUS), &image::source_hash());
    (w, p)
}

#[test]
fn test_the_way_back_swaps_and_builds_nothing() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = went_back();
    renew::image(&w.ctx(), &Quiet).unwrap();
    assert_eq!(built(&w), 0);
    assert_eq!(p.tagged(IMAGE).as_deref(), Some(OLDER));
    assert_eq!(p.tagged(PREVIOUS).as_deref(), Some(OLD));

    // The active image was removed by hand: the one before serves.
    let w = World::new();
    let p = w.run().podman();
    put(&p, OLDER, Some(PREVIOUS), &image::source_hash());
    renew::image(&w.ctx(), &Quiet).unwrap();
    assert_eq!(built(&w), 0);
    assert_eq!(p.tagged(IMAGE).as_deref(), Some(OLDER));
}

#[test]
fn test_a_second_build_of_a_version_keeps_the_way_back() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    renew::image(&w.ctx(), &Quiet).unwrap();
    let first = p.tagged(IMAGE).unwrap();
    renew::image(&w.ctx(), &Quiet).unwrap();
    assert_eq!(built(&w), 2);
    let second = p.tagged(IMAGE).unwrap();
    assert_ne!(first, second);
    assert_eq!(p.tagged(PREVIOUS).as_deref(), Some(OLD));
    assert_eq!(p.image_ids(), [OLD.to_owned(), second]);
}

#[test]
fn test_an_image_in_use_outlives_the_switch_until_the_prune() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    session_on(&p, OLDER, "running");
    // The build of another instance and an image without the label stay.
    p.image("cccccccccccc0003")
        .label(IMAGE_LABEL, "localhost/podstage-session-dev:latest")
        .add();
    p.image("dddddddddddd0004").add();
    renew::image(&w.ctx(), &Quiet).unwrap();
    assert!(p.has_image(OLDER), "a session runs on it");
    assert_eq!(
        p.state_of("podstage-session-stream-a").as_deref(),
        Some("running")
    );
    p.remove_container("podstage-session-stream-a");
    assert_eq!(image::prune(&w.ctx()).unwrap().count, 1);
    assert!(!p.has_image(OLDER));
    assert!(p.has_image("cccccccccccc0003") && p.has_image("dddddddddddd0004"));
    assert_eq!(p.tagged(PREVIOUS).as_deref(), Some(OLD));
}

#[test]
fn test_the_image_of_a_build_broken_off_goes() {
    covers!("F-RUN-05", "F-RUN-07");
    let (w, p) = updated();
    put(&p, "cccccccccccc0003", Some(NEXT), "half");
    put(&p, "dddddddddddd0004", None, "half");
    let pruned = image::prune(&w.ctx()).unwrap();
    assert_eq!((pruned.count, pruned.kept.len()), (2, 0));
    assert_eq!(p.image_ids(), [OLD, OLDER]);

    put(&p, "cccccccccccc0003", Some(NEXT), "half");
    renew::image(&w.ctx(), &Quiet).unwrap();
    assert!(!p.has_image("cccccccccccc0003"));
    assert_eq!(p.image_ids().len(), 2);
}
