//! The test root of the argument builder's tests: a config of sandbox
//! `stream-a`, a desktop Steam with one more library, two extra mounts, a
//! game folder, and a host tree (`host/`) with devices and the NVIDIA
//! files. podman and nvidia-ctk never run: a scripted runner answers.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use podstage_core::error::{Error, Result};
use podstage_core::games::mounts::{Cause, HomeLink};
use podstage_core::podman::argv::{self, Bind, Host, Mode, Mount, Parts, RunSpec, Vaults};
use podstage_core::podman::ports::{Port, Proto};
use podstage_proto::{GameId, Sid};

use crate::sandbox_world::{World, world};
use crate::support::{ANY, FakeRunner, ran};

pub const INFO: &[&str] = &["podman", "info", "--format", "json"];
pub const CTK: &[&str] = &[
    "nvidia-ctk",
    "cdi",
    "generate",
    "--disable-hook",
    "disable-device-node-modification",
    "--output",
    ANY,
];

/// 32-bit and 64-bit ELF identification headers.
pub const ELF32: &[u8] = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0";
pub const ELF64: &[u8] = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0";

pub fn sid(name: &str) -> Sid {
    Sid::parse(name).unwrap()
}

pub fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

pub fn dir(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    path.to_path_buf()
}

/// A listed Steam library at `root`: an empty `steamapps` and Steam's
/// marker `libraryfolder.vdf`. Without the marker an empty `steamapps`
/// reads as a disk that is not mounted, and the library is no row.
pub fn library(root: &Path) -> PathBuf {
    put(&root.join("libraryfolder.vdf"), b"");
    dir(&root.join("steamapps"))
}

pub struct Scene {
    pub w: World,
    pub host: PathBuf,
    /// The `/home/<user>` link `gather` is given; None on the test root.
    pub link: Option<HomeLink>,
}

pub fn scene(vendor: &str) -> Scene {
    scene_with(vendor, "")
}

/// [`scene`] with `rest` added to the sandbox entry.
pub fn scene_with(vendor: &str, rest: &str) -> Scene {
    let mut w = world();
    if !vendor.is_empty() {
        w.ctx.paths.gpu_vendor_override = Some(vendor.to_owned());
    }
    let root = w.root.clone();
    let host = dir(&root.join("host"));
    for node in [
        "dri/card1",
        "dri/renderD128",
        "dri/renderD129",
        "uinput",
        "uhid",
    ] {
        put(&host.join("dev").join(node), b"");
    }
    let ntsync = host.join("dev/ntsync");
    put(&ntsync, b"");
    fs::set_permissions(&ntsync, fs::Permissions::from_mode(0o666)).unwrap();
    put(&host.join("usr/lib32/libGLX_nvidia.so.0"), ELF32);
    put(&host.join("usr/lib/libnvidia-glcore.so.555.1"), ELF32);
    put(
        &host.join("usr/lib/xorg/modules/extensions/libglxserver_nvidia.so"),
        ELF64,
    );
    put(&host.join("usr/lib/nvidia/wine/nvngx.dll"), b"MZ");

    let lib = library(&root.join("lib-a"));
    w.desktop_steam(&[lib.parent().unwrap()]);
    dir(&w.user().join(".local/share/Steam/compatibilitytools.d"));
    dir(&root.join("games/Example Game"));
    dir(&root.join("games/Demo Racer"));
    dir(&root.join("launchers/tool"));
    dir(&w.homes().join("stream-a"));
    // The service creates the lock folder before any start.
    dir(&w.ctx.paths.locks_dir());
    w.config(&format!(
        "[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\
         extra_mounts = [{:?}, {:?}]\n{rest}",
        root.join("games/Example Game").to_str().unwrap(),
        format!("{}:rw", root.join("launchers/tool").display()),
    ));
    shares(&w, &["stream-a", "stream-b", "stream-c"]);
    Scene {
        w,
        host,
        link: None,
    }
}

/// The share dirs of `names` and of the runtime session: the session
/// start makes them before it asks for the arguments.
pub fn shares(w: &World, names: &[&str]) {
    for name in names {
        dir(&w.ctx.paths.share_dir(&sid(name)));
    }
    dir(&w.ctx.paths.share_dir(&Sid::RUNTIME));
}

/// podman's seccomp profile and, for NVIDIA, the CDI spec: what `gather`
/// asks for once every check passed.
pub fn script(fake: &FakeRunner, root: &Path, nvidia: bool) {
    script_managed(fake, root, nvidia, Some("systemd"));
}

/// [`script`] with podman naming the cgroup manager `manager`.
pub fn script_managed(fake: &FakeRunner, root: &Path, nvidia: bool, manager: Option<&str>) {
    let profile = root.join("seccomp.json");
    put(
        &profile,
        br#"{"defaultAction":"SCMP_ACT_ERRNO","syscalls":[{"names":["kcmp","read"],"action":"SCMP_ACT_ALLOW"}]}"#,
    );
    let mut info = serde_json::json!({"host": {"security": {"seccompProfilePath": profile}}});
    if let Some(manager) = manager {
        info["host"]["cgroupManager"] = manager.into();
    }
    fake.expect(INFO, ran(0, &info.to_string()));
    if nvidia {
        fake.expect_with(CTK, ran(0, ""), |cmd| {
            let out = cmd.args.last().unwrap();
            fs::write(out, "cdiVersion: 0.5.0\n").unwrap();
        });
    }
}

impl Scene {
    pub fn root(&self) -> &Path {
        &self.w.root
    }

    /// `gather_at` with podman's profile and nvidia-ctk scripted.
    pub fn gather(&self, sid: &Sid, mode: Mode, parts: Parts) -> Result<RunSpec> {
        let nvidia = self.w.ctx.paths.gpu_vendor_override.as_deref() == Some("nvidia");
        script(&self.w.fake, self.root(), nvidia);
        let got = self.gather_bare(sid, mode, parts);
        if got.is_ok() {
            self.w.fake.finish();
        }
        got
    }

    /// `gather_at` with nothing scripted: for a refusal before any call.
    pub fn gather_bare(&self, sid: &Sid, mode: Mode, parts: Parts) -> Result<RunSpec> {
        let on = Host {
            root: self.host.clone(),
            link: self.link.clone(),
        };
        argv::gather_at(&self.w.ctx, &self.w.cfg(), sid, mode, parts, &on)
    }

    /// The spec of `stream-a` in the stream mode.
    pub fn stream(&self, parts: Parts) -> RunSpec {
        self.gather(&sid("stream-a"), Mode::Stream, parts).unwrap()
    }

    pub fn refused(&self, parts: Parts) -> Error {
        let e = self
            .gather_bare(&sid("stream-a"), Mode::Stream, parts)
            .unwrap_err();
        assert!(self.w.fake.calls().is_empty(), "refused before any call");
        e
    }

    /// Replaces the config by the sandbox entries `text` (and anything
    /// else after the schema line).
    pub fn config(&self, text: &str) {
        self.w.config(text);
    }

    /// The parts a session start hands in: a game folder, an own file over
    /// a game file, a host save folder at its staging path, stream-a's
    /// vault of demo-racer with its lock, the start stamp and two ports.
    pub fn parts(&self) -> Parts {
        let root = self.root();
        let own = root.join("data/own/demo-racer/settings.ini");
        put(&own, b"[video]\n");
        let saves = dir(&root.join("home/.config/demo-racer/saves"));
        put(&root.join("data/saves/stream-a/demo-racer/lock"), b"");
        let mut parts = Parts::syncing(Vaults {
            sandbox: vec![GameId::parse("demo-racer").unwrap()],
            shared: Vec::new(),
        });
        parts.mounts = vec![Mount {
            path: root.join("games/Demo Racer"),
            writable: false,
        }];
        parts.binds = vec![
            Bind {
                host: own,
                dest: root.join("games/Demo Racer/settings.ini"),
                read_only: false,
            },
            Bind {
                host: saves,
                dest: PathBuf::from("/run/podstage-saves/demo-racer/0"),
                read_only: false,
            },
        ];
        parts.env = BTreeMap::from([("PS_STARTED".to_owned(), "1765000000".to_owned())]);
        parts.ports = vec![
            Port {
                proto: Proto::Tcp,
                port: 52000,
            },
            Port {
                proto: Proto::Udp,
                port: 52009,
            },
        ];
        parts
    }
}

/// Two sandboxes of `s`'s instance: `stream-a` with `a`, `stream-b` with
/// `b` added to its entry.
pub fn two(s: &Scene, a: &str, b: &str) {
    dir(&s.w.homes().join("stream-b"));
    s.config(&format!(
        "[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n{a}\n\
         [[sandbox]]\nname = \"stream-b\"\nport_base = 52300\n{b}\n"
    ));
}

/// `extra_mounts = ["<path>:rw"]`.
pub fn rw(path: &Path) -> String {
    format!("extra_mounts = [{:?}]", format!("{}:rw", path.display()))
}

/// Parts with these game folders only.
pub fn mounts(rows: &[(&Path, bool)]) -> Parts {
    let mut parts = Parts::default();
    parts.mounts = rows
        .iter()
        .map(|(path, writable)| Mount {
            path: path.to_path_buf(),
            writable: *writable,
        })
        .collect();
    parts
}

/// The left-out folders of `spec` with their causes.
pub fn left(spec: &RunSpec) -> Vec<(PathBuf, Cause)> {
    spec.left_out
        .iter()
        .map(|l| (l.path.clone(), l.cause.clone()))
        .collect()
}

/// Every argument, one per line.
pub fn joined(args: &[String]) -> String {
    args.join("\n")
}

/// The value after each `flag`.
pub fn values(args: &[String], flag: &str) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == flag)
        .map(|w| w[1].clone())
        .collect()
}

pub fn env_of(args: &[String]) -> BTreeMap<String, String> {
    values(args, "-e")
        .into_iter()
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap();
            (k.to_owned(), v.to_owned())
        })
        .collect()
}

/// The destinations of every `-v`.
pub fn dests(args: &[String]) -> Vec<String> {
    values(args, "-v")
        .into_iter()
        .map(|v| v.split(':').nth(1).unwrap().to_owned())
        .collect()
}

/// The `-v` value of a folder mounted at its own path: `overlay` when its
/// options name an upper, else plain.
pub fn kind_of(args: &[String], path: &Path) -> Option<&'static str> {
    let at = format!("{0}:{0}", path.display());
    values(args, "-v").iter().find_map(|v| {
        let rest = v.strip_prefix(&at)?;
        if rest.starts_with(":O,upperdir=") {
            Some("overlay")
        } else if rest.is_empty() {
            Some("plain")
        } else {
            None
        }
    })
}
