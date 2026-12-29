//! The assistant's steps behind the screens: place, Steam shortcut, Steam
//! Input layout (F-CLT-03, F-CLT-10, R-CLT-07). Every Steam folder is a
//! temporary one; no test runs a real `pgrep`, `steam` or Steam tool.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use podstage_core::steam::binvdf::{self, BinDoc, Field, Value};
use podstage_remote::setup::{self, Shortcut, ShortcutError, ShortcutJob};
use podstage_remote::shortcut::{self, Written};
use podstage_remote::steaminput::{self, Layout};
use podstage_remote::{launchsh, update};
use podstage_testkit::{FakeRun, covers};

const ACCOUNT: &str = "12345";

fn s(v: &str) -> Value {
    Value::Str(v.as_bytes().to_vec())
}

fn field(key: &str, value: Value) -> Field {
    Field {
        key: key.as_bytes().to_vec(),
        value,
    }
}

/// A shortcut of another program, spelled as Steam writes some of its
/// keys: capitalised `AppName`, an Int32 `appid` with the top bit set.
fn foreign(name: &str, exe: &str) -> Value {
    Value::Map(vec![
        field("appid", Value::Int32(0x8000_1234)),
        field("AppName", s(name)),
        field("Exe", s(exe)),
        field("StartDir", s("\"/opt/example-game/\"")),
        field("LastPlayTime", Value::Int32(1_700_000_000)),
        field("tags", Value::Map(vec![field("0", s("favorite"))])),
    ])
}

fn shortcuts_file(entries: Vec<(&str, Value)>) -> Vec<u8> {
    let map = entries.into_iter().map(|(k, v)| field(k, v)).collect();
    BinDoc {
        root: vec![field("shortcuts", Value::Map(map))],
    }
    .to_bytes()
    .expect("bytes")
}

/// A HOME with one native Steam install and one account, its
/// `~/.steam/steam` a link to it as Steam makes it.
struct SteamHome {
    dir: tempfile::TempDir,
}

impl SteamHome {
    fn new() -> SteamHome {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(".local/share/Steam");
        fs::create_dir_all(root.join("userdata").join(ACCOUNT).join("config")).expect("account");
        fs::create_dir_all(root.join("userdata/0/config")).expect("no account");
        fs::create_dir_all(dir.path().join(".steam")).expect(".steam");
        std::os::unix::fs::symlink(&root, dir.path().join(".steam/steam")).expect("link");
        let data = dir.path().join("data");
        fs::create_dir_all(&data).expect("data");
        fs::write(data.join(update::CURRENT), "client").expect("client");
        launchsh::write(&data).expect("launch.sh");
        SteamHome { dir }
    }

    fn home(&self) -> &Path {
        self.dir.path()
    }

    fn root(&self) -> PathBuf {
        self.home().join(".local/share/Steam")
    }

    fn account(&self) -> PathBuf {
        self.root().join("userdata").join(ACCOUNT)
    }

    fn vdf(&self) -> PathBuf {
        self.account().join("config/shortcuts.vdf")
    }

    fn launcher(&self) -> PathBuf {
        self.home().join("data").join(launchsh::NAME)
    }

    fn job<'a>(&'a self, run: &'a FakeRun, launcher: &'a Path, by_steam: bool) -> ShortcutJob<'a> {
        ShortcutJob {
            runner: run,
            home: self.home(),
            launcher,
            by_steam,
            wait: Duration::from_millis(300),
            pause: Duration::from_millis(20),
        }
    }

    /// Valve's gamepad-with-mouse template, reduced to what the derive
    /// reads.
    fn valve_template(&self) {
        let dir = self.root().join("controller_base/templates");
        fs::create_dir_all(&dir).expect("templates");
        fs::write(dir.join(steaminput::SOURCE), VALVE).expect("template");
    }
}

const VALVE: &str = r#""controller_mappings"
{
	"version"		"3"
	"group"
	{
		"id"		"0"
		"mode"		"four_buttons"
		"inputs"
		{
			"button_a"
			{
				"activators"
				{
					"Full_Press"
					{
						"bindings"
						{
							"binding"		"xinput_button A"
						}
					}
				}
			}
		}
	}
	"group"
	{
		"id"		"7"
		"mode"		"absolute_mouse"
		"inputs"
		{
			"click"
			{
				"activators"
				{
					"Full_Press"
					{
						"bindings"
						{
							"binding"		"xinput_button JOYSTICK_RIGHT"
						}
					}
				}
			}
		}
	}
	"preset"
	{
		"id"		"0"
		"name"		"Default"
		"group_source_bindings"
		{
			"0"		"button_diamond active"
			"7"		"right_trackpad active"
		}
	}
}
"#;

fn steam_closed(run: &FakeRun) {
    run.on("pgrep", ["-x", "steam"]).ran(1, "", "");
}

fn steam_running(run: &FakeRun) {
    run.on("pgrep", ["-x", "steam"]).ran(0, "4242\n", "");
}

fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            out.extend(files_below(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

#[test]
fn test_create_shortcut_with_steam_running_writes_nothing() {
    covers!("R-CLT-07", "F-CLT-10", "F-CLT-02");
    let home = SteamHome::new();
    let original = shortcuts_file(vec![(
        "0",
        foreign("example-game", "\"/opt/example-game/run\""),
    )]);
    fs::write(home.vdf(), &original).expect("vdf");
    let before = files_below(home.home());
    let launcher = home.launcher();

    // Steam runs: the write refuses before it reads anything.
    let run = FakeRun::new();
    steam_running(&run);
    let refused = shortcut::write(&run, &home.account(), &launcher);
    assert!(refused.is_err_and(|e| e.contains("Steam is running")));
    // No answer from pgrep counts as running.
    let blind = FakeRun::new();
    blind.on("pgrep", ["-x", "steam"]).not_found();
    assert!(shortcut::write(&blind, &home.account(), &launcher).is_err());

    // Closing it is declined: nothing is written, Steam is not asked.
    let asked = AtomicBool::new(false);
    let declined = setup::create_shortcut(&home.job(&run, &launcher, false), &mut || {
        asked.store(true, Ordering::Release);
        false
    });
    assert_eq!(declined, Ok(Shortcut::Declined));
    assert!(asked.load(Ordering::Acquire));

    // Started through Steam: never asked, never closed. A `steam -shutdown`
    // is undeclared and would fail the test.
    let by_steam = setup::create_shortcut(&home.job(&run, &launcher, true), &mut || {
        panic!("a client Steam started must not ask to close it")
    });
    assert_eq!(by_steam, Ok(Shortcut::Declined));
    run.assert_no_undeclared();
    assert!(
        run.calls().iter().all(|c| c.program != "steam"),
        "{:?}",
        run.calls()
    );

    assert_eq!(fs::read(home.vdf()).expect("vdf"), original);
    assert_eq!(files_below(home.home()), before, "no art, backup or layout");
}

#[test]
fn test_foreign_shortcuts_stay_byte_identical() {
    covers!("F-CLT-10", "R-CLT-07");
    let home = SteamHome::new();
    // Keys as Steam leaves them after deletes: 0 and 5.
    let original = shortcuts_file(vec![
        ("0", foreign("example-game", "\"/opt/example-game/run\"")),
        ("5", foreign("other-game", "\"/opt/other-game/run\"")),
    ]);
    fs::write(home.vdf(), &original).expect("vdf");
    let launcher = home.launcher();
    let run = FakeRun::new();
    steam_closed(&run);

    let added = shortcut::write(&run, &home.account(), &launcher);
    assert_eq!(added, Ok(Written::Added));
    let written = fs::read(home.vdf()).expect("vdf");
    // Appended: everything before the closing marks is the old file.
    let body = original.get(..original.len() - 2).expect("body");
    assert!(
        written.starts_with(body),
        "foreign entries moved or changed"
    );
    let backup = home.account().join("config/shortcuts.vdf.podstage-backup");
    assert_eq!(fs::read(&backup).expect("backup"), original);

    let doc = binvdf::parse(&written).expect("parse");
    let Some(Value::Map(entries)) = doc.root.first().map(|f| &f.value) else {
        panic!("no shortcuts map");
    };
    let ours = entries.last().expect("our entry");
    assert_eq!(ours.key, b"6", "the next key after the largest");
    let Value::Map(fields) = &ours.value else {
        panic!("not a map")
    };
    let get = |k: &str| {
        fields
            .iter()
            .find(|f| f.key == k.as_bytes())
            .map(|f| &f.value)
    };
    let id = shortcut::appid(&launcher);
    assert_eq!(get("appid"), Some(&Value::Int32(id)));
    assert_eq!(get("appname"), Some(&s(shortcut::NAME)));
    assert_eq!(get("Exe"), Some(&s(&format!("\"{}\"", launcher.display()))));
    assert_eq!(
        get("tags"),
        Some(&Value::Map(vec![field("0", s(shortcut::TAG))]))
    );
    let grid = home.account().join("config/grid");
    for name in ["p.png", ".png", "_hero.png", "_logo.png", "_icon.png"] {
        let art = grid.join(format!("{id}{name}"));
        assert!(art.is_file(), "{}", art.display());
    }

    // Again: unchanged. After Steam added play time: updated in place, the
    // foreign entries as they were, Steam's own field kept.
    assert_eq!(
        shortcut::write(&run, &home.account(), &launcher),
        Ok(Written::Unchanged)
    );
    let mut doc = binvdf::parse(&written).expect("parse");
    if let Some(Value::Map(entries)) = doc.root.first_mut().map(|f| &mut f.value)
        && let Some(Field {
            value: Value::Map(fields),
            ..
        }) = entries.last_mut()
    {
        for f in fields.iter_mut() {
            if f.key == b"LastPlayTime" {
                f.value = Value::Int32(1_700_000_100);
            }
            if f.key == b"LaunchOptions" {
                f.value = s("--stale");
            }
        }
    }
    fs::write(home.vdf(), doc.to_bytes().expect("bytes")).expect("vdf");
    assert_eq!(
        shortcut::write(&run, &home.account(), &launcher),
        Ok(Written::Updated)
    );
    let again = binvdf::parse(&fs::read(home.vdf()).expect("vdf")).expect("parse");
    let old = binvdf::parse(&original).expect("parse");
    let map = |d: &BinDoc| match d.root.first().map(|f| f.value.clone()) {
        Some(Value::Map(m)) => m,
        _ => Vec::new(),
    };
    let (now, before) = (map(&again), map(&old));
    assert_eq!(now.get(..2), before.get(..2), "foreign entries unchanged");
    let text = format!("{:?}", now.get(2));
    assert!(
        text.contains("1700000100") && !text.contains("--stale"),
        "{text}"
    );
    assert_eq!(
        fs::read(&backup).expect("backup"),
        original,
        "the backup is taken once"
    );
}

#[test]
fn test_a_file_the_codec_cannot_reproduce_is_left_alone() {
    covers!("F-CLT-10");
    let home = SteamHome::new();
    let launcher = home.launcher();
    let run = FakeRun::new();
    steam_closed(&run);
    for bad in [&b"not a shortcuts file"[..], &[0x00, b's', 0x00, 0x08][..]] {
        fs::write(home.vdf(), bad).expect("vdf");
        assert!(shortcut::write(&run, &home.account(), &launcher).is_err());
        assert_eq!(fs::read(home.vdf()).expect("vdf"), bad);
    }
    // A link is never followed.
    let elsewhere = home.home().join("elsewhere.vdf");
    fs::write(&elsewhere, shortcuts_file(vec![])).expect("vdf");
    fs::remove_file(home.vdf()).expect("rm");
    std::os::unix::fs::symlink(&elsewhere, home.vdf()).expect("link");
    assert!(shortcut::write(&run, &home.account(), &launcher).is_err());
    assert_eq!(fs::read(&elsewhere).expect("vdf"), shortcuts_file(vec![]));
}

#[test]
fn test_create_shortcut_writes_every_account_once_and_its_layout() {
    covers!("F-CLT-10", "F-CLT-03");
    let home = SteamHome::new();
    home.valve_template();
    let launcher = home.launcher();
    let run = FakeRun::new();
    steam_closed(&run);
    let done = setup::create_shortcut(&home.job(&run, &launcher, false), &mut || {
        panic!("Steam is closed: nothing to ask")
    });
    let Ok(Shortcut::Written { shortcuts, layouts }) = done else {
        panic!("{done:?}");
    };
    // `~/.steam/steam` is the same install; account 0 is none.
    assert_eq!(shortcuts.len(), 1, "{shortcuts:?}");
    assert_eq!(shortcuts[0].1, Ok(Written::Added));
    assert_eq!(layouts.len(), 1);
    assert_eq!(layouts[0].1, Ok(Layout::Added));

    let templates = home.root().join("controller_base/templates");
    let made = fs::read_to_string(templates.join(steaminput::TEMPLATE)).expect("template");
    assert!(
        made.contains("\"binding\"\t\t\"mouse_button LEFT\""),
        "{made}"
    );
    assert!(made.contains("\"xinput_button A\""), "other bindings stay");
    assert!(!made.contains("JOYSTICK_RIGHT"));
    let set = fs::read_to_string(steaminput::configset(&home.root(), ACCOUNT)).expect("configset");
    assert!(set.contains("\"podstage\""), "{set}");
    assert!(set.contains(steaminput::TEMPLATE));
    run.assert_no_undeclared();
}

#[test]
fn test_a_layout_of_the_users_own_is_kept() {
    covers!("F-CLT-10");
    let home = SteamHome::new();
    home.valve_template();
    let path = steaminput::configset(&home.root(), ACCOUNT);
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    let own = "\"controller_config\"\n{\n\t\"example-game\"\n\t{\n\t\t\"template\"\t\t\"x.vdf\"\n\t}\n\t\"podstage\"\n\t{\n\t\t\"workshop\"\t\t\"123\"\n\t\t\"template\"\t\t\"y.vdf\"\n\t}\n}\n";
    fs::write(&path, own).expect("configset");
    let run = FakeRun::new();
    steam_closed(&run);
    assert_eq!(
        steaminput::write(&run, &home.root(), ACCOUNT, "podstage"),
        Ok(Layout::Kept)
    );
    assert_eq!(fs::read_to_string(&path).expect("configset"), own);

    // An entry naming another template only: pointed at ours, the rest of
    // the file as it was.
    let other = own.replace("\t\t\"workshop\"\t\t\"123\"\n", "");
    fs::write(&path, &other).expect("configset");
    assert_eq!(
        steaminput::write(&run, &home.root(), ACCOUNT, "podstage"),
        Ok(Layout::Updated)
    );
    let now = fs::read_to_string(&path).expect("configset");
    assert_eq!(now, other.replace("y.vdf", steaminput::TEMPLATE));
    let backup = path.with_file_name(format!("{}.podstage-backup", steaminput::CONFIGSET));
    assert_eq!(fs::read_to_string(backup).expect("backup"), other);

    // A changed Valve template is not guessed at.
    let twice = VALVE.replacen(
        "\"preset\"",
        "\"group\"\n\t{\n\t\t\"mode\"\t\t\"absolute_mouse\"\n\t}\n\t\"preset\"",
        1,
    );
    assert!(steaminput::derive(&twice).is_err());
}

#[test]
fn test_only_a_flatpak_steam_gets_no_shortcut() {
    covers!("F-CLT-10");
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(
        dir.path()
            .join(".var/app/com.valvesoftware.Steam/data/Steam"),
    )
    .expect("flatpak");
    let run = FakeRun::new();
    let launcher = dir.path().join(launchsh::NAME);
    let job = ShortcutJob {
        runner: &run,
        home: dir.path(),
        launcher: &launcher,
        by_steam: false,
        wait: Duration::from_millis(100),
        pause: Duration::from_millis(10),
    };
    assert_eq!(
        setup::create_shortcut(&job, &mut || true),
        Err(ShortcutError::SteamFlatpak)
    );
    assert!(run.calls().is_empty(), "nothing asked, nothing closed");
}

#[test]
fn test_steam_that_stays_open_falls_back_to_the_steam_tool() {
    covers!("F-CLT-10", "R-CLT-07");
    let home = SteamHome::new();
    let launcher = home.launcher();
    let run = FakeRun::new();
    steam_running(&run);
    run.on("steam", ["-shutdown"]).ran(0, "", "");
    run.on(setup::ADD_TOOL, Vec::<String>::new())
        .ran(0, "added\n", "");
    let done = setup::create_shortcut(&home.job(&run, &launcher, false), &mut || true);
    assert_eq!(done, Ok(Shortcut::Fallback("added".to_owned())));
    assert!(
        !home.vdf().exists(),
        "nothing written beside a running Steam"
    );

    let missing = FakeRun::new();
    steam_running(&missing);
    missing.on("steam", ["-shutdown"]).ran(0, "", "");
    missing
        .on(setup::ADD_TOOL, Vec::<String>::new())
        .not_found();
    let failed = setup::create_shortcut(&home.job(&missing, &launcher, false), &mut || true);
    assert!(
        matches!(failed, Err(ShortcutError::SteamRunning(_))),
        "{failed:?}"
    );
}

#[test]
fn test_steam_closed_after_consent_gets_the_shortcut() {
    covers!("R-CLT-07", "F-CLT-10");
    let home = SteamHome::new();
    let launcher = home.launcher();
    let run = FakeRun::new();
    // Running, then gone once asked to shut down.
    run.on("pgrep", ["-x", "steam"]).once().ran(0, "4242\n", "");
    run.on("pgrep", ["-x", "steam"]).once().ran(0, "4242\n", "");
    run.on("pgrep", ["-x", "steam"]).ran(1, "", "");
    run.on("steam", ["-shutdown"]).ran(0, "", "");
    let done = setup::create_shortcut(&home.job(&run, &launcher, false), &mut || true);
    let Ok(Shortcut::Written { shortcuts, .. }) = done else {
        panic!("{done:?}");
    };
    assert_eq!(shortcuts[0].1, Ok(Written::Added));
    assert!(home.vdf().is_file());
}

#[test]
fn test_place_copies_the_client_and_writes_the_menu_entry() {
    covers!("F-CLT-03", "R-CLT-03");
    let dir = tempfile::tempdir().expect("tempdir");
    let download = dir
        .path()
        .join("Downloads/podstage-client_192.168.1.50_47800_ABC234.AppImage");
    fs::create_dir_all(download.parent().expect("parent")).expect("folder");
    fs::write(&download, "client 1").expect("download");
    let data = dir.path().join("share/podstage-client");
    let apps = dir.path().join("share/applications");

    assert_eq!(
        setup::place(None, &data, Some(&apps)),
        Err(setup::PlaceError::NotAppImage)
    );
    let placed = setup::place(Some(&download), &data, Some(&apps)).expect("place");
    assert_eq!(placed.launcher, data.join(launchsh::NAME));
    let current = data.join(update::CURRENT);
    assert_eq!(fs::read(&current).expect("client"), b"client 1");
    let mode = |p: &Path| fs::metadata(p).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode(&current), 0o755);
    assert_eq!(mode(&placed.launcher), 0o755);
    let entry = fs::read_to_string(apps.join(setup::MENU_ENTRY)).expect("entry");
    assert!(
        entry.contains(&format!("Exec=\"{}\"", placed.launcher.display())),
        "{entry}"
    );
    assert!(entry.contains(&format!("Icon={}", data.join(setup::ICON).display())));
    assert!(setup::placed(&data));

    // A pending update of the old client is not rolled back onto the new
    // one: a new download drops the marker. The same bytes keep it.
    fs::write(data.join(update::MARKER), "0\n").expect("marker");
    setup::place(Some(&download), &data, None).expect("again");
    assert!(data.join(update::MARKER).exists());
    fs::write(&download, "client 2").expect("download");
    setup::place(Some(&download), &data, None).expect("newer");
    assert!(!data.join(update::MARKER).exists());
    assert_eq!(fs::read(&current).expect("client"), b"client 2");
}
