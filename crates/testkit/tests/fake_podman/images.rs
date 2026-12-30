//! The image table: existence, labels, pruning and the refusal to remove
//! an image in use.

use podstage_core::podman::calls;
use podstage_core::podman::image::{self, IMAGE_LABEL, KeptWhy, SRC_HASH_LABEL};
use podstage_core::run::{Cmd, Ctx, Outcome};
use podstage_proto::Code;
use podstage_testkit::{PodmanFake, covers};

use super::{IMG_A, IMG_B, bare_world};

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
    p.remove_image(IMG_A);
    p.image(IMG_A)
        .name(&name)
        .label(SRC_HASH_LABEL, "0000")
        .add();
    assert!(image::is_stale(&ctx).unwrap());
    p.remove_image(IMG_A);
    p.image(IMG_A)
        .name(&name)
        .label(SRC_HASH_LABEL, &image::source_hash())
        .label(image::DEV_VARIANT_LABEL, "fake")
        .add();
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
