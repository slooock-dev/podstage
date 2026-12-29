//! What a running session refuses: the prune of the superseded images and
//! the move of the sandbox root. podman that does not answer counts as a
//! running session.

use podstage_core::run::Caller;
use podstage_core::{ops, sandbox};
use podstage_proto::Code;
use podstage_testkit::{World, covers};

use crate::{Quiet, ctx, read};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

#[test]
fn test_prune_and_root_move_refuse_while_a_session_runs() {
    covers!("R-SET-09");
    let w = World::new();
    w.config(CONFIG);
    w.sandbox("stream-a");
    let p = w.run().podman();
    let ctx = ctx(&w);
    p.image("aaaaaaaaaaaa0001")
        .name(&ctx.paths.session_image())
        .add();
    p.container("podstage-session-stream-a")
        .id("5e5000000001")
        .state("running")
        .image("aaaaaaaaaaaa0001")
        .session("stream-a")
        .add();
    let config = read(&ctx.paths.config_file());
    // Outside the system's temp folders, which a root move refuses first;
    // nothing is made there while a session refuses the move.
    let target = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("setup-running-{}", std::process::id()))
        .join("sandboxes");
    let err = ops::setup::prune_images(&ctx, Caller::Local).unwrap_err();
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    let err = sandbox::move_root(&ctx, &target, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    assert!(p.has_image("aaaaaaaaaaaa0001"));
    assert!(ctx.paths.data_dir.join("homes/stream-a").is_dir());
    assert!(!target.exists());
    assert_eq!(read(&ctx.paths.config_file()), config);

    // podman gives no answer: no answer is never "nothing runs".
    let w = World::new();
    w.config(CONFIG);
    w.sandbox("stream-a");
    w.run().on("podman", [""; 0]).no_answer();
    let ctx = crate::ctx(&w);
    let err = ops::setup::prune_images(&ctx, Caller::Local).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    let err = sandbox::move_root(&ctx, &target, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::NoAnswer, "{err}");
    assert!(ctx.paths.data_dir.join("homes/stream-a").is_dir());
}
