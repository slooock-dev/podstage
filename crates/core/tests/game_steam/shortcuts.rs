//! The shortcut sync (F-GAM-08, R-GAM-20): the recorded cases byte for
//! byte, the guards that write nothing, foreign entries, a write cut
//! anywhere, the tool mapping, the account folder and the own-prefix
//! stamps (F-GAM-11).

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::config::{GameKind, PrefixMode, RawGame};
use podstage_core::fsx::failpoint;
use podstage_core::games::model::{Game, Roots};
use podstage_core::games::shortcuts::{self, SyncResult};
use podstage_core::sandbox::compat;
use podstage_core::steam::binvdf::{self, BinDoc, Field, Value};
use podstage_proto::{Code, GameId};
use podstage_testkit::covers;
use serde_json::{Value as Json, json};

use crate::fake_procs::Proc;
use crate::scene::{Scene, cases, golden, json as read_json, recorded, replace, steam_of};

pub const USER: &str = "sessions/stream-a/.local/share/Steam/userdata/12345678/config";
const LOGIN: &str = "sessions/stream-a/.local/share/Steam/config/loginusers.vdf";
const SANDBOX_CFG: &str = "sessions/stream-a/.local/share/Steam/config/config.vdf";
const STAMPS: &str = "sessions/stream-a/.local/share/podstage/own-prefix-stamps.json";

/// A recorded 0.10 entry in this program's form: native none,
/// `prefix_per_sandbox` parallel, else shared (an unpinned shared proton
/// entry with `proton_drift_ok`, as the global rule asks).
pub fn from_recording(e: &Json) -> RawGame {
    let s = |key: &str| e.get(key).and_then(Json::as_str).unwrap_or("").to_owned();
    let kind = match s("kind").as_str() {
        "native" => GameKind::Native,
        "umu" => GameKind::Umu,
        _ => GameKind::Proton,
    };
    let mode = if kind == GameKind::Native {
        PrefixMode::None
    } else if e.get("prefix_per_sandbox").and_then(Json::as_bool) == Some(true) {
        PrefixMode::Parallel
    } else {
        PrefixMode::Shared
    };
    let mut raw = raw(&s("id"), &s("name"), kind, &s("target"), mode);
    raw.args = s("args");
    raw.workdir = s("workdir");
    raw.compat_tool = s("compat_tool");
    raw.proton_drift_ok =
        kind == GameKind::Proton && mode == PrefixMode::Shared && raw.compat_tool.is_empty();
    let art = |slot: &str| {
        e.get("art")
            .and_then(|a| a.get(slot))
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_owned()
    };
    raw.art.grid = art("grid");
    raw.art.wide = art("wide");
    raw.art.hero = art("hero");
    raw.art.logo = art("logo");
    raw.art.icon = art("icon");
    raw
}

pub fn raw(id: &str, name: &str, kind: GameKind, target: &str, mode: PrefixMode) -> RawGame {
    RawGame {
        prefix_base: Default::default(),
        id: GameId::parse(id).unwrap(),
        name: name.to_owned(),
        kind,
        target: target.to_owned(),
        args: String::new(),
        workdir: String::new(),
        env: Default::default(),
        compat_tool: String::new(),
        prefix_mode: mode,
        prefix_path: String::new(),
        mounts: Vec::new(),
        art: Default::default(),
        host_lock: String::new(),
        saves: Vec::new(),
        own_files: Vec::new(),
        desktop_appid: 0,
        source: String::new(),
        source_ref: String::new(),
        proton_drift_ok: false,
        save_sync: true,
    }
}

/// The games of a recorded case, art paths opened below the scene's root.
fn recorded_games(s: &Scene, case: &Path) -> Vec<Game> {
    let args = read_json(&case.join("input/args.json"));
    let roots = Roots::resolve(&s.paths);
    let root = s.root.to_str().unwrap();
    args["games"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if let Some(art) = e.get_mut("art").and_then(Json::as_object_mut) {
                for v in art.values_mut() {
                    *v = json!(v.as_str().unwrap().replace("/fix", root));
                }
            }
            Game::parse(&from_recording(&e), &roots).unwrap()
        })
        .collect()
}

/// The sync result as `result.json` spells it, the root back to `/fix`.
fn result_json(s: &Scene, r: &SyncResult) -> Json {
    let root = s.root.to_str().unwrap();
    let fix = |v: &[String]| -> Vec<String> { v.iter().map(|l| l.replace(root, "/fix")).collect() };
    json!({
        "added": r.added,
        "problems": fix(&r.problems),
        "removed": r.removed,
        "skipped": r.skipped.replace(root, "/fix"),
        "updated": r.updated,
    })
}

pub fn refs(games: &[Game]) -> Vec<&Game> {
    games.iter().collect()
}

/// The world of the `fresh` recording: a logged-in sandbox, the host
/// Steam with its custom tool, three games.
pub fn fresh() -> (Scene, Vec<Game>) {
    let case = golden("shortcuts").join("fresh");
    let s = Scene::planted(&case);
    let games = recorded_games(&s, &case);
    (s, games)
}

fn entries(bytes: &[u8]) -> Vec<Value> {
    let doc = binvdf::parse(bytes).unwrap();
    match &doc.root[0].value {
        Value::Map(list) => list.iter().map(|f| f.value.clone()).collect(),
        _ => panic!("no shortcuts map"),
    }
}

fn field<'a>(entry: &'a Value, key: &str) -> Option<&'a Value> {
    match entry {
        Value::Map(fields) => fields
            .iter()
            .rev()
            .find(|f| f.key == key.as_bytes())
            .map(|f| &f.value),
        _ => None,
    }
}

fn text(v: &str) -> Value {
    Value::Str(v.as_bytes().to_vec())
}

fn f(key: &str, value: Value) -> Field {
    Field {
        key: key.as_bytes().to_vec(),
        value,
    }
}

fn shortcuts_file(list: Vec<Value>) -> Vec<u8> {
    let fields = list
        .into_iter()
        .enumerate()
        .map(|(i, v)| f(&i.to_string(), v))
        .collect();
    BinDoc {
        root: vec![f("shortcuts", Value::Map(fields))],
    }
    .to_bytes()
    .unwrap()
}

fn ours(appid: u32, name: &str, more: Vec<Field>) -> Value {
    let mut fields = vec![
        f("appid", Value::Int32(appid)),
        f("appname", text(name)),
        f("Exe", text("\"/srv/old\"")),
    ];
    fields.extend(more);
    fields.push(f("tags", Value::Map(vec![f("0", text("podstage"))])));
    Value::Map(fields)
}

#[test]
fn test_shortcut_files_match_the_recordings() {
    covers!("F-GAM-08", "R-GAM-20", "T-GAM-08", "T-GAM-10", "F-GAM-11");
    let all = cases("shortcuts");
    assert_eq!(all.len(), 4);
    for case in all {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let s = Scene::planted(&case);
        let games = recorded_games(&s, &case);
        let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games))
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        s.fake.finish();
        let want = read_json(&case.join("expected/result.json"));
        assert_eq!(result_json(&s, &got), want, "{name}");
        // The record of the written mappings is not in the recordings.
        let mut left = s.listing(&["sessions"]);
        left.retain(|l| !l.contains("/compat-written.json "));
        assert_eq!(left, recorded(&case, &["sessions"]), "{name}");
    }
}

#[test]
fn test_sync_refused_while_the_sandbox_steam_runs() {
    covers!("R-GAM-20");
    let (s, games) = fresh();
    let before = s.listing(&["sessions"]);
    for (procs, listing_fails) in [(vec![steam_of(&s.home())], false), (Vec::new(), true)] {
        let ctx = s.ctx_with(procs, listing_fails);
        let e = shortcuts::sync(&ctx, &s.home(), &refs(&games)).unwrap_err();
        assert_eq!(e.code, Code::SandboxSteamOpen, "{e:?}");
        assert_eq!(s.listing(&["sessions"]), before);
    }
    // The desktop's own Steam is not the sandbox's.
    let desktop = Proc::new(41, &[b"/usr/lib/steam/steam"]).home(b"/srv/elsewhere");
    let ctx = s.ctx_with(vec![desktop], false);
    shortcuts::sync(&ctx, &s.home(), &refs(&games)).unwrap();
}

#[test]
fn test_no_login_writes_nothing() {
    covers!("R-GAM-20", "T-GAM-11");
    let (s, games) = fresh();
    fs::remove_file(s.at(LOGIN)).unwrap();
    // Two account folders and the anonymous `0`: no account to pick.
    fs::create_dir_all(s.at("sessions/stream-a/.local/share/Steam/userdata/87654321")).unwrap();
    fs::create_dir_all(s.at("sessions/stream-a/.local/share/Steam/userdata/0")).unwrap();
    let before = s.listing(&["sessions"]);
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert_eq!(got.skipped, "no Steam login in the sandbox yet");
    assert_eq!(s.listing(&["sessions"]), before);

    // A login file that does not parse picks no account either.
    fs::write(s.at(LOGIN), "\"users\"\n{\n").unwrap();
    let before = s.listing(&["sessions"]);
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert!(
        got.skipped.ends_with("; nothing written"),
        "{}",
        got.skipped
    );
    assert_eq!(s.listing(&["sessions"]), before);

    // Without a login file the one numbered folder that is not `0` is the
    // account's.
    fs::remove_file(s.at(LOGIN)).unwrap();
    fs::remove_dir(s.at("sessions/stream-a/.local/share/Steam/userdata/87654321")).unwrap();
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert_eq!(got.skipped, "");
    assert!(s.at(USER).join("shortcuts.vdf").is_file());
}

#[test]
fn test_a_login_without_its_user_folder_names_the_folder() {
    // Logged in, but Steam has not made the account's folder yet: the line
    // names what is missing, not a login.
    covers!("R-GAM-20", "T-GAM-11");
    let (s, games) = fresh();
    fs::remove_dir_all(s.at("sessions/stream-a/.local/share/Steam/userdata/12345678")).unwrap();
    let before = s.listing(&["sessions"]);
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert_eq!(
        got.skipped,
        "the sandbox Steam has no user folder yet (userdata); it makes one at its next start"
    );
    assert_eq!(s.listing(&["sessions"]), before);
    // No userdata folder at all: the same.
    fs::remove_dir_all(s.at("sessions/stream-a/.local/share/Steam/userdata")).unwrap();
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert!(
        got.skipped
            .starts_with("the sandbox Steam has no user folder")
    );
}

#[test]
fn test_unparsable_file_untouched() {
    covers!("R-GAM-20", "T-GAM-10");
    let (s, games) = fresh();
    let garbage = b"\x00shortcuts\x00\x00\x01broken".to_vec();
    fs::write(s.at(USER).join("shortcuts.vdf"), &garbage).unwrap();
    let before = s.listing(&["sessions"]);
    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert!(got.skipped.contains("is unreadable"), "{}", got.skipped);
    assert!(got.skipped.ends_with("left as it is"), "{}", got.skipped);
    assert_eq!(fs::read(s.at(USER).join("shortcuts.vdf")).unwrap(), garbage);
    assert_eq!(s.listing(&["sessions"]), before);
    assert!(!s.at(STAMPS).exists());
}

#[test]
fn test_foreign_entries_keep_content_and_order() {
    covers!("R-GAM-20", "T-GAM-08", "F-GAM-08");
    let (s, games) = fresh();
    let example = games[0].appid();
    let gone = 3_141_260_276;
    // Another tool's entries: wire types Steam reads by width, a repeated
    // key, Steam's own fields; ours between them, one to update (Steam's
    // `LastPlayTime` kept) and one to remove.
    let first = Value::Map(vec![
        f("appid", Value::Int32(2_596_069_104)),
        f("AppName", text("Other Tool")),
        f("Scale", Value::Float32(1.5f32.to_bits())),
        f("Wide", Value::UInt64(1_099_511_627_783)),
        f("Signed", Value::Int64(-3)),
        f("Dup", text("one")),
        f("Dup", text("two")),
        f("tags", Value::Map(vec![f("0", text("favorite"))])),
    ]);
    let second = Value::Map(vec![
        f("appid", Value::Int32(77)),
        f("appname", text("Second Tool")),
    ]);
    let input = shortcuts_file(vec![
        first.clone(),
        ours(
            example,
            "Example Game",
            vec![f("LastPlayTime", Value::Int32(981_000_000))],
        ),
        ours(gone, "Removed Game", vec![]),
        second.clone(),
    ]);
    fs::write(s.at(USER).join("shortcuts.vdf"), &input).unwrap();
    fs::create_dir_all(s.at(USER).join("grid")).unwrap();
    fs::write(s.at(USER).join(format!("grid/{gone}p.png")), "art").unwrap();
    fs::write(s.at(USER).join(format!("grid/{gone}_hero.jpg")), "art").unwrap();
    let mut wanted = std::collections::BTreeMap::new();
    wanted.insert(gone, "GE-Proton9-20".to_owned());
    compat::set_mappings(&s.home(), &wanted, &Default::default()).unwrap();

    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert_eq!(got.removed, ["Removed Game"]);
    assert_eq!(got.updated, ["Example Game"]);
    let out = entries(&fs::read(s.at(USER).join("shortcuts.vdf")).unwrap());
    assert_eq!(out.len(), 5);
    assert_eq!(out[0], first, "foreign entries come back field for field");
    assert_eq!(out[1], second);
    let names: Vec<&Value> = out[2..]
        .iter()
        .map(|e| field(e, "appname").unwrap())
        .collect();
    assert_eq!(
        names,
        [
            &text("Example Game"),
            &text("Demo Racer"),
            &text("Sample Quest")
        ]
    );
    assert_eq!(
        field(&out[2], "LastPlayTime"),
        Some(&Value::Int32(981_000_000))
    );
    assert!(!s.at(USER).join(format!("grid/{gone}p.png")).exists());
    assert!(!s.at(USER).join(format!("grid/{gone}_hero.jpg")).exists());
    let cfg = String::from_utf8(fs::read(s.at(SANDBOX_CFG)).unwrap()).unwrap();
    assert!(!cfg.contains(&gone.to_string()), "{cfg}");

    // Unchanged input: the file keeps its inode.
    let ino = |p: PathBuf| std::os::unix::fs::MetadataExt::ino(&fs::metadata(p).unwrap());
    let before = ino(s.at(USER).join("shortcuts.vdf"));
    let again = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    assert!(again.updated.is_empty() && again.added.is_empty());
    assert_eq!(ino(s.at(USER).join("shortcuts.vdf")), before);
}

#[test]
fn test_interrupted_shortcut_write_keeps_the_old_file() {
    covers!("R-GAM-20", "F-GAM-08");
    let old = shortcuts_file(vec![ours(5, "Old Game", vec![])]);
    let (reference, games) = fresh();
    fs::write(reference.at(USER).join("shortcuts.vdf"), &old).unwrap();
    shortcuts::sync(&reference.ctx(), &reference.home(), &refs(&games)).unwrap();
    let new = fs::read(reference.at(USER).join("shortcuts.vdf")).unwrap();
    drop(reference);
    let mut cut_at_the_file = false;
    for n in 1.. {
        let (s, games) = fresh();
        fs::write(s.at(USER).join("shortcuts.vdf"), &old).unwrap();
        failpoint::arm(n);
        let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games));
        let fired = !failpoint::pending();
        failpoint::disarm();
        let now = fs::read(s.at(USER).join("shortcuts.vdf")).unwrap();
        assert!(now == old || now == new, "step {n}: a torn file");
        let names: Vec<String> = fs::read_dir(s.at(USER))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|n| n == "shortcuts.vdf" || n == "grid"),
            "step {n}: {names:?}"
        );
        if !fired {
            got.unwrap();
            assert_eq!(now, new);
            break;
        }
        assert!(got.is_err(), "step {n}");
        cut_at_the_file |= now == old && s.at(STAMPS).exists();
        // The next start writes it whole.
        shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
        assert_eq!(fs::read(s.at(USER).join("shortcuts.vdf")).unwrap(), new);
    }
    assert!(cut_at_the_file);
}

#[test]
fn test_a_name_with_a_nul_byte_is_refused() {
    covers!("R-GAM-20");
    let (s, _) = fresh();
    let mut r = raw(
        "example-game",
        "Example Game",
        GameKind::Proton,
        "/fix/games/Example Game/game.exe",
        PrefixMode::Shared,
    );
    r.proton_drift_ok = true;
    r.args = "-a\0b".to_owned();
    let g = Game::parse(&r, &Roots::resolve(&s.paths)).unwrap();
    let before = s.listing(&["sessions"]);
    let e = shortcuts::sync(&s.ctx(), &s.home(), &[&g]).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
    assert_eq!(s.listing(&["sessions"]), before);
}

#[test]
fn test_own_prefix_left_from_before_the_takeover() {
    covers!("T-GAM-20", "F-GAM-11", "F-SAV-12");
    let (s, games) = fresh();
    let example = &games[0];
    let own = s
        .home()
        .join(".local/share/Steam/steamapps/compatdata")
        .join(example.appid().to_string());
    let ctx = s.ctx();
    // No own prefix: nothing to judge.
    assert_eq!(shortcuts::own_prefix_used(&ctx, &s.home(), example), None);
    // A parallel game runs in its own prefix: never judged.
    assert_eq!(shortcuts::own_prefix_used(&ctx, &s.home(), &games[2]), None);

    // A `pfx` from before the first start with the shared prefix.
    fs::create_dir_all(own.join("pfx")).unwrap();
    let reg = own.join("pfx/system.reg");
    fs::write(&reg, "before").unwrap();
    touch(&reg, 1_000);
    assert_eq!(
        shortcuts::own_prefix_used(&ctx, &s.home(), example),
        Some(false)
    );
    shortcuts::sync(&ctx, &s.home(), &refs(&games)).unwrap();
    assert_eq!(
        shortcuts::own_prefix_used(&ctx, &s.home(), example),
        Some(false)
    );
    // A second start keeps the first stamp; a run there since is the
    // failure.
    touch(&reg, 2_000);
    shortcuts::sync(&ctx, &s.home(), &refs(&games)).unwrap();
    assert_eq!(
        shortcuts::own_prefix_used(&ctx, &s.home(), example),
        Some(true)
    );
    let stamps = read_json(&s.at(STAMPS));
    assert_eq!(stamps["example-game"]["stamp"], json!(1_000_000_000_000u64));
    assert!(stamps.get("sample-quest").is_none());

    // Stamped with no own prefix, one there now was made since.
    let s2 = fresh();
    shortcuts::sync(&s2.0.ctx(), &s2.0.home(), &refs(&s2.1)).unwrap();
    let own2 =
        s2.0.home()
            .join(".local/share/Steam/steamapps/compatdata")
            .join(s2.1[0].appid().to_string());
    fs::create_dir_all(own2.join("pfx")).unwrap();
    assert_eq!(
        shortcuts::own_prefix_used(&s2.0.ctx(), &s2.0.home(), &s2.1[0]),
        Some(true)
    );
    let raw_stamps = fs::read(s2.0.at(STAMPS)).unwrap();
    let root = s2.0.root.to_str().unwrap();
    assert_eq!(
        String::from_utf8(replace(&raw_stamps, root.as_bytes(), b"/fix")).unwrap(),
        "{\n \"example-game\": {\n  \"prefix\": \"/fix/data/games/example-game/prefix\",\n  \
         \"stamp\": null\n }\n}\n"
    );
}

fn touch(path: &Path, secs: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn test_grid_art_takes_only_pictures() {
    covers!("F-GAM-08");
    let (s, mut games) = fresh();
    // The config names the sandbox HOME: the art reader never looks there.
    s.config(&[], "");
    // A folder the session writes: a game puts a link, a fifo or any bytes
    // under the name an art value holds.
    let folder = s.at("games/Example Game");
    fs::create_dir_all(&folder).unwrap();
    let secret = s.at("keys/id_key");
    fs::create_dir_all(secret.parent().unwrap()).unwrap();
    fs::write(&secret, "PRIVATE KEY").unwrap();
    std::os::unix::fs::symlink(&secret, folder.join("grid.png")).unwrap();
    let fifo = folder.join("wide.png");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    fs::write(folder.join("hero.png"), "not a picture").unwrap();
    let in_home = s.home().join("Pictures/logo.png");
    fs::create_dir_all(in_home.parent().unwrap()).unwrap();
    fs::copy(s.at("art/example-grid.png"), &in_home).unwrap();
    // A link to a picture outside every fence is followed.
    std::os::unix::fs::symlink(s.at("art/example-grid.png"), folder.join("icon.png")).unwrap();
    let path = |p: &Path| p.to_str().unwrap().to_owned();
    let art = &mut games[0].art;
    art.grid = path(&folder.join("grid.png"));
    art.wide = path(&fifo);
    art.hero = path(&folder.join("hero.png"));
    art.logo = path(&in_home);
    art.icon = path(&folder.join("icon.png"));

    let got = shortcuts::sync(&s.ctx(), &s.home(), &refs(&games)).unwrap();
    let appid = games[0].appid();
    let mut names: Vec<String> = fs::read_dir(s.at(USER).join("grid"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, [format!("{appid}_icon.png")]);
    assert_eq!(
        fs::read(s.at(USER).join(format!("grid/{appid}_icon.png"))).unwrap(),
        fs::read(s.at("art/example-grid.png")).unwrap()
    );
    let wanted = [
        ("grid", folder.join("grid.png")),
        ("wide", fifo.clone()),
        ("hero", folder.join("hero.png")),
        ("logo", in_home.clone()),
    ];
    assert_eq!(got.problems.len(), wanted.len(), "{:?}", got.problems);
    for (line, (slot, src)) in got.problems.iter().zip(&wanted) {
        let head = format!("example-game: {slot} art not copied ({}): ", src.display());
        assert!(line.starts_with(&head), "{line}");
    }
    assert_eq!(fs::read(&secret).unwrap(), b"PRIVATE KEY");
}
