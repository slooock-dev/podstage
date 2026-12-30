//! A temp tree in the `Paths::under` layout with a config, a scripted
//! runner for podman and a fake process table, for the sandbox tests.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use podstage_core::config::{self, Config};
use podstage_core::paths::Paths;
use podstage_core::run::{Ctx, Outcome};
use podstage_core::sys::SystemClock;
use tempfile::TempDir;

use crate::fixtures::{PS, ps_json, ps_row, session_row};
use podstage_testkit::fake_run::ran;
use podstage_testkit::{FakeProcs, FakeRun};

pub use podstage_testkit::put;

pub struct World {
    _dir: TempDir,
    pub root: PathBuf,
    pub fake: Arc<FakeRun>,
    /// The process table of `ctx`; empty until a test adds a process.
    pub procs: Arc<FakeProcs>,
    pub ctx: Ctx,
}

/// A world without processes. The tree lies below cargo's target folder,
/// not in `/tmp`: a sandbox root in a folder the system empties is refused.
pub fn world() -> World {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let paths = Paths::under(&root);
    fs::create_dir_all(paths.home.as_ref().unwrap()).unwrap();
    let fake = Arc::new(FakeRun::new());
    let procs = Arc::new(FakeProcs::new());
    let ctx = Ctx {
        paths,
        run: fake.clone(),
        procs: procs.clone(),
        clock: Arc::new(SystemClock),
    };
    World {
        _dir: dir,
        root,
        fake,
        procs,
        ctx,
    }
}

impl World {
    /// Writes `podstage.toml` with `schema = 1` and `rest`.
    pub fn config(&self, rest: &str) {
        fs::create_dir_all(&self.ctx.paths.config_dir).unwrap();
        fs::write(self.ctx.paths.config_file(), format!("schema = 1\n{rest}")).unwrap();
    }

    /// A config of sandboxes `(name, port base, home)`.
    pub fn sandboxes(&self, entries: &[(&str, u16, &str)]) {
        let mut text = String::new();
        for (name, base, home) in entries {
            text.push_str(&format!(
                "[[sandbox]]\nname = {name:?}\nport_base = {base}\nhome = {home:?}\n"
            ));
        }
        self.config(&text);
    }

    pub fn cfg(&self) -> Config {
        config::load(&self.ctx).unwrap()
    }

    pub fn file_text(&self) -> String {
        fs::read_to_string(self.ctx.paths.config_file()).unwrap()
    }

    pub fn data(&self) -> PathBuf {
        self.ctx.paths.data_dir.clone()
    }

    /// The default sandbox root, `<data>/homes`.
    pub fn homes(&self) -> PathBuf {
        self.data().join("homes")
    }

    pub fn user(&self) -> PathBuf {
        self.ctx.paths.home.clone().unwrap()
    }

    /// A desktop Steam below the user's home whose library list names
    /// `libraries`; nothing else of it is created.
    pub fn desktop_steam(&self, libraries: &[&Path]) {
        let mut entries = String::new();
        for (i, library) in libraries.iter().enumerate() {
            entries.push_str(&format!(
                "\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t{:?}\n\t}}\n",
                library.to_str().unwrap()
            ));
        }
        put(
            self.user()
                .join(".local/share/Steam/steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n{entries}}}\n"),
        );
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

    /// podman: the session of `sid` runs.
    pub fn running(&self, sid: &str) {
        let row = session_row(
            "aaa",
            &format!("podstage-session-{sid}"),
            "running",
            sid,
            "",
        );
        self.fake.expect(PS, ran(0, &ps_json(&[row])));
    }

    /// podman lists nothing in time.
    pub fn silent(&self) {
        self.fake.expect(PS, Outcome::NoAnswer);
    }
}

/// Every entry under `dir` (not following links) with what makes it
/// differ: kind, mode, size, mtime, content or link target.
pub fn tree(dir: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let what = if meta.file_type().is_symlink() {
                format!("link {}", fs::read_link(&path).unwrap().display())
            } else if meta.is_dir() {
                todo.push(path.clone());
                "dir".to_owned()
            } else {
                format!("file {:?}", fs::read(&path).unwrap())
            };
            let stamp = format!(
                "{what} mode {:o} size {} mtime {}.{}",
                meta.mode(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec()
            );
            out.insert(path.strip_prefix(dir).unwrap().to_path_buf(), stamp);
        }
    }
    out
}
