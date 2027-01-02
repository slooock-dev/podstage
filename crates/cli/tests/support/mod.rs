//! A scratch install and scripted host programs for the tests that run the
//! built binary.

// Each test binary uses its own part.
#![allow(dead_code)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_proto::host::CONTRACT;
use podstage_testkit::fake_head::{FakeHead, Options, Pair, waiting};
use podstage_testkit::fake_podman::SOUND_REPORT;
use podstage_testkit::wait;
use podstage_testkit::world::World;

/// A certificate as a Moonlight pairs with, and the SHA-256 of its DER.
pub const CERT: &str = "-----BEGIN CERTIFICATE-----\n\
                        cG9kc3RhZ2UgdGVzdCBjZXJ0aWZpY2F0ZSBhIAAB/v8=\n\
                        -----END CERTIFICATE-----\n";
pub const CERT_SHA: &str = "5d820f7ceaf51724ebf17d8812173a4187bfbb514d76b9c909042e5a3152864f";

/// The default script of the fake podman, `@info@` standing for its answer
/// to `podman info`: no container, no image, and a build passes its check.
const PODMAN: &str = r#"case "$1 $2" in
  "ps "*) echo '[]' ;;
  "container inspect") echo "Error: no such container" >&2; exit 125 ;;
  "images "*) echo '[]' ;;
  "image exists") exit 1 ;;
  "run --rm") printf '@report@' ;;
  "info --format") if [ "$3" = json ]; then echo '@info@'; fi ;;
  *) exit 0 ;;
esac"#;

pub struct Cli {
    pub world: World,
}

impl Cli {
    pub fn new() -> Cli {
        let cli = Cli {
            world: World::new(),
        };
        for dir in ["home", "cfg", "dat", "run", "bin"] {
            std::fs::create_dir_all(cli.root().join(dir)).unwrap();
        }
        std::fs::set_permissions(
            cli.root().join("run"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        for program in [
            "systemctl",
            "systemd-run",
            "loginctl",
            "ip",
            "sudo",
            "pkexec",
        ] {
            cli.program(program, "exit 0");
        }
        cli.program("id", "echo player_one");
        let info = podstage_testkit::fake_podman::info().to_string();
        let podman = PODMAN.replace("@info@", &info);
        cli.program("podman", &podman.replace("@report@", SOUND_REPORT));
        cli
    }

    pub fn root(&self) -> &Path {
        self.world.root()
    }

    /// A scripted program on the only `PATH` entry; every call is logged.
    pub fn program(&self, name: &str, body: &str) {
        let path = self.root().join("bin").join(name);
        let log = self.root().join("calls");
        let text = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\necho \"{name} $*\" >> {}\n{body}\n",
            log.display()
        );
        podstage_testkit::script(&path, text);
    }

    pub fn calls(&self) -> String {
        std::fs::read_to_string(self.root().join("calls")).unwrap_or_default()
    }

    pub fn config_file(&self) -> PathBuf {
        self.root().join("cfg/podstage/podstage.toml")
    }

    pub fn data(&self) -> PathBuf {
        self.root().join("dat/podstage")
    }

    pub fn config(&self, toml: &str) {
        let file = self.config_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, toml).unwrap();
    }

    /// A context on the same folders as the binary's, to prepare the
    /// state a command reads.
    pub fn ctx(&self) -> Ctx {
        let base = self.root().to_path_buf();
        let paths = Paths::from_vars(|name| match name {
            "HOME" => Some(base.join("home").into_os_string()),
            "XDG_CONFIG_HOME" => Some(base.join("cfg").into_os_string()),
            "XDG_DATA_HOME" => Some(base.join("dat").into_os_string()),
            "XDG_RUNTIME_DIR" => Some(base.join("run").into_os_string()),
            "PODSTAGE_INSTANCE" => Some("dev".into()),
            _ => None,
        })
        .unwrap();
        Ctx::system(paths)
    }

    /// A head of this instance that pairs `name`: the testkit's fake on the
    /// head socket, and a podman that names this process as its init, so the
    /// binary proves it.
    pub fn head_pairs(&self, name: &str) -> FakeHead {
        let ctx = self.ctx();
        self.program(
            "podman",
            &format!(
                r#"case "$1 $2" in
  "ps -a") echo '[{{"Id":"4ead","Names":["{head}"],"State":"running","Labels":{{"io.podstage.head":"1","io.podstage.instance":"dev"}}}}]' ;;
  "container inspect") echo {pid} ;;
  *) exit 0 ;;
esac"#,
                head = ctx.paths.head_container(),
                pid = std::process::id(),
            ),
        );
        let head = FakeHead::start(Options::new(&ctx.paths.head_socket(), CONTRACT));
        head.pair_with(Pair::Done {
            cert: CERT.to_owned(),
            sha: CERT_SHA.to_owned(),
            name: name.to_owned(),
        });
        head.pending_with(vec![waiting("r1", name, "192.168.1.50")]);
        head
    }

    /// Two sandboxes, `stream-a` and `stream-b`.
    pub fn two(&self) {
        self.config(
            "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\n\
             [[sandbox]]\nname = \"stream-b\"\nport_base = 53000\n",
        );
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_podstage"));
        cmd.args(args)
            .env_clear()
            .env("PATH", self.root().join("bin"))
            .env("HOME", self.root().join("home"))
            .env("XDG_CONFIG_HOME", self.root().join("cfg"))
            .env("XDG_DATA_HOME", self.root().join("dat"))
            .env("XDG_RUNTIME_DIR", self.root().join("run"))
            .env("PODSTAGE_INSTANCE", "dev")
            .stdin(Stdio::null());
        cmd
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        Ran::from(self.command(args).output().unwrap())
    }

    pub fn run_with_input(&self, args: &[&str], input: &str) -> Ran {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        Ran::from(child.wait_with_output().unwrap())
    }

    pub fn ok(&self, args: &[&str]) -> Ran {
        let ran = self.run(args);
        assert_eq!(ran.code, 0, "{args:?}: {ran:?}");
        ran
    }
}

#[derive(Debug)]
pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl From<Output> for Ran {
    fn from(o: Output) -> Ran {
        Ran {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

/// Waits until `done` holds while `child` runs.
pub fn wait_for(child: &mut Child, done: impl Fn() -> bool) {
    wait::until("the child's condition", || {
        assert!(child.try_wait().unwrap().is_none(), "ended early");
        done()
    });
}
