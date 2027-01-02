//! A provisioning world in the layout of the recordings: host home
//! `R/home/player1`, data folder `R/data`, sandbox `stream-a` with HOME
//! `R/sessions/stream-a`, libraries `R/lib-a` and `R/lib-b`. A recorded
//! `input/tree` is planted below `R` (`/fix` becomes `R`, overlay names
//! follow the spelling), and the tree after a call is listed in the
//! `/fix` spelling again, the way the recording lists it.
//!
//! podman never runs and `/proc` is never read: a scripted runner and a
//! scripted process table answer.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::sandbox::overlay;
use podstage_proto::Sid;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::fixtures::{PS, ps_json, ps_row, session_row};
use podstage_testkit::fake_run::{FakeRun, ran};
use podstage_testkit::golden::{self, Found, Spelling};
use podstage_testkit::{FakeProcs, FixedClock};

pub use podstage_testkit::put;

pub const FIX: &str = "/fix";
pub const HOME: &str = "sessions/stream-a";
pub const HOST_STEAM: &str = "home/player1/.local/share/Steam";
pub const STEAMAPPS: &str = "sessions/stream-a/.local/share/Steam/steamapps";
pub const SANDBOX_CFG: &str = "sessions/stream-a/.local/share/Steam/config/config.vdf";
pub const BASELINE: &str = "sessions/stream-a/.cache/podstage/compat-baseline.vdf";

pub struct Scene {
    _dir: TempDir,
    pub root: PathBuf,
    pub paths: Paths,
    pub fake: Arc<FakeRun>,
    pub clock: Arc<FixedClock>,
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
            lang: "en",
        };
        fs::create_dir_all(root.join("home/player1")).unwrap();
        // The folder of the adopted HOME: a HOME is made only in a folder
        // that is there.
        fs::create_dir_all(root.join(HOME).parent().unwrap()).unwrap();
        Scene {
            _dir: dir,
            root,
            paths,
            fake: Arc::new(FakeRun::new()),
            clock: Arc::new(FixedClock::at(981_173_106)),
        }
    }

    /// A world holding the input tree of a recorded case.
    pub fn planted(case: &Path) -> Scene {
        let s = Scene::new();
        golden::plant(&case.join("input"), &s);
        s
    }

    /// A context whose `/proc` holds nothing.
    pub fn ctx(&self) -> Ctx {
        self.ctx_with(FakeProcs::new())
    }

    /// A context over the process table `procs`.
    pub fn ctx_with(&self, procs: FakeProcs) -> Ctx {
        Ctx {
            paths: self.paths.clone(),
            run: self.fake.clone(),
            procs: Arc::new(procs),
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
        put(self.paths.config_file(), text.as_bytes());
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

    /// The tree below `R/<rel>` for each of `rels` in the recording's
    /// spelling: one line per entry, sorted. Left out: the lock files of
    /// the call (`data/runtime`), a host login lease (`data/state`) and
    /// the data folder itself, which those create.
    pub fn listing(&self, rels: &[&str]) -> Vec<String> {
        let root = self.root.to_str().unwrap().as_bytes();
        let mut out = Vec::new();
        for rel in rels {
            golden::walk(&self.at(rel), &mut |path, found| {
                let fix_path = self.unspell(path);
                out.push(match found {
                    Found::Link(target) => format!("{fix_path} link -> {}", self.unspell(&target)),
                    Found::Dir(mode) => format!("{fix_path} dir {mode}"),
                    Found::File(mode, _) => {
                        let bytes = golden::replace(&fs::read(path).unwrap(), root, FIX.as_bytes());
                        file_line(&fix_path, &mode, &bytes)
                    }
                });
            });
        }
        out.retain(|l| !excluded(l));
        out.sort();
        out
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

/// The recorded tree as this scene plants it: `/fix` is the root, overlay
/// names follow its spelling.
impl Spelling for Scene {
    fn path(&self, fix: &str) -> PathBuf {
        self.place(fix)
    }

    fn content(&self, bytes: Vec<u8>) -> Vec<u8> {
        golden::replace(
            &bytes,
            FIX.as_bytes(),
            self.root.to_str().unwrap().as_bytes(),
        )
    }

    /// `/fix/...` below the root, any other target as it is.
    fn target(&self, fix: &str) -> PathBuf {
        match fix.strip_prefix("/fix/") {
            Some(rel) => self.root.join(rel),
            None => PathBuf::from(fix),
        }
    }
}

/// The lines `expected/tree.json` of `case` gives for the entries below
/// `/fix/<rel>` of each of `rels`, in the form of [`Scene::listing`].
pub fn recorded(case: &Path, rels: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in golden::json(case.join("expected/tree.json"))
        .as_array()
        .unwrap()
    {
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

pub fn sid() -> Sid {
    Sid::parse("stream-a").unwrap()
}

/// The Steam client of `home`, running on the host.
pub fn steam_of(procs: &FakeProcs, home: &Path) {
    procs
        .add_argv(40, &[b"/usr/lib/steam/steam"])
        .home(home.as_os_str().as_encoded_bytes());
}

/// The desktop's Steam helper.
pub fn desktop_steam(procs: &FakeProcs) {
    procs.add_argv(41, &[b"steamwebhelper"]);
}
