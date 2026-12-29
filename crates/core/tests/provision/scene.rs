//! A provisioning world in the layout of the recordings: host home
//! `R/home/player1`, data folder `R/data`, sandbox `stream-a` with HOME
//! `R/sessions/stream-a`, libraries `R/lib-a` and `R/lib-b`. A recorded
//! `input/tree` is planted below `R` (`/fix` becomes `R`, overlay names
//! follow the spelling), and the tree after a call is listed in the
//! `/fix` spelling again, the way the recording lists it.
//!
//! podman never runs and `/proc` is never read: a scripted runner and a
//! scripted process table answer.

#![allow(dead_code)] // each test module uses a part of it

use std::fs::{self, File, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::paths::Paths;
use podstage_core::run::{Ctx, Progress};
use podstage_core::sandbox::overlay;
use podstage_core::sys::Clock;
use podstage_proto::Sid;
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::fake_procs::{FakeProcs, Proc};
use crate::fixtures::{PS, ps_json, ps_row, session_row};
use crate::support::{FakeRunner, ran};

pub const FIX: &str = "/fix";
pub const HOME: &str = "sessions/stream-a";
pub const HOST_STEAM: &str = "home/player1/.local/share/Steam";
pub const STEAMAPPS: &str = "sessions/stream-a/.local/share/Steam/steamapps";
pub const SANDBOX_CFG: &str = "sessions/stream-a/.local/share/Steam/config/config.vdf";
pub const BASELINE: &str = "sessions/stream-a/.cache/podstage/compat-baseline.vdf";

pub fn golden(area: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden")
        .join(area)
}

/// The case folders of `area`, sorted.
pub fn cases(area: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(golden(area))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

pub fn json(path: &Path) -> Json {
    serde_json::from_slice(&fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        .unwrap()
}

/// A wall clock that moves only by `sleep`.
pub struct StillClock(Mutex<SystemTime>);

impl Clock for StillClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }

    fn monotonic(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, d: Duration) {
        *self.0.lock().unwrap() += d;
    }
}

pub struct Scene {
    _dir: TempDir,
    pub root: PathBuf,
    pub paths: Paths,
    pub fake: Arc<FakeRunner>,
    pub clock: Arc<StillClock>,
}

impl Scene {
    /// An empty world. The root lies below cargo's target folder: a
    /// sandbox HOME in a folder the system empties is refused.
    pub fn new() -> Scene {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            runtime_dir: Some(root.join("run")),
            instance: String::new(),
            gpu_vendor_override: None,
            home: Some(root.join("home/player1")),
            exe: None,
            appimage: None,
            under_unit: false,
        };
        fs::create_dir_all(root.join("home/player1")).unwrap();
        // The folder of the adopted HOME: a HOME is made only in a folder
        // that is there.
        fs::create_dir_all(root.join(HOME).parent().unwrap()).unwrap();
        Scene {
            _dir: dir,
            root,
            paths,
            fake: FakeRunner::new(),
            clock: Arc::new(StillClock(Mutex::new(
                UNIX_EPOCH + Duration::from_secs(981_173_106),
            ))),
        }
    }

    /// A world holding the input tree of a recorded case.
    pub fn planted(case: &Path) -> Scene {
        let s = Scene::new();
        s.plant(&case.join("input"));
        s
    }

    /// A context whose `/proc` holds nothing.
    pub fn ctx(&self) -> Ctx {
        self.ctx_with(Vec::new(), false)
    }

    /// A context whose `/proc` holds `procs`, or cannot be listed.
    pub fn ctx_with(&self, procs: Vec<Proc>, listing_fails: bool) -> Ctx {
        Ctx {
            paths: self.paths.clone(),
            run: self.fake.clone(),
            procs: Arc::new(FakeProcs {
                procs,
                listing_fails,
            }),
            clock: self.clock.clone(),
        }
    }

    pub fn at(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    pub fn home(&self) -> PathBuf {
        self.at(HOME)
    }

    /// The config: sandbox `stream-a` at its HOME with `apps`, then `rest`.
    pub fn config(&self, apps: &[u32], rest: &str) {
        let apps: Vec<String> = apps.iter().map(u32::to_string).collect();
        let text = format!(
            "schema = 1\n{rest}\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\
             home = {:?}\napps = [{}]\n",
            self.home().to_str().unwrap(),
            apps.join(", ")
        );
        put(&self.paths.config_file(), text.as_bytes());
    }

    /// podman: no session runs and no 0.10 container exists.
    pub fn idle(&self) {
        self.fake.expect(PS, ran(0, "[]"));
    }

    /// podman: the 0.10 container runs.
    pub fn foreign(&self) {
        self.fake.expect(
            PS,
            ran(
                0,
                &ps_json(&[ps_row(
                    "old",
                    "podstage-runtime",
                    "running",
                    serde_json::json!({}),
                )]),
            ),
        );
    }

    /// podman: the session of stream-a runs.
    pub fn running(&self) {
        let row = session_row(
            "aaa",
            "podstage-session-stream-a",
            "running",
            "stream-a",
            "",
        );
        self.fake.expect(PS, ran(0, &ps_json(&[row])));
    }

    /// The name pairs of the overlay storage: the `/fix` spelling's first.
    pub fn overlay_names(&self) -> Vec<(String, String)> {
        let fix = Path::new(FIX);
        let mut out = vec![(overlay::key(&fix.join(HOME)), overlay::key(&self.home()))];
        for lib in [
            HOST_STEAM.to_owned(),
            "lib-a".to_owned(),
            "lib-b".to_owned(),
        ] {
            out.push((
                overlay::slot(&fix.join(&lib).join("steamapps")),
                overlay::slot(&self.at(&lib).join("steamapps")),
            ));
        }
        out
    }

    /// `/fix/...` as a path below the root, overlay names renamed.
    pub fn place(&self, fix_path: &str) -> PathBuf {
        let rel = fix_path.strip_prefix("/fix/").unwrap_or(fix_path);
        let mut out = self.root.clone();
        for part in rel.split('/') {
            let renamed = self
                .overlay_names()
                .into_iter()
                .find(|(fix, _)| fix == part)
                .map_or(part.to_owned(), |(_, here)| here);
            out.push(renamed);
        }
        out
    }

    /// Writes `input/tree` as `input/tree.json` lists it.
    pub fn plant(&self, input: &Path) {
        let root = self.root.to_str().unwrap().as_bytes().to_vec();
        for entry in json(&input.join("tree.json")).as_array().unwrap() {
            let fix_path = entry["path"].as_str().unwrap();
            let path = self.place(fix_path);
            match entry["type"].as_str().unwrap() {
                "dir" => {
                    fs::create_dir_all(&path).unwrap();
                    set_mode(&path, entry);
                }
                "file" => {
                    let rel = fix_path.strip_prefix("/fix/").unwrap();
                    let bytes = fs::read(input.join("tree").join(rel)).unwrap();
                    put(&path, &replace(&bytes, FIX.as_bytes(), &root));
                    set_mode(&path, entry);
                    // The splice recordings carry no times.
                    if let Some(ns) = entry["mtime_ns"].as_u64() {
                        File::options()
                            .write(true)
                            .open(&path)
                            .unwrap()
                            .set_modified(UNIX_EPOCH + Duration::from_nanos(ns))
                            .unwrap();
                    }
                }
                "link" => {
                    let target = entry["target"].as_str().unwrap();
                    symlink(self.respell(target), &path).unwrap();
                }
                other => panic!("unknown entry type {other}"),
            }
        }
    }

    /// A link target as planted: `/fix/...` below the root.
    fn respell(&self, target: &str) -> PathBuf {
        match target.strip_prefix("/fix/") {
            Some(rel) => self.root.join(rel),
            None => PathBuf::from(target),
        }
    }

    /// The tree below `R/<rel>` for each of `rels` in the recording's
    /// spelling: one line per entry, sorted. Left out: the lock files of
    /// the call (`data/runtime`), a host login lease (`data/state`) and
    /// the data folder itself, which those create.
    pub fn listing(&self, rels: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        for rel in rels {
            let top = self.at(rel);
            if fs::symlink_metadata(&top).is_ok() {
                self.walk(&top, &mut out);
            }
        }
        out.retain(|l| !excluded(l));
        out.sort();
        out
    }

    fn walk(&self, path: &Path, out: &mut Vec<String>) {
        let meta = fs::symlink_metadata(path).unwrap();
        let fix_path = self.unspell(path);
        let mode = format!("{:04o}", meta.permissions().mode() & 0o7777);
        if meta.file_type().is_symlink() {
            let target = fs::read_link(path).unwrap();
            let target = self.unspell(&target);
            out.push(format!("{fix_path} link -> {target}"));
        } else if meta.is_dir() {
            out.push(format!("{fix_path} dir {mode}"));
            let mut children: Vec<PathBuf> = fs::read_dir(path)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            children.sort();
            for child in children {
                self.walk(&child, out);
            }
        } else {
            let root = self.root.to_str().unwrap().as_bytes();
            let bytes = replace(&fs::read(path).unwrap(), root, FIX.as_bytes());
            out.push(file_line(&fix_path, &mode, &bytes));
        }
    }

    /// A path below the root in the `/fix` spelling, overlay names renamed
    /// back; any other path as it is.
    pub fn unspell(&self, path: &Path) -> String {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return path.to_string_lossy().into_owned();
        };
        let mut out = String::from(FIX);
        for part in rel.iter() {
            let part = part.to_string_lossy();
            let renamed = self
                .overlay_names()
                .into_iter()
                .find(|(_, here)| *here == part)
                .map_or(part.to_string(), |(fix, _)| fix);
            out.push('/');
            out.push_str(&renamed);
        }
        out
    }
}

/// The lines `expected/tree.json` of `case` gives for the entries below
/// `/fix/<rel>` of each of `rels`, in the form of [`Scene::listing`].
pub fn recorded(case: &Path, rels: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in json(&case.join("expected/tree.json")).as_array().unwrap() {
        let path = entry["path"].as_str().unwrap();
        if !rels
            .iter()
            .any(|r| path == format!("/fix/{r}") || path.starts_with(&format!("/fix/{r}/")))
        {
            continue;
        }
        let mode = entry["mode"].as_str().unwrap_or("");
        out.push(match entry["type"].as_str().unwrap() {
            "dir" => format!("{path} dir {mode}"),
            "link" => format!("{path} link -> {}", entry["target"].as_str().unwrap()),
            _ => format!(
                "{path} file {mode} {} {}",
                entry["size"],
                entry["sha256"].as_str().unwrap()
            ),
        });
    }
    out.retain(|l| !excluded(l));
    out.sort();
    out
}

fn excluded(line: &str) -> bool {
    line.starts_with("/fix/data dir")
        || line.starts_with("/fix/data/runtime")
        || line.starts_with("/fix/data/state")
}

fn file_line(path: &str, mode: &str, bytes: &[u8]) -> String {
    let hash: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{path} file {mode} {} {hash}", bytes.len())
}

fn set_mode(path: &Path, entry: &Json) {
    let mode = u32::from_str_radix(entry["mode"].as_str().unwrap(), 8).unwrap();
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

pub fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

pub fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

pub fn sid() -> Sid {
    Sid::parse("stream-a").unwrap()
}

/// The Steam client of `home`, running on the host.
pub fn steam_of(home: &Path) -> Proc {
    Proc::new(40, &[b"/usr/lib/steam/steam"]).home(home.as_os_str().as_encoded_bytes())
}

/// The desktop's Steam helper.
pub fn desktop_steam() -> Proc {
    Proc::new(41, &[b"steamwebhelper"])
}

/// Collects the progress lines of a call.
#[derive(Default)]
pub struct Lines(pub Mutex<Vec<String>>);

impl Lines {
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl Progress for Lines {
    fn step(&self, line: &str) {
        self.0.lock().unwrap().push(line.to_owned());
    }
}
