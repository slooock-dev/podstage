//! The folders a config row names for a switch, walked from `/` with each
//! component judged before it is touched: a desktop folder or an own file
//! reached through a sandbox HOME or a folder of this program is never
//! read, copied or re-rooted.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::config::PrefixMode;
use podstage_proto::Code;
use podstage_testkit::covers;

use crate::support::*;

const DESKTOP: &str = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "proton"
target = "/srv/games/quest/Quest.exe"
compat_tool = "proton_experimental"
prefix_mode = "desktop"
prefix_path = "@D"
desktop_appid = 4242
own_files = [@OWN]
"#;

fn desktop(f: &Fix, d: &std::path::Path, own: &[&std::path::Path]) {
    let own: Vec<String> = own.iter().map(|p| format!("\"{}\"", p.display())).collect();
    f.write_config(
        &DESKTOP
            .replace("@D", d.to_str().unwrap())
            .replace("@OWN", &own.join(", ")),
    );
}

#[test]
fn test_detach_never_copies_a_folder_reached_through_a_sandbox_home() {
    covers!("R-PFX-07", "R-PFX-03");
    let f = fix("");
    // stream-a's own prefix; the desktop folder reaches it through a link.
    let inside = f
        .home("stream-a")
        .join(".local/share/Steam/steamapps/compatdata/4242");
    make_prefix(&inside, "stream-a's own");
    let desk = f.root().join("desktop");
    fs::create_dir_all(&desk).unwrap();
    symlink(
        f.home("stream-a").join(".local/share/Steam/steamapps"),
        desk.join("steamapps"),
    )
    .unwrap();
    desktop(&f, &desk.join("steamapps/compatdata/4242"), &[]);
    let e = detach_of(&f, "sample-quest").unwrap_err();
    assert_eq!(e.code, Code::PrefixChangeFailed, "{e:?}");
    assert!(e.detail.contains("sandbox HOME"), "{}", e.detail);
    assert!(!exists(&f.s("sample-quest")));
    assert!(!exists(&f.game_dir("sample-quest").join("switch.json")));
    assert_eq!(f.mode("sample-quest"), PrefixMode::Desktop);
    assert_eq!(marker(&inside).as_deref(), Some("stream-a's own"));
}

#[test]
fn test_detach_reroots_only_own_files_reached_outside_the_fence() {
    covers!("R-PFX-07", "R-PFX-03");
    let f = fix("");
    let d = f.root().join("desktop/compatdata/4242");
    make_prefix(&d, "the desktop's");
    put(&d.join("pfx/drive_c/settings.ini"), "volume=3\n");
    put(&d.join("pfx/drive_c/keys.ini"), "keys\n");
    // A folder in stream-a's HOME that links into the desktop's prefix: a
    // line through it is never walked, so it is no file below D.
    let via = f.home("stream-a").join("via");
    symlink(d.join("pfx/drive_c"), &via).unwrap();
    // A link outside the fence is followed as before.
    let outside = f.root().join("shortcut");
    symlink(d.join("pfx/drive_c"), &outside).unwrap();
    let plain = d.join("pfx/drive_c/settings.ini");
    let fenced = via.join("keys.ini");
    let linked = outside.join("keys.ini");
    desktop(&f, &d, &[&plain, &fenced, &linked]);
    detach_of(&f, "sample-quest").unwrap();
    let s = f.s("sample-quest");
    let g = f.game("sample-quest");
    assert_eq!(g.prefix().mode(), PrefixMode::Shared);
    assert_eq!(g.own_files[0], s.join("pfx/drive_c/settings.ini"));
    assert_eq!(
        g.own_files[1], fenced,
        "a line through a HOME was re-rooted"
    );
    assert_eq!(g.own_files[2], s.join("pfx/drive_c/keys.ini"));
}
