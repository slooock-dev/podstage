//! Shell harness for the scripts of the session image (`containers/session`).
//!
//! Each test runs a script under `sh` in a temp folder that stands in for the
//! container: stub programs first on `PATH`, HOME, runtime dir and share dir
//! below the temp folder. A recording stub writes its pid and its arguments,
//! so a test tells an `exec` (the script's own pid) from a child, and a
//! program that never ran from one that did. Every run is its own process
//! group, killed after the run, so no background loop of a script outlives
//! its test.
//!
//! The image entries of 0.10 are dropped from the inventory; the save
//! watcher's loop carries an id (F-SAV-05), the healthcheck's probes the
//! probe id (F-DOC-07).

use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "image_scripts/arch_install.rs"]
mod arch_install;
#[path = "image_scripts/dbus.rs"]
mod dbus;
#[path = "image_scripts/dbus_daemon.rs"]
mod dbus_daemon;
#[path = "image_scripts/entrypoint.rs"]
mod entrypoint;
#[path = "image_scripts/healthcheck.rs"]
mod healthcheck;
#[path = "image_scripts/home.rs"]
mod home;

/// Where the host stages its own binary in the sandbox HOME.
const STAGED: &str = "home/.local/share/podstage/bin/podstage";

/// Where the tests put the binary the host binds read-only
/// (`/run/podstage-bin/podstage` in the image).
const EXEC: &str = "exec/podstage";

/// Share dir files of other writers, with their content: the host's
/// `session.json`, the streamer's state files, the launch helper's hold and
/// a file nobody here knows. `host.sock` is added as a real socket.
const OTHERS: &[(&str, &str)] = &[
    ("session.json", "{\"session\":\"stream-a\"}"),
    ("stream.json", "{\"state\":\"idle\"}"),
    ("stats.json", "{\"fps\":60.0}"),
    (
        "app/launch.json",
        "{\"app\":\"10\",\"state\":\"interstitial\",\"since\":1}",
    ),
    ("notes.txt", "kept"),
];

/// The entrypoint's own file in the share dir, in its app folder.
const OWN: &str = "app/perf.json";

/// Where the tests put the stream host (`/usr/local/bin/podstage-host` in
/// the image); absent unless a test writes it.
const HOST: &str = "host/podstage-host";

/// The head's folder (`/run/podstage-head` in the image), where the host
/// mounts the identity and the socket folder; absent unless a test makes
/// them.
const HEAD: &str = "head";

/// Where the tests put the D-Bus daemon (`dbus-daemon` on the image's
/// `PATH`); [`Scene::new`] writes a stand-in that binds the socket.
const DBUS: &str = "bin/dbus-daemon";

/// The folder the tests give the stream host as its HOME
/// (`/usr/local/lib/podstage-host` in the image); it does not exist.
const HOST_HOME: &str = "hosthome";

/// Where the tests put the system bus socket
/// (`/run/dbus/system_bus_socket` in the image); its folder does not exist.
const SYSTEM_BUS: &str = "sysbus/system_bus_socket";

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../containers/session")
        .join(name)
}

struct Run {
    pid: u32,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

struct Scene {
    dir: tempfile::TempDir,
    runs: std::cell::Cell<u32>,
}

impl Scene {
    /// `bin`, `home`, `share`, `record`, `tmp` (TMPDIR) and `root` (the
    /// device tree healthcheck.sh looks at) exist; the runtime dir does not.
    fn new() -> Scene {
        let dir = tempfile::tempdir().expect("temp dir");
        for sub in ["bin", "home", "share", "record", "tmp", "root"] {
            fs::create_dir(dir.path().join(sub)).expect("scene folder");
        }
        let scene = Scene {
            dir,
            runs: std::cell::Cell::new(0),
        };
        scene.dbus(true);
        scene
    }

    /// The D-Bus daemon: appends its arguments and the environment's
    /// `DBUS_SESSION_BUS_ADDRESS` to `record/dbus.calls`, one line a call.
    /// With `binds` it then listens on the socket of its `--address` until
    /// the run's group is killed; without, it exits and binds nothing.
    fn dbus(&self, binds: bool) {
        let rec = self.path("record");
        let rec = rec.display();
        let listen = if binds {
            "exec /usr/bin/python3 -c 'import socket, sys, time\n\
             s = socket.socket(socket.AF_UNIX)\n\
             s.bind(sys.argv[1])\n\
             s.listen()\n\
             time.sleep(60)' \"$path\"\n"
        } else {
            "exit 0\n"
        };
        self.exe(
            DBUS,
            &format!(
                "echo \"$* bus=${{DBUS_SESSION_BUS_ADDRESS:-}}\" >> '{rec}/dbus.calls'\n\
                 for a in \"$@\"; do\n\
                 case $a in --address=unix:path=*) path=${{a#--address=unix:path=}} ;; esac\n\
                 done\n\
                 {listen}"
            ),
        );
    }

    fn next_run(&self) -> u32 {
        self.runs.set(self.runs.get() + 1);
        self.runs.get()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    /// An executable `sh` script at `rel`.
    fn exe(&self, rel: &str, body: &str) {
        podstage_testkit::script(&self.path(rel), format!("#!/bin/sh\n{body}"));
    }

    /// A stub at `rel` that records its pid and arguments under `tag`, then
    /// exits with `code`.
    fn recorder(&self, rel: &str, tag: &str, code: i32) {
        let rec = self.path("record");
        let rec = rec.display();
        self.exe(
            rel,
            &format!(
                "echo \"$$\" > '{rec}/{tag}.pid'\n\
                 for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{rec}/{tag}.args'\n\
                 exit {code}\n"
            ),
        );
    }

    /// Pid and arguments of the stub recorded under `tag`, None when it never ran.
    fn recorded(&self, tag: &str) -> Option<(u32, Vec<String>)> {
        let pid = fs::read_to_string(self.path(&format!("record/{tag}.pid"))).ok()?;
        let args = fs::read_to_string(self.path(&format!("record/{tag}.args"))).expect("args");
        Some((
            pid.trim().parse().expect("pid"),
            args.lines().map(String::from).collect(),
        ))
    }

    /// The stand-in that wrote `record/<tag>.pids` runs no more.
    fn assert_stopped(&self, tag: &str) {
        let pid = fs::read_to_string(self.path(&format!("record/{tag}.pids"))).expect("pid");
        let stat = fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
        assert!(
            stat.is_err() || stat.is_ok_and(|s| s.contains(") Z ")),
            "{tag} still runs"
        );
    }

    /// Lines a stub appended to `record/<tag>.calls`.
    fn calls(&self, tag: &str) -> Vec<String> {
        fs::read_to_string(self.path(&format!("record/{tag}.calls")))
            .map(|t| t.lines().map(String::from).collect())
            .unwrap_or_default()
    }

    /// The stream host: records pid and arguments under `host`, waits up to
    /// 5 s until the read-only binary was called `want` times, notes
    /// whether it was, exits 0.
    fn host(&self, want: usize) {
        let rec = self.path("record");
        let rec = rec.display();
        self.exe(
            HOST,
            &format!(
                "echo \"$$\" > '{rec}/host.pid'\n\
                 for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{rec}/host.args'\n\
                 i=0\n\
                 while [ \"$(cat '{rec}/staged.calls' 2>/dev/null | wc -l)\" -lt {want} ] && [ $i -lt 100 ]; do\n\
                 sleep 0.05; i=$((i + 1))\n\
                 done\n\
                 [ $i -lt 100 ] && echo yes > '{rec}/host.saw'\n\
                 exit 0\n"
            ),
        );
    }

    /// The read-only binary as the watcher sees it: appends its arguments
    /// to `record/staged.calls`, prints one line, exits with `code`.
    fn staged_watcher(&self, code: i32) {
        let rec = self.path("record");
        let rec = rec.display();
        self.exe(
            EXEC,
            &format!("echo \"$*\" >> '{rec}/staged.calls'\necho 'watch out'\nexit {code}\n"),
        );
    }

    /// The share dir as a running session leaves it. The listener keeps
    /// `host.sock` bound while the caller holds it.
    fn fill_share(&self) -> UnixListener {
        fs::create_dir_all(self.path("share/app")).expect("app folder");
        for (name, text) in OTHERS {
            fs::write(self.path("share").join(name), text).expect("share file");
        }
        fs::write(self.path("share").join(OWN), "{\"samples\":[]}").expect("own file");
        UnixListener::bind(self.path("share/host.sock")).expect("host.sock")
    }

    fn assert_others_kept(&self, context: &str) {
        for (name, text) in OTHERS {
            let got = fs::read_to_string(self.path("share").join(name));
            assert_eq!(got.ok().as_deref(), Some(*text), "{context}: {name}");
        }
        let sock = fs::symlink_metadata(self.path("share/host.sock"));
        assert!(
            sock.is_ok_and(|m| m.file_type().is_socket()),
            "{context}: host.sock"
        );
    }

    /// Runs the script `name` of the image under `sh` with the scene's
    /// environment and nothing else.
    fn run(&self, name: &str, args: &[&str]) -> Run {
        self.run_env(name, args, &[])
    }

    /// `run` with `env` set over the scene's defaults.
    fn run_env(&self, name: &str, args: &[&str], env: &[(&str, PathBuf)]) -> Run {
        self.run_sh(&[script(name).display().to_string()], args, env)
    }

    fn run_sh(&self, sh_args: &[String], args: &[&str], env: &[(&str, PathBuf)]) -> Run {
        let mut cmd = Command::new("sh");
        cmd.args(sh_args)
            .args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.path("home"))
            .env("XDG_RUNTIME_DIR", self.path("runtime"))
            .env("TMPDIR", self.path("tmp"))
            .env("PS_SHARE_DIR", self.path("share"))
            .env("PS_HOST", self.path(HOST))
            .env("PS_HEAD_DIR", self.path(HEAD))
            .env("PS_EXEC_BIN", self.path(EXEC))
            .env("PS_WATCH_RESTART_S", "0.1")
            .env("PS_DBUS_DAEMON", self.path(DBUS))
            .env("PS_DBUS_CONFIG", script("session-bus.conf"))
            .env("PS_HOST_HOME", self.path(HOST_HOME))
            .env("PS_SYSTEM_BUS", self.path(SYSTEM_BUS))
            .env("PS_ROOT", self.path("root"));
        for (key, value) in env {
            cmd.env(key, value);
        }
        // Output goes to files, not pipes: a background loop that kept a
        // copy of them would hold a pipe open and the run would never end.
        let out = self.path(&format!("record/run-{}.out", self.next_run()));
        let err = out.with_extension("err");
        let mut child = cmd
            .current_dir(self.dir.path())
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&out).expect("stdout file"))
            .stderr(fs::File::create(&err).expect("stderr file"))
            .spawn()
            .expect("start sh");
        let pid = child.id();
        let status = child.wait().expect("wait for sh");
        // Background loops of the script and their `sleep` share its group.
        let _ = Command::new("kill")
            .args(["-s", "KILL", "--", &format!("-{pid}")])
            .stderr(Stdio::null())
            .status();
        Run {
            pid,
            code: status.code(),
            stdout: fs::read_to_string(&out).expect("stdout"),
            stderr: fs::read_to_string(&err).expect("stderr"),
        }
    }
}
