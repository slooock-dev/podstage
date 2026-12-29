//! The podman preset of the fake runner, driven only through the callers
//! of the core's podman layer: what they return and what the table holds
//! afterwards say whether the preset answers as podman does.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use podstage_core::podman::calls::{self, INSTANCE_LABEL, Inspect, OLD_CONTAINER, SESSION_LABEL};
use podstage_core::podman::image::{self, IMAGE_LABEL, KeptWhy, SRC_HASH_LABEL};
use podstage_core::podman::{self};
use podstage_core::run::{Cmd, Ctx, Outcome};
use podstage_core::sys::Clock;
use podstage_proto::Code;
use podstage_testkit::{FakeProcs, FakeRun, FixedClock, PodmanFake, World, covers};

const T: Duration = Duration::from_secs(5);
const IMG_A: &str = "aaaaaaaaaaaa1111";
const IMG_B: &str = "bbbbbbbbbbbb2222";

fn bare_world() -> (World, PodmanFake) {
    let w = World::new();
    let p = w.run().podman();
    (w, p)
}

/// A world whose table holds `IMG_A`, tagged as the session image, and
/// `IMG_B`, untagged: containers are made from one of them.
fn world() -> (World, PodmanFake) {
    let (w, p) = bare_world();
    p.image(IMG_A).name(&w.paths().session_image()).add();
    p.image(IMG_B).add();
    (w, p)
}

/// A context over a bare runner, for a test that ends in an undeclared call.
fn bare() -> (tempfile::TempDir, Arc<FakeRun>, Ctx) {
    let dir = tempfile::tempdir().unwrap();
    let run = Arc::new(FakeRun::new());
    let ctx = Ctx {
        paths: podstage_core::paths::Paths::under(dir.path()),
        run: run.clone(),
        procs: Arc::new(FakeProcs::new()),
        clock: Arc::new(FixedClock::new()) as Arc<dyn Clock>,
    };
    (dir, run, ctx)
}

#[test]
fn test_every_state_reads_as_the_real_inspect_reads_it() {
    covers!("R-RUN-05");
    let rows = [
        ("running", Inspect::Running, true),
        ("paused", Inspect::Running, true),
        ("stopping", Inspect::Running, true),
        ("removing", Inspect::Running, true),
        ("zombie", Inspect::Running, true),
        ("created", Inspect::Dead, false),
        ("configured", Inspect::Dead, false),
        ("initialized", Inspect::Dead, false),
        ("exited", Inspect::Dead, false),
        ("stopped", Inspect::Dead, false),
        ("dead", Inspect::Dead, false),
    ];
    let (w, p) = world();
    for (i, (state, _, _)) in rows.iter().enumerate() {
        p.container(&format!("podstage-session-stream-{i}"))
            .id(&format!("c{i:011}"))
            .state(state)
            .session("stream-a")
            .image(IMG_A)
            .add();
    }
    let ctx = w.ctx();
    let listed = calls::ps_sessions(&ctx).unwrap();
    assert_eq!(listed.len(), rows.len());
    for (i, (state, inspect, live)) in rows.iter().enumerate() {
        let name = format!("podstage-session-stream-{i}");
        assert_eq!(calls::inspect(&ctx, &name, T), *inspect, "{state}");
        let row = listed.iter().find(|r| r.name == name).unwrap();
        assert_eq!(row.state, *state);
        assert_eq!(row.live(), *live, "{state}");
    }
    let running = podman::running(&ctx).unwrap();
    assert_eq!(running.sessions.len(), 5);
    assert!(!running.foreign);
}

#[test]
fn test_exited_container_is_dead_and_not_foreign() {
    covers!("R-RUN-05");
    let (w, p) = world();
    p.container(OLD_CONTAINER)
        .id("0ld000000001")
        .state("exited")
        .image(IMG_A)
        .add();
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .state("exited")
        .session("stream-a")
        .image(IMG_A)
        .add();
    let ctx = w.ctx();
    assert_eq!(calls::inspect(&ctx, OLD_CONTAINER, T), Inspect::Dead);
    let running = podman::running(&ctx).unwrap();
    assert!(running.sessions.is_empty());
    assert!(!running.foreign);

    // Live, the container of 0.10 is foreign; a session of another
    // instance is neither listed nor counted.
    p.set_state(OLD_CONTAINER, "running");
    p.container("podstage-session-dev-stream-b")
        .id("5e5000000002")
        .state("running")
        .session("stream-b")
        .instance("dev")
        .image(IMG_A)
        .add();
    let running = podman::running(&ctx).unwrap();
    assert!(running.foreign);
    assert!(running.sessions.is_empty());

    p.remove_container(OLD_CONTAINER);
    assert_eq!(calls::inspect(&ctx, OLD_CONTAINER, T), Inspect::Absent);
    assert!(!podman::running(&ctx).unwrap().foreign);
}

#[test]
fn test_a_session_label_that_is_no_sandbox_name_fails_the_listing() {
    let (w, p) = world();
    p.container("podstage-session-odd")
        .id("0dd000000001")
        .state("running")
        .label(SESSION_LABEL, "a/b")
        .label(INSTANCE_LABEL, "")
        .image(IMG_A)
        .add();
    let err = calls::ps_sessions(&w.ctx()).unwrap_err();
    assert_eq!(err.code, Code::Internal);
}

#[test]
fn test_init_pid_comes_from_the_table() {
    let (w, p) = world();
    p.container("podstage-session-stream-a")
        .id("5e5000000002")
        .session("stream-a")
        .image(IMG_A)
        .pid(4242)
        .add();
    p.container("podstage-session-stream-b")
        .id("5e5000000003")
        .session("stream-b")
        .image(IMG_A)
        .add();
    let ctx = w.ctx();
    assert_eq!(calls::init_pid(&ctx, "5e5000000002"), Some(4242));
    // podman names pid 0 for a container without a running init.
    assert_eq!(calls::init_pid(&ctx, "podstage-session-stream-b"), None);
    assert_eq!(calls::init_pid(&ctx, "podstage-session-gone"), None);
}

#[test]
fn test_stop_changes_the_table_and_a_missing_container_is_refused() {
    let (w, p) = world();
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .state("running")
        .session("stream-a")
        .image(IMG_A)
        .add();
    let ctx = w.ctx();
    assert_eq!(
        calls::stop(&ctx, "podstage-session-stream-a", 3),
        calls::Stopped::Done
    );
    assert_eq!(
        calls::inspect(&ctx, "podstage-session-stream-a", T),
        Inspect::Dead
    );
    assert!(podman::running(&ctx).unwrap().sessions.is_empty());
    assert_eq!(
        calls::stop(&ctx, "podstage-session-gone", 3),
        calls::Stopped::Absent
    );
}

#[test]
fn test_unknown_format_or_filter_fails_the_test() {
    let shapes: &[&[&str]] = &[
        &["ps", "-a", "--format", "table"],
        &["ps", "-a", "--filter", "status=exited", "--format", "json"],
        &["ps", "--format", "json"],
        &[
            "container",
            "inspect",
            "--format",
            "{{.State.ExitCode}}",
            "x",
        ],
        &["images", "--filter", "reference=x", "--format", "json"],
        &["image", "inspect", "--format", "{{.Id}}", "x"],
        &["rm", "-f", "--", "x"],
        &["image", "rm", "-f", "--", "x"],
        &["stop", "x"],
        &["volume", "ls"],
    ];
    for shape in shapes {
        let (_dir, run, ctx) = bare();
        run.podman();
        let cmd = Cmd::new("podman").args(shape.iter().copied());
        let err = catch_unwind(AssertUnwindSafe(|| {
            podstage_core::run::Runner::run(&*ctx.run, &cmd)
        }))
        .unwrap_err();
        let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(msg.contains("undeclared call"), "{shape:?}: {msg}");
        assert!(msg.contains(&cmd.display()), "{shape:?}: {msg}");
        assert_eq!(run.undeclared().len(), 1, "{shape:?}");
    }
}

#[test]
fn test_image_exists_agrees_with_the_image_table() {
    covers!("F-RUN-05");
    let (w, p) = bare_world();
    let ctx = w.ctx();
    let name = ctx.paths.session_image();
    // Missing: stale, and the table says so through `image exists`.
    assert!(image::is_stale(&ctx).unwrap());
    assert!(image::label(&ctx, &name, SRC_HASH_LABEL).unwrap().is_none());

    p.image(IMG_A)
        .name(&name)
        .label(SRC_HASH_LABEL, &image::source_hash())
        .add();
    assert!(!image::is_stale(&ctx).unwrap());
    assert_eq!(
        image::label(&ctx, &name, SRC_HASH_LABEL)
            .unwrap()
            .as_deref(),
        Some(image::source_hash().as_str())
    );
    // A label the image lacks reads as empty, a missing image as none.
    assert_eq!(
        image::label(&ctx, &name, "io.example.none")
            .unwrap()
            .as_deref(),
        Some("")
    );
    assert!(
        image::label(&ctx, "localhost/other:latest", "k")
            .unwrap()
            .is_none()
    );

    // A source hash that is not the embedded one, and a development variant.
    p.set_image_label(IMG_A, SRC_HASH_LABEL, "0000");
    assert!(image::is_stale(&ctx).unwrap());
    p.set_image_label(IMG_A, SRC_HASH_LABEL, &image::source_hash());
    p.set_image_label(IMG_A, image::DEV_VARIANT_LABEL, "fake");
    assert!(image::is_stale(&ctx).unwrap());

    p.remove_image(IMG_A);
    assert!(image::is_stale(&ctx).unwrap());
}

/// An untagged build of this instance's image.
fn superseded(p: &PodmanFake, ctx: &Ctx, id: &str, size: i64) {
    p.image(id)
        .label(IMAGE_LABEL, &ctx.paths.session_image())
        .size(size)
        .add();
}

#[test]
fn test_prune_through_the_fake_keeps_an_image_in_use() {
    covers!("F-RUN-05");
    let (w, p) = bare_world();
    let ctx = w.ctx();
    let name = ctx.paths.session_image();
    p.image(IMG_B)
        .name(&name)
        .label(IMAGE_LABEL, &name)
        .label(SRC_HASH_LABEL, &image::source_hash())
        .add();
    superseded(&p, &ctx, IMG_A, 1000);
    superseded(&p, &ctx, "cccccccccccc3333", 500);
    superseded(&p, &ctx, "dddddddddddd4444", 250);
    // A user's container keeps its image, a dead session container of this
    // instance does not, a dead one of another instance does.
    p.container("my-box")
        .id("b0b000000001")
        .state("exited")
        .image("cccccccccccc3333")
        .add();
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .state("exited")
        .image(IMG_A)
        .session("stream-a")
        .add();
    p.container("podstage-session-dev-stream-a")
        .id("5e5000000002")
        .state("exited")
        .image("dddddddddddd4444")
        .session("stream-a")
        .instance("dev")
        .add();

    let pruned = image::prune(&ctx).unwrap();
    assert_eq!(pruned.count, 1);
    assert_eq!(pruned.freed, 1000);
    assert_eq!(pruned.kept.len(), 2);
    let why = |id: &str| pruned.kept.iter().find(|k| k.id == id).map(|k| &k.why);
    assert_eq!(
        why("cccccccccccc3333"),
        Some(&KeptWhy::InUse {
            container: "my-box".into()
        })
    );
    assert_eq!(
        why("dddddddddddd4444"),
        Some(&KeptWhy::InUse {
            container: "podstage-session-dev-stream-a".into()
        })
    );
    // The table after: the removed image and its dead session container
    // are gone, everything kept is still there, the tagged build too.
    assert!(!p.has_image(IMG_A));
    assert!(!p.has_container("podstage-session-stream-a"));
    assert!(p.has_image("cccccccccccc3333") && p.has_image("dddddddddddd4444"));
    assert!(p.has_container("my-box") && p.has_image(IMG_B));
    // A second prune finds nothing new to remove.
    let again = image::prune(&ctx).unwrap();
    assert_eq!(again.count, 0);
    assert_eq!(again.kept.len(), 2);
}

#[test]
fn test_a_short_container_image_id_still_keeps_the_image() {
    covers!("F-RUN-05");
    let (w, p) = bare_world();
    let ctx = w.ctx();
    superseded(&p, &ctx, "AAAAAAAAAAAA1111", 10);
    // The container names its image by a short id in other case; the core
    // matches that way, so the table must too.
    p.container("my-box")
        .id("b0b000000001")
        .state("exited")
        .image("sha256:aaaaaaaaaaaa")
        .add();
    let pruned = image::prune(&ctx).unwrap();
    assert_eq!(pruned.count, 0);
    assert_eq!(
        pruned.kept[0].why,
        KeptWhy::InUse {
            container: "my-box".into()
        }
    );
    assert!(p.has_image("AAAAAAAAAAAA1111"));
}

#[test]
fn test_podman_refuses_removing_an_image_a_short_id_still_uses() {
    let (w, p) = bare_world();
    let ctx = w.ctx();
    superseded(&p, &ctx, IMG_A, 10);
    p.container("my-box")
        .id("b0b000000001")
        .state("exited")
        .image("aaaaaaaaaaaa")
        .add();
    let rm = Cmd::new("podman").args(["image", "rm", "--", IMG_A]);
    assert!(!matches!(
        podstage_core::run::Runner::run(&*ctx.run, &rm),
        Outcome::Ran { status: 0, .. }
    ));
    assert!(p.has_image(IMG_A));
    // A removal of a container that is not stopped is refused as well.
    let rm = Cmd::new("podman").args(["rm", "--", "b0b000000001"]);
    p.set_state("my-box", "running");
    assert!(!matches!(
        podstage_core::run::Runner::run(&*ctx.run, &rm),
        Outcome::Ran { status: 0, .. }
    ));
    assert!(p.has_container("my-box"));
}

#[test]
fn test_prune_waits_for_a_stop_then_removes_container_and_image() {
    covers!("F-RUN-05");
    let (w, p) = bare_world();
    let ctx = w.ctx();
    superseded(&p, &ctx, IMG_A, 10);
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .state("running")
        .image(IMG_A)
        .session("stream-a")
        .add();
    assert_eq!(image::prune(&ctx).unwrap_err().code, Code::SessionRunning);
    assert!(p.has_image(IMG_A));
    calls::stop(&ctx, "podstage-session-stream-a", 1);
    let pruned = image::prune(&ctx).unwrap();
    assert_eq!(pruned.count, 1);
    assert!(pruned.kept.is_empty());
    assert!(!p.has_image(IMG_A) && !p.has_container("podstage-session-stream-a"));
    // prune never forces
    for call in w.run().calls() {
        assert!(!call.args.iter().any(|a| a == "-f" || a == "--force"));
    }
}

#[test]
fn test_instance_label_without_session_label_is_not_a_session() {
    covers!("R-RUN-05");
    let (w, p) = world();
    p.container("not-a-session")
        .id("0e0000000001")
        .state("running")
        .image(IMG_A)
        .label(INSTANCE_LABEL, "")
        .add();
    let ctx = w.ctx();
    assert!(calls::ps_sessions(&ctx).unwrap().is_empty());
    assert!(podman::running(&ctx).unwrap().sessions.is_empty());
}

#[test]
fn test_a_non_default_instance_sees_only_its_own_sessions() {
    covers!("R-RUN-05");
    let (w, p) = world();
    let mut ctx = w.ctx();
    ctx.paths.instance = "dev".into();
    for (name, id, instance) in [
        ("podstage-session-stream-a", "5e5000000001", ""),
        ("podstage-session-dev-stream-b", "5e5000000002", "dev"),
        ("podstage-session-other-stream-c", "5e5000000003", "other"),
    ] {
        let sid = if instance.is_empty() {
            "stream-a"
        } else if instance == "dev" {
            "stream-b"
        } else {
            "stream-c"
        };
        p.container(name)
            .id(id)
            .state("running")
            .image(IMG_A)
            .session(sid)
            .instance(instance)
            .add();
    }
    let listed = calls::ps_sessions(&ctx).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sid.as_str(), "stream-b");
    assert_eq!(podman::running(&ctx).unwrap().sessions.len(), 1);
}

fn refused_by_builder(f: impl FnOnce(&PodmanFake)) -> String {
    let (_w, p) = bare_world();
    p.image(IMG_A).add();
    let err = catch_unwind(AssertUnwindSafe(|| f(&p))).unwrap_err();
    err.downcast_ref::<String>().cloned().unwrap_or_default()
}

#[test]
fn test_builders_refuse_what_podman_cannot_have() {
    let msg = refused_by_builder(|p| {
        p.container("x")
            .id("c00000000001")
            .image("ffffffffffff")
            .add();
    });
    assert!(msg.contains("not in the table"), "{msg}");
    let msg = refused_by_builder(|p| {
        p.container("x").id("c00000000001").image(IMG_A).add();
        p.container("x").id("c00000000002").image(IMG_A).add();
    });
    assert!(msg.contains("container name"), "{msg}");
    let msg = refused_by_builder(|p| {
        p.container("x").id("c00000000001").image(IMG_A).add();
        p.container("y").id("c00000000001").image(IMG_A).add();
    });
    assert!(msg.contains("container id"), "{msg}");
    let msg = refused_by_builder(|p| p.image(IMG_A).add());
    assert!(msg.contains("already in the table"), "{msg}");
    let msg = refused_by_builder(|p| {
        p.image(IMG_B)
            .name("localhost/a:1")
            .name("localhost/a:2")
            .add();
    });
    assert!(msg.contains("second tag"), "{msg}");
}

#[test]
fn test_a_label_listing_and_a_removal_by_tag_answer_as_podman() {
    let (w, p) = bare_world();
    let ctx = w.ctx();
    let name = ctx.paths.session_image();
    p.image(IMG_A).name(&name).label(IMAGE_LABEL, &name).add();
    p.image(IMG_B).label(IMAGE_LABEL, &name).add();
    p.image("0ld000000001")
        .name("localhost/podstage-runtime:latest")
        .label(SRC_HASH_LABEL, "abc")
        .add();
    p.container("my-box")
        .id("b0b000000001")
        .state("exited")
        .image("0ld000000001")
        .add();
    let run =
        |args: &[&str]| podstage_core::run::Runner::run(&*ctx.run, &Cmd::new("podman").args(args));
    let listed = |args: &[&str]| -> Vec<(String, serde_json::Value)> {
        let Outcome::Ran { status: 0, out, .. } = run(args) else {
            panic!("{args:?}")
        };
        let rows: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
        rows.into_iter()
            .map(|r| (r["Id"].as_str().unwrap().to_owned(), r["Names"].clone()))
            .collect()
    };
    // A key alone lists every image that has it, tagged or not; a value
    // narrows it.
    let by_value = format!("label={IMAGE_LABEL}={name}");
    let rows = listed(&["images", "--filter", &by_value, "--format", "json"]);
    assert_eq!(
        rows,
        [
            (IMG_A.to_owned(), serde_json::json!([name])),
            (IMG_B.to_owned(), serde_json::Value::Null)
        ]
    );
    let by_key = format!("label={SRC_HASH_LABEL}");
    let rows = listed(&["images", "--filter", &by_key, "--format", "json"]);
    assert_eq!(rows.len(), 1);

    // By tag the image goes; one a container uses stays, exit 2.
    let Outcome::Ran { status: 0, .. } = run(&["image", "rm", "--", &name]) else {
        panic!("rm by tag")
    };
    assert!(!p.has_image(IMG_A));
    let Outcome::Ran { status: 2, .. } = run(&["image", "rm", "--", "0ld000000001"]) else {
        panic!("rm of an image in use")
    };
    assert!(p.has_image("0ld000000001"));
}

#[test]
fn test_this_versions_tagged_build_is_never_removed_by_id() {
    let (_dir, run, ctx) = bare();
    let p = run.podman();
    let name = ctx.paths.session_image();
    p.image(IMG_A).name(&name).label(IMAGE_LABEL, &name).add();
    let cmd = Cmd::new("podman").args(["image", "rm", "--", IMG_A]);
    let err = catch_unwind(AssertUnwindSafe(|| {
        podstage_core::run::Runner::run(&*ctx.run, &cmd)
    }))
    .unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("undeclared call"), "{msg}");
    assert!(p.has_image(IMG_A));
}
