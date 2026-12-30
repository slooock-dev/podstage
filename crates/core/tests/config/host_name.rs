//! `host.name`: absent means the machine's name, made valid for Moonlight.

use std::sync::Arc;

use podstage_core::config;
use podstage_core::ops::play;
use podstage_core::run::{Caller, Ctx};
use podstage_testkit::covers;
use podstage_testkit::fake_procs::FakeProcs;
use tempfile::TempDir;

use super::{bytes, ctx, write_config};

fn on_machine(hostname: &str) -> (TempDir, Ctx) {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = ctx(dir.path());
    let procs = Arc::new(FakeProcs::new());
    procs.set_hostname(hostname);
    ctx.procs = procs;
    (dir, ctx)
}

fn shown(ctx: &Ctx) -> String {
    play::state(ctx, Caller::Local, Vec::new())
        .unwrap()
        .host
        .name
}

#[test]
fn test_an_absent_name_is_the_machines() {
    covers!("F-CFG-01");
    for (hostname, name) in [
        ("example_game", "example-game"),
        ("example-game\n", "example-game"),
        ("a\u{7}b\n", "ab"),
        ("", "podstage"),
        ("\n", "podstage"),
    ] {
        let (_dir, ctx) = on_machine(hostname);
        assert_eq!(shown(&ctx), name, "{hostname:?}");
    }
    // 62 bytes and a two-byte character: the cut falls before it.
    let long = format!("{}\u{e4}tail", "a".repeat(62));
    let (_dir, ctx) = on_machine(&long);
    assert_eq!(shown(&ctx), "a".repeat(62));
}

#[test]
fn test_a_set_name_wins() {
    covers!("F-CFG-01");
    let (_dir, ctx) = on_machine("example_game");
    write_config(&ctx, "schema = 1\n[host]\nname = \"My Stage\"\n");
    assert_eq!(shown(&ctx), "My Stage");
    write_config(&ctx, "schema = 1\n[host]\nname = \"podstage\"\n");
    assert_eq!(shown(&ctx), "podstage");
}

#[test]
fn test_writing_the_config_keeps_an_absent_name_absent() {
    covers!("F-CFG-01");
    let (_dir, ctx) = on_machine("example_game");
    write_config(&ctx, "schema = 1\n[host]\nmax_sessions = 2\n");
    config::update(&ctx, |c| {
        c.host.max_sessions = 4;
        Ok(())
    })
    .unwrap();
    let text = String::from_utf8(bytes(&ctx)).unwrap();
    assert!(text.contains("max_sessions = 4"), "{text}");
    assert!(!text.contains("name"), "{text}");
    assert_eq!(shown(&ctx), "example-game");
}
