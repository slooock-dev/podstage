//! The hint that an old config exists (F-CFG-13).

use std::fs;
use std::path::Path;

use podstage_core::ops::settings;
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx};
use podstage_testkit::covers;
use serde_json::Value;

fn ctx(root: &Path) -> Ctx {
    Ctx::system(Paths::under(root))
}

#[test]
fn test_hint_only_with_an_old_config_and_until_dismissed() {
    covers!("F-CFG-13");
    let dir = tempfile::Builder::new().prefix("hint").tempdir().unwrap();
    let ctx = ctx(dir.path());
    // No old config: no hint.
    assert!(!settings::hint(&ctx, Caller::Local).unwrap());
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(ctx.paths.old_config_file(), "not toml, never read {").unwrap();
    assert!(settings::hint(&ctx, Caller::Local).unwrap());
    // A damaged state file is no dismissal.
    let hints = ctx.paths.hints_file();
    assert_eq!(hints, ctx.paths.state_dir().join("hints.json"));
    fs::create_dir_all(hints.parent().unwrap()).unwrap();
    fs::write(&hints, "{").unwrap();
    assert!(settings::hint(&ctx, Caller::Local).unwrap());
    // Another schema is no dismissal either.
    fs::write(&hints, r#"{"schema":2,"old_config_dismissed":true}"#).unwrap();
    assert!(settings::hint(&ctx, Caller::Local).unwrap());
    settings::dismiss_hint(&ctx, Caller::Local).unwrap();
    assert!(!settings::hint(&ctx, Caller::Local).unwrap());
    let written: Value = serde_json::from_str(&fs::read_to_string(&hints).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({"schema": 1, "old_config_dismissed": true})
    );
    // Dismissing again is fine; the old file was never changed.
    settings::dismiss_hint(&ctx, Caller::Local).unwrap();
    assert!(!settings::hint(&ctx, Caller::Local).unwrap());
    assert_eq!(
        fs::read_to_string(ctx.paths.old_config_file()).unwrap(),
        "not toml, never read {"
    );
    // The dismissal is stored; without the old config there is no hint.
    fs::remove_file(ctx.paths.old_config_file()).unwrap();
    assert!(!settings::hint(&ctx, Caller::Local).unwrap());
}

#[test]
fn test_the_old_config_hint_hides_once_podstage_toml_holds_a_sandbox_or_game() {
    covers!("F-CFG-13");
    let dir = tempfile::Builder::new().prefix("hint").tempdir().unwrap();
    let ctx = ctx(dir.path());
    fs::create_dir_all(&ctx.paths.config_dir).unwrap();
    fs::write(ctx.paths.old_config_file(), "old").unwrap();
    // No podstage.toml: nothing carried.
    assert!(settings::hint(&ctx, Caller::Local).unwrap());
    let sandbox = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n";
    let game = "schema = 1\n\n[[game]]\nid = \"example-game\"\nname = \"Example Game\"\n\
                kind = \"proton\"\ntarget = \"/srv/games/example/Example.exe\"\n\
                compat_tool = \"GE-Proton9-20\"\nprefix_mode = \"shared\"\n";
    for (text, shown) in [(sandbox, false), (game, false), ("schema = 1\n", true)] {
        fs::write(ctx.paths.config_file(), text).unwrap();
        let hint = settings::hint(&ctx, Caller::Local).unwrap();
        assert_eq!(hint, shown, "{text}");
    }
}
