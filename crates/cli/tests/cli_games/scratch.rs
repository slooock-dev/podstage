//! A scratch install for the `game` commands: its own XDG folders, a
//! `podman` stand-in that knows no container, two games to add.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

pub struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    /// Sandboxes `names` and nothing else.
    pub fn new(names: &[&str]) -> Scratch {
        // No leading dot: a dot folder on the way is a hidden one to the core.
        let dir = tempfile::Builder::new().prefix("ps-").tempdir().unwrap();
        let s = Scratch { dir };
        // `session` below makes it list a running session.
        let root = s.text("");
        podstage_testkit::script(
            &s.path("bin/podman"),
            format!(
                "#!/bin/sh\ncase \"$1\" in\n  \
                 ps) if [ -f '{root}ps.json' ]; then cat '{root}ps.json'; else echo '[]'; fi ;;\n  \
                 exec) echo \"$@\" >> '{root}exec.log'; echo 'engine ran' ;;\n  \
                 *) echo 'Error: no such container' >&2; exit 125 ;;\nesac\n"
            ),
        );
        let mut config = String::from("schema = 1\n");
        for (i, name) in names.iter().enumerate() {
            config.push_str(&format!(
                "\n[[sandbox]]\nname = \"{name}\"\nport_base = {}\n",
                52000 + 300 * i
            ));
        }
        s.put("config/podstage/podstage.toml", &config);
        s.put("games/example/run.sh", "#!/bin/sh\n");
        s.put("games/demo/run.sh", "#!/bin/sh\n");
        s
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(rel)
    }

    pub fn text(&self, rel: &str) -> String {
        self.path(rel).to_string_lossy().into_owned()
    }

    pub fn put(&self, rel: &str, text: &str) {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn config(&self) -> String {
        fs::read_to_string(self.path("config/podstage/podstage.toml")).unwrap()
    }

    pub fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podstage"))
            .args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.text("bin")))
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_RUNTIME_DIR", self.path("runtime"))
            .env("PODSTAGE_INSTANCE", "dev")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// Runs `args`, asserts exit 0, returns stdout.
    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// Runs `args`, asserts exit `code`, returns stderr.
    #[track_caller]
    pub fn fails(&self, args: &[&str], code: i32) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        String::from_utf8(out.stderr).unwrap()
    }

    /// Adds the native game `name` from `games/<folder>/run.sh`.
    pub fn add(&self, name: &str, folder: &str) -> String {
        let target = self.text(&format!("games/{folder}/run.sh"));
        self.ok(&[
            "game", "add", "--name", name, "--kind", "native", "--target", &target,
        ])
    }

    /// From now on `podman ps` lists a running session of sandbox `name`.
    pub fn session(&self, name: &str) {
        self.put(
            "ps.json",
            &json!([{"Id": "c0ffee", "Names": [format!("podstage-dev-{name}")],
                     "State": "running", "Pid": 1,
                     "Labels": {"io.podstage.session": name, "io.podstage.instance": "dev"}}])
            .to_string(),
        );
    }

    /// The `podman exec` calls so far, one line each.
    pub fn execs(&self) -> Vec<String> {
        let text = fs::read_to_string(self.path("exec.log")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    pub fn list(&self) -> Vec<Value> {
        let out = self.ok(&["game", "list", "--json"]);
        let value: Value = serde_json::from_str(&out).unwrap();
        value["games"].as_array().unwrap().clone()
    }
}
