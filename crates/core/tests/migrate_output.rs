//! The migration script's output against the real config load. The script
//! runs on the fixtures of
//! `tools/migrate/fixtures` and on configs built here, in a temporary
//! folder, with the test's `HOME` and XDG folders.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use podstage_core::config;
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_testkit::covers;
use serde_json::Value;

/// The folders of a test below `root`, derived as the program derives
/// them from `HOME` and the XDG variables; the script gets the same
/// variables ([`run_script_on`]).
fn test_paths(root: &Path) -> Paths {
    Paths::from_vars(|name| {
        let dir = match name {
            "HOME" => "home",
            "XDG_CONFIG_HOME" => "xdg-config",
            "XDG_DATA_HOME" => "xdg-data",
            "XDG_RUNTIME_DIR" => "runtime",
            _ => return None,
        };
        Some(OsString::from(root.join(dir)))
    })
    .unwrap()
}

fn ctx(root: &Path) -> Ctx {
    Ctx::system(test_paths(root))
}

fn migrate_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/migrate")
}

/// The file one run of the script wrote, and its standard output.
struct Run {
    file: String,
    stdout: String,
}

/// Runs the script on one fixture.
fn run_script(root: &Path, fixture: &str) -> String {
    run_script_on(root, &migrate_dir().join("fixtures").join(fixture)).file
}

/// Runs the script on `old` with the test's `HOME` and XDG folders; the
/// output goes to the test's config folder. Python 3 is required: a
/// machine without it fails here instead of skipping.
fn script(root: &Path, old: &Path) -> std::process::Output {
    let paths = test_paths(root);
    fs::create_dir_all(&paths.config_dir).unwrap();
    Command::new("python3")
        .args(["-I", "-B"])
        .arg(migrate_dir().join("podstage_migrate.py"))
        .arg(old)
        .arg("--out")
        .arg(paths.config_file())
        .env("HOME", paths.home.as_ref().unwrap())
        .env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .env("XDG_DATA_HOME", root.join("xdg-data"))
        .output()
        .expect("python3 is required for the migration script test")
}

/// [`script`], which must succeed.
fn run_script_on(root: &Path, old: &Path) -> Run {
    let out = test_paths(root).config_file();
    let result = script(root, old);
    assert!(
        result.status.success(),
        "{}: {}",
        old.display(),
        String::from_utf8_lossy(&result.stderr)
    );
    Run {
        file: fs::read_to_string(out).unwrap(),
        stdout: String::from_utf8(result.stdout).unwrap(),
    }
}

/// Runs the script on `old` written to a file below `root`.
fn run_script_text(root: &Path, old: &str) -> Run {
    let path = root.join("old.toml");
    fs::write(&path, old).unwrap();
    run_script_on(root, &path)
}

fn expected(name: &str) -> String {
    fs::read_to_string(migrate_dir().join("fixtures").join(name)).unwrap()
}

/// A TOML basic string (JSON's escapes are TOML's).
fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

/// The keys a refused load names.
fn refused_keys(e: &podstage_core::error::Error) -> Vec<String> {
    e.extra["fields"]
        .as_object()
        .unwrap_or_else(|| panic!("{e}"))
        .keys()
        .cloned()
        .collect()
}

/// The core's reason for refusing `key`, without its explanation after
/// `: `: the words the script's line must hold.
fn core_reason(e: &podstage_core::error::Error, key: &str) -> String {
    let message = e.extra["fields"][key]
        .as_str()
        .unwrap_or_else(|| panic!("{e}"));
    message.split(": ").next().unwrap().to_owned()
}

#[test]
fn test_script_output_loads() {
    for (fixture, want, sandboxes, games) in [
        (
            "config-0.9.5.toml",
            "expected-0.9.5.toml",
            vec!["stream-a", "stream-b", "stream-c"],
            vec![
                "example-game",
                "demo-racer",
                "sample-quest",
                "tool",
                "demo-racer-stream-b",
            ],
        ),
        (
            "config-0.10.toml",
            "expected-0.10.toml",
            vec!["stream-a", "stream-b", "adoptable-sandbox"],
            vec![
                "example-game",
                "demo-racer",
                "sample-quest",
                "demo-racer-2",
                "native-tool",
            ],
        ),
    ] {
        let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
        let text = run_script(dir.path(), fixture);
        assert_eq!(text, expected(want), "{fixture}");
        let cfg = config::load(&ctx(dir.path())).unwrap_or_else(|e| panic!("{fixture}: {e}"));
        let names: Vec<_> = cfg.sandboxes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, sandboxes, "{fixture}");
        let ids: Vec<_> = cfg.games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, games, "{fixture}");
    }
}

/// The rewritten `host_lock` of the 0.10 fixture reads as the Python
/// pattern did: each alternative, written in Python as it is read there.
#[test]
fn test_rewritten_host_lock_keeps_its_meaning() {
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    run_script(dir.path(), "config-0.10.toml");
    let cfg = config::load(&ctx(dir.path())).unwrap();
    let game = cfg
        .games
        .iter()
        .find(|g| g.id.as_str() == "demo-racer-2")
        .unwrap();
    let re = regex::Regex::new(&game.host_lock).unwrap();
    // Python reads `[a&&b]` as the set a, & and b, and `[[:alpha:]]z` as one of
    // `[:alph` followed by the text `]z`.
    for hit in [
        "batch", "run.s", "run.shhh", "&", "<x>", "a{x}", "[]z", "y", "Y",
    ] {
        assert!(re.is_match(hit), "{hit}");
    }
    for miss in ["", "q", "x"] {
        assert!(!re.is_match(miss), "{miss}");
    }
}

/// What `tools/migrate/edges.py` prints with `args`.
fn edges(args: &[&str]) -> Value {
    let result = Command::new("python3")
        .args(["-I", "-B"])
        .arg(migrate_dir().join("edges.py"))
        .args(args)
        .output()
        .expect("python3 is required for the migration script test");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn strings(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

/// An old config with one native game per pattern as its `host_lock`.
fn old_with_locks(patterns: &[String]) -> String {
    let mut old = String::new();
    for (i, pattern) in patterns.iter().enumerate() {
        old.push_str(&format!(
            "[[games]]\nid = \"lock-{i}\"\nname = \"Example Game {i}\"\nkind = \"native\"\n\
             target = \"/opt/run\"\nhost_lock = {}\n\n",
            quoted(pattern)
        ));
    }
    old
}

/// The patterns the script carries but the core refuses: the script runs
/// on one game per pattern, must carry each, and its output is loaded.
fn refused_by_the_core(patterns: &[String]) -> Vec<String> {
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    let written = run_script_text(dir.path(), &old_with_locks(patterns)).file;
    assert_eq!(written.matches("[[game]]").count(), patterns.len());
    match config::load(&ctx(dir.path())) {
        Ok(cfg) => {
            assert_eq!(cfg.games.len(), patterns.len());
            Vec::new()
        }
        Err(e) => refused_keys(&e)
            .iter()
            .map(|key| {
                let index = key
                    .strip_prefix("game[")
                    .and_then(|k| k.strip_suffix("].host_lock"))
                    .unwrap_or_else(|| panic!("{key}: {e}"));
                patterns[index.parse::<usize>().unwrap()].clone()
            })
            .collect(),
    }
}

/// True when the core refuses `pattern` as `host_lock`, written into a
/// config the script made.
fn core_refuses(pattern: &str) -> bool {
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    let base = run_script_text(dir.path(), &old_with_locks(&[String::new()])).file;
    let line = "target = \"/opt/run\"";
    assert!(base.contains(line), "{base}");
    let text = base.replace(line, &format!("{line}\nhost_lock = {}", quoted(pattern)));
    fs::write(test_paths(dir.path()).config_file(), text).unwrap();
    match config::load(&ctx(dir.path())) {
        Ok(_) => false,
        Err(e) => refused_keys(&e) == ["game[0].host_lock"],
    }
}

/// The script's size and nesting model against the core's regex limits:
/// every case `edges.py` builds from the script's table of constructs
/// (each sample alone, nested in a counted repeat and under (?i) at the
/// model's limit, and a fixed sample of the cross product) loads in the
/// core. Each pattern the core refuses as written has the verdict
/// `edges.py` lists: left out, or rewritten (groups as non-capturing
/// groups) into a pattern that loads.
#[test]
fn test_script_output_loads_at_the_edges_of_the_limits() {
    let json = edges(&[]);
    let carried = strings(&json["carried"]);
    assert!(carried.len() > 1000, "{}", carried.len());
    let refused: Vec<String> = carried.chunks(1000).flat_map(refused_by_the_core).collect();
    assert!(refused.is_empty(), "{refused:?}");

    let verdicts: Vec<(String, String)> = json["core_refuses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v[0].as_str().unwrap().into(), v[1].as_str().unwrap().into()))
        .collect();
    assert!(verdicts.len() >= 29, "{}", verdicts.len());
    let patterns: Vec<String> = verdicts.iter().map(|(p, _)| p.clone()).collect();
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    run_script_text(dir.path(), &old_with_locks(&patterns));
    let cfg = config::load(&ctx(dir.path())).unwrap();
    for (i, (pattern, verdict)) in verdicts.iter().enumerate() {
        let id = format!("lock-{i}");
        let game = cfg.games.iter().find(|g| g.id.as_str() == id);
        match verdict.as_str() {
            "refused" => assert!(game.is_none(), "{pattern}"),
            "rewritten" => {
                let lock = &game.unwrap_or_else(|| panic!("{pattern}")).host_lock;
                assert_ne!(lock, pattern);
                assert!(!lock.replace("(?:", "").contains('('), "{lock}");
            }
            other => panic!("{pattern}: verdict {other}"),
        }
        assert!(core_refuses(pattern), "{pattern}");
    }
}

/// The whole cross product of `edges.py --cross`: every sample of every
/// construct inside every structure, every construct inside every pair of
/// structures, each at the model's limit. Too slow for the gate; run it
/// with `cargo test -p podstage-core --test all migrate_output:: -- --ignored`.
#[test]
#[ignore = "about 41000 patterns; run by hand after a change to the model"]
fn test_cross_product_loads() {
    let carried = strings(&edges(&["--cross"])["carried"]);
    let refused: Vec<String> = carried.chunks(1000).flat_map(refused_by_the_core).collect();
    eprintln!("cross product: {} patterns", carried.len());
    assert!(
        refused.is_empty(),
        "{} of {} refused: {refused:?}",
        refused.len(),
        carried.len()
    );
}

/// A folder of a test case, from its folders and its root.
type Folder = fn(&Paths, &Path) -> String;

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// A test case below `dir` with its host home made and a link to it at
/// `<case>/link-to-home`.
fn folder_case(dir: &Path) -> (tempfile::TempDir, Paths) {
    let case = tempfile::Builder::new()
        .prefix("case")
        .tempdir_in(dir)
        .unwrap();
    let paths = test_paths(case.path());
    let home = paths.home.clone().unwrap();
    fs::create_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&home, case.path().join("link-to-home")).unwrap();
    (case, paths)
}

/// For each folder class the core refuses as a sandbox root or a sandbox
/// HOME (`config::folders`), an old config with such a folder: the script
/// names the folder and the class and leaves the root or the sandbox out,
/// its output loads, and the core refuses the folder written in.
#[test]
fn test_folders_the_core_refuses_are_left_out_and_named() {
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    let roots: [(Folder, &str); 9] = [
        (|_, _| "/".into(), "the root folder"),
        (|p, _| text(p.home.as_ref().unwrap()), "home directory"),
        (|p, _| text(&p.config_dir.join("boxes")), "config folder"),
        (|p, _| text(&p.data_dir), "data folder or a folder above"),
        (|_, _| "/mnt".into(), "drives mount in"),
        (|_, _| "/run/media/player".into(), "drives mount in"),
        (|p, _| text(&p.data_dir.join("saves")), "outside its homes"),
        (|_, _| "/var/tmp/boxes".into(), "the system empties"),
        (|_, _| "/usr/local/boxes".into(), "a system folder"),
    ];
    for (make, class) in roots {
        let (case, paths) = folder_case(dir.path());
        let folder = make(&paths, case.path());
        let old = format!(
            "sessions_home_root = {}\n[[sessions]]\nname = \"stream-a\"\n\
             sunshine_port_base = 47989\n",
            quoted(&folder)
        );
        let run = run_script_text(case.path(), &old);
        let cfg = config::load(&ctx(case.path())).unwrap_or_else(|e| panic!("{folder}: {e}"));
        let named = format!("`sessions_home_root` '{folder}'");
        assert!(run.stdout.contains(&named), "{named}: {}", run.stdout);
        assert!(cfg.sandboxes.is_empty(), "{folder}");
        assert!(cfg.app.sandbox_root.is_empty(), "{folder}");
        let root = format!("[app]\nsandbox_root = {}\n", quoted(&folder));
        fs::write(paths.config_file(), run.file.replacen("[app]\n", &root, 1)).unwrap();
        let e = config::load(&ctx(case.path())).unwrap_err();
        assert_eq!(refused_keys(&e), ["app.sandbox_root"], "{folder}");
        let reason = core_reason(&e, "app.sandbox_root");
        assert!(reason.contains(class), "{folder}: {reason}");
        assert!(run.stdout.contains(&reason), "{reason}: {}", run.stdout);
    }
    let homes: [(Folder, &str); 5] = [
        (|_, _| "~".into(), "home directory"),
        (|_, case| text(&case.join("link-to-home")), "home directory"),
        (|p, _| text(&p.config_dir.join("box")), "config folder"),
        (|p, _| text(&p.data_dir), "data folder or a folder above"),
        (
            |p, _| text(&p.data_dir.join("saves/box")),
            "outside its homes",
        ),
    ];
    for (make, class) in homes {
        let (case, paths) = folder_case(dir.path());
        let folder = make(&paths, case.path());
        let old = format!(
            "[[sessions]]\nname = \"stream-a\"\nhome = {}\nsunshine_port_base = 47989\n",
            quoted(&folder)
        );
        let run = run_script_text(case.path(), &old);
        let cfg = config::load(&ctx(case.path())).unwrap_or_else(|e| panic!("{folder}: {e}"));
        let named = format!("its HOME '{folder}'");
        assert!(run.stdout.contains(&named), "{named}: {}", run.stdout);
        assert!(cfg.sandboxes.is_empty(), "{folder}");
        let with = format!(
            "{}\n[[sandbox]]\nname = \"stream-a\"\nhome = {}\nport_base = 47989\n",
            run.file,
            quoted(&folder)
        );
        fs::write(paths.config_file(), with).unwrap();
        let e = config::load(&ctx(case.path())).unwrap_err();
        assert_eq!(refused_keys(&e), ["sandbox[0].home"], "{folder}");
        let reason = core_reason(&e, "sandbox[0].home");
        assert!(reason.contains(class), "{folder}: {reason}");
        assert!(run.stdout.contains(&reason), "{reason}: {}", run.stdout);
    }
}

/// The default sandbox root `<data>/homes` behind a link to the host
/// home: the core loads no config without a root of its own there, so the
/// script names the folder and the class and writes nothing.
#[test]
fn test_a_default_root_the_core_refuses_ends_the_run() {
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    let (case, paths) = folder_case(dir.path());
    fs::create_dir_all(&paths.config_dir).unwrap();
    fs::create_dir_all(&paths.data_dir).unwrap();
    let homes = paths.data_dir.join("homes");
    std::os::unix::fs::symlink(paths.home.as_ref().unwrap(), &homes).unwrap();
    let old = case.path().join("old.toml");
    let sandbox = "name = \"stream-a\"\nhome = \"/srv/a\"\n";
    fs::write(
        &old,
        format!("[[sessions]]\n{sandbox}sunshine_port_base = 47989\n"),
    )
    .unwrap();
    let result = script(case.path(), &old);
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert_eq!(result.status.code(), Some(1), "{stderr}");
    let named = format!("'{}'", homes.display());
    assert!(stderr.contains(&named), "{stderr}");
    assert!(!paths.config_file().exists());
    let with = format!("schema = 1\n[[sandbox]]\n{sandbox}port_base = 47989\n");
    fs::write(paths.config_file(), with).unwrap();
    let e = config::load(&ctx(case.path())).unwrap_err();
    assert_eq!(refused_keys(&e), ["app.sandbox_root"]);
    let reason = core_reason(&e, "app.sandbox_root");
    assert!(reason.contains("home directory"), "{reason}");
    assert!(stderr.contains(&reason), "{reason}: {stderr}");
}

/// `/run/media` holds the drives the desktop mounts: a mount below it is
/// user data, the folder itself and the rest of `/run` are system paths.
/// The script leaves out exactly the games the core's rule refuses.
#[test]
fn test_run_media_paths_follow_the_core() {
    covers!("R-GAM-13");
    let samples = [
        ("/run/media/player/disk/games", false),
        ("/run/media/player", false),
        ("/run/media/player:rw", false),
        ("/run/media", true),
        ("/run/media/", true),
        ("/run/media:rw", true),
        ("/run/media/player/..", true),
        ("/run/media/../user", true),
        ("/run/mediax", true),
        ("/run", true),
        ("/run/user/1000", true),
        ("/var/run/media/player", true),
        ("/srv/../run/media/player", false),
    ];
    let mut old = String::from("config_version = 2\n");
    for (i, (mount, _)) in samples.iter().enumerate() {
        old.push_str(&format!(
            "[[games]]\nid = \"mount-{i}\"\nname = \"Example Game {i}\"\nkind = \"native\"\n\
             target = \"/opt/run\"\nmounts = [{}]\n\n",
            quoted(mount)
        ));
    }
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    run_script_text(dir.path(), &old);
    let cfg = config::load(&ctx(dir.path())).unwrap();
    for (i, (mount, system)) in samples.iter().enumerate() {
        let path = mount.strip_suffix(":rw").unwrap_or(mount);
        assert_eq!(config::is_system_path(Path::new(path)), *system, "{mount}");
        let id = format!("mount-{i}");
        let carried = cfg.games.iter().any(|g| g.id.as_str() == id);
        assert_eq!(carried, !system, "{mount}");
    }
}

/// A count with leading zeros means in the core what it means in Python,
/// so the script writes it as read.
#[test]
fn test_counts_with_leading_zeros_load_as_written() {
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    let lock = "^a{03}$|^b{002,0004}$|^c{0000000000000000000001,}$";
    let old = format!(
        "config_version = 2\n[[games]]\nid = \"example-game\"\nname = \"Example Game\"\n\
         kind = \"native\"\ntarget = \"/opt/run\"\nhost_lock = {}\n",
        quoted(lock)
    );
    run_script_text(dir.path(), &old);
    let cfg = config::load(&ctx(dir.path())).unwrap();
    assert_eq!(cfg.games[0].host_lock, lock);
    let re = regex::Regex::new(lock).unwrap();
    for (text, hit) in [("aaa", true), ("aa", false), ("bb", true), ("bbbb", true)] {
        assert_eq!(re.is_match(text), hit, "{text}");
    }
    for (text, hit) in [("b", false), ("bbbbb", false), ("c", true), ("", false)] {
        assert_eq!(re.is_match(text), hit, "{text}");
    }
}

/// Numbers out of range and an empty-host save pair load as the script
/// repairs them.
#[test]
fn test_script_output_repairs_numbers_and_save_pairs() {
    let mut old = String::from(
        "[[sessions]]\nname = \"stream-a\"\nsunshine_port_base = 47989\n\
         preview_interval_s = 4294967296\nmoonshine_disconnect_grace_min = 4294967296\n\
         moonshine_fec_percent = 4294967296\n\n",
    );
    old.push_str(
        "[[games]]\nid = \"saves\"\nname = \"Demo Racer\"\nkind = \"native\"\n\
         target = \"/opt/run\"\n\n[[games.saves]]\nhost = \"\"\nsandbox = \"x\"\n\n\
         [[games.saves]]\nsandbox = \"y\"\n\n[[games.saves]]\nhost = \"~/saves\"\n",
    );
    let dir = tempfile::Builder::new().prefix("mig").tempdir().unwrap();
    run_script_text(dir.path(), &old);
    let cfg = config::load(&ctx(dir.path())).unwrap();
    assert_eq!(cfg.games.len(), 1);
    assert_eq!(cfg.games[0].saves.len(), 1);
    let sb = &cfg.sandboxes[0];
    assert_eq!(
        (
            sb.preview_interval_s,
            sb.disconnect_grace_min,
            sb.fec_percent
        ),
        (10, 10, -1)
    );
}

/// The script's own tests run in the gate: every `test_*.py` beside the
/// script, found by listing the folder (a new test file runs without being
/// named here), each as `python3 -I -B`.
#[test]
fn test_the_script_tests_pass() {
    let mut files: Vec<PathBuf> = fs::read_dir(migrate_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("test_") && name.ends_with(".py")
        })
        .collect();
    files.sort();
    assert!(files.len() >= 2, "{files:?}");
    for file in files {
        let result = Command::new("python3")
            .args(["-I", "-B"])
            .arg(&file)
            .output()
            .expect("python3 is required for the migration script tests");
        assert!(
            result.status.success(),
            "{}: {}",
            file.display(),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
