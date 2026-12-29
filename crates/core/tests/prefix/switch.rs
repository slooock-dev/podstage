//! The switches between prefix kinds: what each moves, lists and commits,
//! and every guard that refuses one with nothing moved.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::config::PrefixMode;
use podstage_proto::Code;
use podstage_proto::api::PrefixReport;
use podstage_testkit::{Tree, covers};

use crate::support::*;

/// Stream-a's prefix is the newer one.
fn two_prefixes(f: &Fix) {
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    age(&f.p("stream-b", "example-game"));
}

fn to_shared(f: &Fix) -> podstage_core::error::Result<PrefixReport> {
    to_shared_of(f, "example-game")
}

#[test]
fn test_to_shared_moves_the_newest_prefix_and_lists_the_rest() {
    covers!("F-SAV-10", "R-PFX-02", "R-PFX-01");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    let done = to_shared(&f).unwrap();
    assert!(done.waiting.is_empty(), "{done:?}");
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("from stream-a")
    );
    assert!(!exists(&f.p("stream-a", "example-game")));
    assert_eq!(
        marker(&f.p("stream-b", "example-game")).as_deref(),
        Some("from stream-b")
    );
    assert_eq!(f.mode("example-game"), PrefixMode::Shared);
    let j = f.switch_json("example-game");
    assert_eq!(j["step"], "done");
    assert_eq!(j["method"], "rename");
    assert_eq!(j["sandbox"], "stream-a");
    assert_eq!(j["pin"], "GE-Proton9-20");
    let listed = f.backups("example-game");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        listed[0]["path"],
        f.p("stream-b", "example-game").to_str().unwrap()
    );
    assert_eq!(listed[0]["why"], "not chosen");
    assert_eq!(listed[0]["sandbox"], "stream-b");
    assert!(listed[0]["size"].as_u64().unwrap() > 0);
    assert_eq!(done.backups.len(), 1);
    // A second change begins: the finished journal moves into the history.
    to_parallel_of(&f, "example-game", true).unwrap();
    assert_eq!(f.journals("example-game").len(), 1);
    assert!(
        f.journals("example-game")[0].starts_with("0000-")
            && f.journals("example-game")[0].ends_with("-to_shared.json")
    );
    assert_eq!(f.mode("example-game"), PrefixMode::Parallel);
}

#[test]
fn test_backup_before_replace() {
    covers!("R-PFX-01");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    // A leftover under the game's id: never this game's new prefix.
    make_prefix(&f.s("example-game"), "a removed game's");
    let sv = f.data().join("saves/_shared/example-game");
    put(&sv.join("state.json"), "{}\n");
    to_shared(&f).unwrap();
    let j = f.switch_json("example-game");
    let replaced = j["replaced"].as_str().unwrap();
    let vault_replaced = j["vault_replaced"].as_str().unwrap();
    assert_eq!(
        replaced,
        f.game_dir("example-game")
            .join("prefix.replaced-20270115T080000Z")
            .to_str()
            .unwrap()
    );
    assert_eq!(
        marker(std::path::Path::new(replaced)).as_deref(),
        Some("a removed game's")
    );
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("from stream-a")
    );
    assert!(exists(
        &std::path::Path::new(vault_replaced).join("state.json")
    ));
    let why: Vec<(String, String)> = f
        .backups("example-game")
        .iter()
        .map(|e| {
            (
                e["path"].as_str().unwrap().to_owned(),
                e["why"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(
        why.contains(&(replaced.to_owned(), "replaced".to_owned())),
        "{why:?}"
    );
    assert!(
        why.contains(&(vault_replaced.to_owned(), "replaced".to_owned())),
        "{why:?}"
    );
}

#[test]
fn test_switch_refused_while_the_prefix_is_held_or_a_desktop_process_uses_it() {
    covers!("R-PFX-04", "F-SAV-09", "R-PLK-07");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    // The prefix folders of both sandboxes. The appid carry before a switch
    // writes its record beside them, also for a switch refused after it.
    let steam = |f: &Fix| -> Vec<Tree> {
        ["stream-a", "stream-b"]
            .iter()
            .map(|s| Tree::of(&f.home(s).join(".local/share/Steam")))
            .collect()
    };
    let before = steam(&f);
    let held = game_holds(&f.ctx(), &f.s("example-game"));
    let e = to_shared(&f).unwrap_err();
    assert_eq!(e.code, Code::LockBusy, "{e:?}");
    drop(held);
    // A Wine of the desktop in stream-a's prefix.
    let pfx = f.p("stream-a", "example-game").join("pfx");
    f.w.procs()
        .add_complete(2001, "wine64")
        .environ([("WINEPREFIX", pfx.to_str().unwrap())]);
    let e = to_shared(&f).unwrap_err();
    assert_eq!(e.code, Code::DesktopUsesPrefix, "{e:?}");
    assert!(e.detail.contains("pid 2001"), "{}", e.detail);
    for (was, is) in before.iter().zip(steam(&f)) {
        was.assert_same(&is);
    }
    assert!(!exists(&f.s("example-game")));
    assert!(!exists(&f.game_dir("example-game").join("switch.json")));
    assert_eq!(f.mode("example-game"), PrefixMode::Parallel);
}

#[test]
fn test_switch_refused_while_a_foreign_session_runs() {
    covers!("R-PFX-04");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    f.old_session_runs();
    let e = to_shared(&f).unwrap_err();
    assert_eq!(e.code, Code::OtherSession, "{e:?}");
    let g = fix(EXAMPLE);
    two_prefixes(&g);
    g.session_runs("stream-b");
    let e = to_shared(&g).unwrap_err();
    assert_eq!(e.code, Code::SessionRunning, "{e:?}");
    for w in [&f, &g] {
        assert!(!exists(&w.s("example-game")));
        assert!(exists(&w.p("stream-a", "example-game")));
        assert!(!exists(&w.game_dir("example-game").join("switch.json")));
    }
}

#[test]
fn test_a_prefix_named_in_env_is_never_switched_and_no_commit_clears_env() {
    covers!("R-PFX-04");
    let umu = r#"
[[game]]
id = "sample-quest"
name = "Sample Quest"
kind = "umu"
target = "/srv/games/quest/Quest.exe"
prefix_mode = "parallel"

[game.env]
WINEPREFIX = "${SANDBOX_HOME}/Games/umu/umu-default"
"#;
    let f = fix(umu);
    make_prefix(&f.home("stream-a").join("Games/umu/umu-default"), "umu");
    let e = to_shared_of(&f, "sample-quest").unwrap_err();
    assert_eq!(e.code, Code::NotSwitchable, "{e:?}");
    assert!(e.detail.contains("WINEPREFIX"), "{}", e.detail);
    assert!(exists(
        &f.home("stream-a").join("Games/umu/umu-default/pfx")
    ));
    // A commit keeps every env key.
    let f = fix(&format!("{EXAMPLE}\n[game.env]\nDXVK_HUD = \"fps\"\n"));
    two_prefixes(&f);
    to_shared(&f).unwrap();
    assert_eq!(
        f.game("example-game")
            .env
            .get("DXVK_HUD")
            .map(String::as_str),
        Some("fps")
    );
    to_parallel_of(&f, "example-game", false).unwrap();
    assert_eq!(
        f.game("example-game")
            .env
            .get("DXVK_HUD")
            .map(String::as_str),
        Some("fps")
    );
}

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
source = "desktop-steam"
own_files = ["@D/pfx/drive_c/settings.ini", "/srv/games/quest/other.ini"]
"#;

#[test]
fn test_detach_copies_the_desktop_prefix_and_leaves_it_as_it_is() {
    covers!("R-PFX-03", "F-SAV-10");
    let f = fix("");
    let d = f.root().join("desktop/compatdata/4242");
    // The stored base is read only in desktop; the detach drops it.
    let text = DESKTOP.replace("@D", d.to_str().unwrap());
    f.write_config(&format!("{text}prefix_base = \"parallel\"\n"));
    make_prefix(&d, "the desktop's");
    put(&d.join("pfx/drive_c/settings.ini"), "volume=3\n");
    symlink("drive_c", d.join("pfx/c_link")).unwrap();
    let before = Tree::of(&d);
    let done = detach_of(&f, "sample-quest").unwrap();
    assert!(done.waiting.is_empty(), "{done:?}");
    before.assert_same(&Tree::of(&d));
    let s = f.s("sample-quest");
    assert_eq!(marker(&s).as_deref(), Some("the desktop's"));
    assert_eq!(
        fs::read_link(s.join("pfx/c_link")).unwrap().to_str(),
        Some("drive_c")
    );
    let raw = fs::read_to_string(f.w.paths().config_file()).unwrap();
    assert!(
        !raw.contains("prefix_path") && !raw.contains("prefix_base"),
        "{raw}"
    );
    assert!(
        raw.contains("desktop_appid = 4242") && raw.contains("source = \"desktop-steam\""),
        "{raw}"
    );
    let g = f.game("sample-quest");
    assert_eq!(g.prefix().mode(), PrefixMode::Shared);
    assert_eq!(g.own_files[0], s.join("pfx/drive_c/settings.ini"));
    assert_eq!(g.own_files[1].to_str(), Some("/srv/games/quest/other.ini"));
    // The desktop's folder is never a backup.
    assert!(
        f.backups("sample-quest")
            .iter()
            .all(|e| e["path"] != d.to_str().unwrap())
    );
}

#[test]
fn test_to_parallel_sets_a_listed_backup_aside_and_keeps_the_template() {
    covers!("F-SAV-10", "R-PFX-01");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    to_shared(&f).unwrap();
    let b = f.p("stream-b", "example-game");
    to_parallel_of(&f, "example-game", true).unwrap();
    let aside = b.with_file_name(format!(
        "{}.backup-20270115T080000Z",
        b.file_name().unwrap().to_str().unwrap()
    ));
    assert!(
        !exists(&b),
        "the old backup is left where the sandbox runs its own prefix"
    );
    assert_eq!(marker(&aside).as_deref(), Some("from stream-b"));
    let listed: Vec<String> = f
        .backups("example-game")
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, vec![aside.to_str().unwrap().to_owned()]);
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("from stream-a")
    );
    assert_eq!(f.mode("example-game"), PrefixMode::Parallel);
    // Already per sandbox: nothing.
    let again = to_parallel_of(&f, "example-game", true).unwrap();
    assert!(again.backups.is_empty());
}

/// Lists stream-b's prefix as a not-chosen backup, the HOME spelled
/// through a link: the list keeps the spelling a root had before it was
/// respelled.
fn list_b_respelled(f: &Fix) -> std::path::PathBuf {
    let b = f.p("stream-b", "example-game");
    let alias = f.root().join("alias");
    symlink(f.home("stream-b"), &alias).unwrap();
    let spelled = alias.join(b.strip_prefix(f.home("stream-b")).unwrap());
    put(
        &f.game_dir("example-game").join("backups.json"),
        &serde_json::json!([{"path": spelled.to_str().unwrap(), "sandbox": "stream-b",
                             "why": "not chosen", "size": 30,
                             "measured": "2027-01-15T08:00:00+00:00"}])
        .to_string(),
    );
    spelled
}

#[test]
fn test_to_parallel_sets_aside_a_backup_listed_under_another_spelling_of_the_home() {
    covers!("F-SAV-10", "R-PFX-01");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    to_shared(&f).unwrap();
    list_b_respelled(&f);
    let b = f.p("stream-b", "example-game");
    to_parallel_of(&f, "example-game", true).unwrap();
    let aside = b.with_file_name(format!(
        "{}.backup-20270115T080000Z",
        b.file_name().unwrap().to_str().unwrap()
    ));
    assert!(
        !exists(&b),
        "the listed backup is left where the sandbox runs its own prefix"
    );
    assert_eq!(marker(&aside).as_deref(), Some("from stream-b"));
    let listed: Vec<String> = f
        .backups("example-game")
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, vec![aside.to_str().unwrap().to_owned()]);
}

#[test]
fn test_a_backup_listed_under_another_spelling_is_recorded_once() {
    covers!("F-SAV-10", "R-PFX-02");
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    let spelled = list_b_respelled(&f);
    to_shared(&f).unwrap();
    assert_eq!(
        marker(&f.s("example-game")).as_deref(),
        Some("from stream-a")
    );
    let listed = f.backups("example-game");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["path"], spelled.to_str().unwrap());
}

#[test]
fn test_an_unreadable_backups_list_refuses_every_switch_before_it_begins() {
    covers!("F-SAV-10", "R-PFX-02");
    let list = |f: &Fix, id: &str| f.game_dir(id).join("backups.json");
    // to_shared
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    put(&list(&f, "example-game"), "{not json");
    let homes = Tree::of(&f.data().join("homes"));
    let e = to_shared(&f).unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid, "{e:?}");
    assert!(
        e.detail
            .contains(list(&f, "example-game").to_str().unwrap()),
        "{}",
        e.detail
    );
    homes.assert_same(&Tree::of(&f.data().join("homes")));
    assert!(!exists(&f.s("example-game")));
    assert!(!exists(&f.game_dir("example-game").join("switch.json")));
    assert_eq!(f.mode("example-game"), PrefixMode::Parallel);
    // detach
    let f = fix("");
    let d = f.root().join("desktop/compatdata/4242");
    f.write_config(&DESKTOP.replace("@D", d.to_str().unwrap()));
    make_prefix(&d, "the desktop's");
    put(&list(&f, "sample-quest"), "");
    let e = detach_of(&f, "sample-quest").unwrap_err();
    assert_eq!(e.code, Code::StoreInvalid, "{e:?}");
    assert!(!exists(&f.s("sample-quest")));
    assert!(!exists(&f.game_dir("sample-quest").join("switch.json")));
    assert_eq!(f.mode("sample-quest"), PrefixMode::Desktop);
}

#[test]
fn test_a_copy_keeps_a_folder_without_owner_write() {
    covers!("R-PFX-03");
    use std::os::unix::fs::PermissionsExt;
    let f = fix(EXAMPLE);
    two_prefixes(&f);
    let a = f.p("stream-a", "example-game");
    let locked = a.join("pfx/drive_c/locked");
    put(&locked.join("inside.txt"), "kept\n");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    podstage_core::fsx::failpoint::split_devices();
    let got = to_shared(&f);
    podstage_core::fsx::failpoint::disarm();
    let copied = f.s("example-game").join("pfx/drive_c/locked");
    let mode = fs::symlink_metadata(&copied).map(|m| m.permissions().mode() & 0o7777);
    // Writable again, so the world's folder can be removed.
    for dir in [&locked, &copied] {
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
    }
    got.unwrap();
    assert_eq!(mode.unwrap(), 0o555);
    assert_eq!(
        fs::read_to_string(copied.join("inside.txt")).unwrap(),
        "kept\n"
    );
    // The source stays as the copied source's backup.
    assert_eq!(marker(&a).as_deref(), Some("from stream-a"));
}

#[test]
fn test_own_prefix_is_the_models_parallel_folder_in_every_mode() {
    covers!("R-PFX-07", "F-SAV-10");
    use podstage_core::games::model::{self, Game, Roots};
    let umu = r#"
[[game]]
id = "umu-a"
name = "Example Game Umu"
kind = "umu"
target = "/srv/games/umu-a/a.exe"
prefix_mode = "shared"
"#;
    let f = fix(umu);
    make_prefix(&f.s("umu-a"), "shared");
    // P(n) of a shared umu game: the folder the model gives its parallel
    // form, the one entry with prefix_mode = parallel.
    let ctx = f.ctx();
    let mut raw = podstage_core::config::load(&ctx).unwrap().games[0].clone();
    raw.prefix_mode = PrefixMode::Parallel;
    let parallel = Game::parse(&raw, &Roots::resolve(&ctx.paths)).unwrap();
    let b = model::parallel_dir(&f.home("stream-b"), &parallel).unwrap();
    put(&b.join("drive_c/marker.txt"), "stream-b's own");
    put(
        &f.game_dir("umu-a").join("backups.json"),
        &serde_json::json!([{"path": b.to_str().unwrap(), "sandbox": "stream-b",
                             "why": "not chosen", "size": 1, "measured": "2027-01-15T08:00:00+00:00"}])
        .to_string(),
    );
    to_parallel_of(&f, "umu-a", true).unwrap();
    let set = b.with_file_name(format!(
        "{}.backup-20270115T080000Z",
        b.file_name().unwrap().to_str().unwrap()
    ));
    assert_eq!(
        fs::read_to_string(set.join("drive_c/marker.txt")).unwrap(),
        "stream-b's own"
    );
    assert!(!exists(&b));
    assert_eq!(f.backups("umu-a")[0]["path"], set.to_str().unwrap());
    assert_eq!(f.mode("umu-a"), PrefixMode::Parallel);
}

#[test]
fn test_a_rerun_refuses_a_prefix_named_in_env() {
    covers!("R-PFX-02");
    let umu = |env: &str| {
        format!(
            "\n[[game]]\nid = \"sample-quest\"\nname = \"Sample Quest\"\nkind = \"umu\"\n\
             target = \"/srv/games/quest/Quest.exe\"\nprefix_mode = \"parallel\"\n{env}"
        )
    };
    // umu-run's default folder in stream-a: the prefix a to_shared moves.
    let journal_of = |f: &Fix| f.game_dir("sample-quest").join("switch.json");
    let f = (1..20)
        .map(|n| {
            let f = fix(&umu(""));
            make_prefix(
                &f.home("stream-a").join("Games/umu/umu-default"),
                "umu-run's",
            );
            podstage_core::fsx::failpoint::arm(n);
            let first = to_shared_of(&f, "sample-quest");
            podstage_core::fsx::failpoint::disarm();
            assert!(first.is_err(), "step {n}");
            f
        })
        .find(|f| exists(&journal_of(f)))
        .unwrap();
    assert_ne!(f.switch_json("sample-quest")["step"], "done");
    // Since then env names that folder: the user's prefix from here on.
    f.write_config(&umu(
        "\n[game.env]\nWINEPREFIX = \"${SANDBOX_HOME}/Games/umu/umu-default\"\n",
    ));
    let before = Tree::of(&f.data().join("homes"));
    let journal = f.switch_json("sample-quest");
    let e = to_shared_of(&f, "sample-quest").unwrap_err();
    assert_eq!(e.code, Code::MoveUnfinished, "{e:?}");
    assert!(e.detail.contains("WINEPREFIX"), "{}", e.detail);
    before.assert_same(&Tree::of(&f.data().join("homes")));
    assert_eq!(f.switch_json("sample-quest"), journal);
    assert!(!exists(&f.s("sample-quest").join("pfx")));
    assert_eq!(f.mode("sample-quest"), PrefixMode::Parallel);
}
