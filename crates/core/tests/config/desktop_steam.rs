//! `host.close_desktop_steam` in a new install and in one from before.

use std::fs;

use podstage_core::config;
use podstage_testkit::covers;

use super::{SANDBOX_A, bytes, ctx, write_config};

/// Only a new install leaves the desktop Steam open: a file without the
/// key, and an install of 0.10 without the new file, close it as before,
/// and the next write leaves both so.
#[test]
fn test_an_existing_install_still_closes_the_desktop_steam() {
    covers!("F-CFG-03");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let closes = || config::load(&ctx).unwrap().host.close_desktop_steam;
    assert!(!closes());
    write_config(&ctx, &format!("schema = 1\n{SANDBOX_A}"));
    assert!(closes());
    config::update(&ctx, |cfg| {
        cfg.host.max_sessions = 4;
        Ok(())
    })
    .unwrap();
    let written = String::from_utf8(bytes(&ctx)).unwrap();
    assert!(!written.contains("close_desktop_steam"), "{written}");
    assert!(closes());
    fs::remove_file(ctx.paths.config_file()).unwrap();
    fs::write(ctx.paths.old_config_file(), "").unwrap();
    assert!(closes());
    // Switched on in a new install, it stays on.
    fs::remove_file(ctx.paths.old_config_file()).unwrap();
    config::update(&ctx, |cfg| {
        cfg.host.close_desktop_steam = true;
        Ok(())
    })
    .unwrap();
    assert!(closes());
}
