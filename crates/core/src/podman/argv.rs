//! The `podman run` arguments of a session container (F-RUN-01): the one
//! place that turns "start this sandbox in this mode" into flags.
//!
//! [`gather`] does every lookup on the host and refuses what podman would
//! get wrong or create in silence; [`args`] spells its [`RunSpec`] and
//! reads nothing (no file, clock or environment); [`prepare`] creates the
//! folders the arguments name that podman does not create. The session
//! layer starts the container under its locks; nothing here starts it.
//!
//! What every session container gets: the name of
//! `Paths::container_name` and both labels (sandbox id and instance),
//! `--rm`, never `--replace` (a name another container holds fails the
//! run loudly and that container stays), no `--init` (the image brings
//! its own as ENTRYPOINT), `--log-driver=journald` (podman's default
//! today, and the log page reads the journal), its own network namespace
//! (`--network pasta` with [`MAP_GUEST_ADDR`] pinned, one `-p` per port of
//! the session), the sandbox
//! HOME at `/home/player`, the share dir at `/run/podstage`, the session
//! binary read-only at `/run/podstage-bin/podstage`, and the mode as the
//! first argument after the image. No descriptor beside stdio goes into
//! the container.
//! The host's own containers (head, caps, identity) are [`head`]'s.

mod data;
mod gather;
mod head;
mod host;
mod links;
mod rows;
mod vaults;

use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::{GameId, Sid};

use crate::config::SANDBOX_HOME;
use crate::error::{Error, Result};
use crate::games::mounts::{self, Cause, HomeLink};
use crate::sandbox::overlay::OverlayDirs;
use crate::saves::reconcile::SESSION_BIN;

use super::calls::{INSTANCE_LABEL, SESSION_LABEL};
use super::gpu::Vendor;
use super::ports::Port;
use super::{cgroup, group};

pub use crate::games::places::{home_link, home_link_problem};
pub use gather::{Host, gather, gather_at, reach};
pub(crate) use head::private_folder;
pub use head::{CAPS_TARGET, HEAD_LABEL, HEAD_TARGET, IDENTITY_TARGET, SOCKET_TARGET};
pub use head::{Listen, caps, caps_at, check, head, identity_new, unpack};
pub use host::{nvidia_files, nvidia_wine_dir};
pub(crate) use links::outward_link;

/// Where the share dir of the session lands in the container.
pub const SHARE_TARGET: &str = "/run/podstage";

/// The address pasta maps the host to in a session (`--map-guest-addr`),
/// podman's own default pinned, so `host.containers.internal` names it as
/// before. A connection the host opens to its own address reaches the
/// session from it, so the streamer's RTSP gate admits it for a client on
/// the host; `session.json` hands it over. A value here the streamer does
/// not get refuses every stream from the host itself, silently but for
/// the streamer's log.
pub const MAP_GUEST_ADDR: Ipv4Addr = Ipv4Addr::new(169, 254, 1, 2);

/// The session's address in the LAN between the sessions with its prefix
/// length ([`Lan`]). The streamer refuses every client of that range: without
/// the variable a session could stream another one over the LAN as soon as
/// a launch named its address.
pub const LAN_ENV: &str = "PS_LAN";

/// The variables the host sets itself. A caller's value for one is
/// refused: two sources of one value disagree silently.
pub const HOST_ENV: [&str; 5] = [
    "PS_SESSION",
    "PS_DATA_DIR",
    LAN_ENV,
    "STEAM_COMPAT_MOUNTS",
    "SDL_JOYSTICK_DISABLE_UDEV",
];

/// The variables a session start hands in through [`Parts::env`]: the
/// start stamp, the vault roots, and the resolution, frame-time and input
/// options (R-SES-04). The preview interval is no variable: the streamer
/// reads it from `session.json`. The runtime session ([`Parts::runtime`]) may
/// hand in others for diagnosis; the host process environment never
/// reaches the container.
pub const CALLER_ENV: [&str; 5] = [
    "PS_STARTED",
    "PS_SAVES_VAULT",
    "PS_DYNAMIC_RES",
    "PS_PERF_METRICS",
    "PS_MOUSE_KEYBOARD",
];

const CDI_ALL: &str = "nvidia.com/gpu=all";
const MODESET: &str = "/dev/nvidia-modeset";

/// How long the healthcheck's container may run: podman's `--timeout`,
/// after which conmon kills it, also when nobody waits for it any more.
pub const HEALTHCHECK_LIMIT: Duration = Duration::from_secs(120);

/// The image entrypoint's modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The streamer and the save watcher; the whole `/dev`.
    Stream,
    /// The staged binary's checks (R-DOC-05). What podstage requests: no
    /// `/dev` bind, no `--device /dev/nvidia-modeset`, no card node; Mesa
    /// gets the `renderD*` nodes, NVIDIA the CDI devices. On NVIDIA the
    /// display nodes the CDI spec lists (`/dev/nvidia-modeset` among them)
    /// stay in the container: no podman flag removes a node a CDI spec
    /// adds. The image's `healthcheck.sh` masks them for the one program
    /// that enumerates displays. The security options are the session's
    /// own, `unmask=/proc/*` included: the check proves the session's
    /// wiring, and a narrower set would pass where the session fails.
    Healthcheck,
    /// bash, attached.
    Shell,
}

impl Mode {
    /// The mode's name, the first argument after the image.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Stream => "stream",
            Mode::Healthcheck => "healthcheck",
            Mode::Shell => "shell",
        }
    }
}

/// A host folder the session sees at its own path: a game's folder,
/// read-only as an overlay or writable as a plain bind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub path: PathBuf,
    pub writable: bool,
}

/// A host file or folder at another path in the session: an own copy
/// over a game file, a host save folder at its staging path. A vault is
/// no bind a caller names ([`Vaults`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bind {
    pub host: PathBuf,
    pub dest: PathBuf,
    pub read_only: bool,
}

/// A port of the session, published as `-p <port>:<port>/<proto>` on
/// every host address. The probe takes the same list.
pub type Published = Port;

/// What the session start hands in: plain paths and values, no game type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    pub mounts: Vec<Mount>,
    pub binds: Vec<Bind>,
    /// Keys of [`CALLER_ENV`]; any other key only with [`Parts::runtime`].
    pub env: BTreeMap<String, String>,
    /// Each port once in `-p` and in the probe, however often listed.
    pub ports: Vec<Published>,
    /// The folders the other sessions of this instance write as their
    /// states name them: writable for the link check beside the
    /// config's. A folder a patch took out of the config during a session
    /// stays writable for that session; left out here, a link planted in
    /// it would redirect a row of this start unseen.
    pub others_write: Vec<PathBuf>,
    /// Set by [`Parts::runtime`] only.
    runtime_home: Option<PathBuf>,
    /// Set by [`Parts::syncing`] only.
    vaults: Vaults,
    /// Set by [`Parts::shared_prefixes`] only.
    shared_prefixes: Vec<GameId>,
    /// Set by [`Parts::installs_to`] only.
    steamapps: Option<PathBuf>,
    /// Set by [`Parts::updating`] only.
    updates: Option<Vec<PathBuf>>,
}

/// The save vaults a sandbox session syncs, by game. `gather` builds their
/// binds itself, in the session-files contract's form (Bases): the
/// sandbox's vault root `saves/<sandbox>` while one of `sandbox` syncs and
/// each shared vault `saves/_shared/<game>`, writable at their own path,
/// and the `lock` of each vault, read-only over itself. They are the only
/// binds that may lie in the saves: no row or bind a caller names may.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vaults {
    /// Games whose vault is the sandbox's own, `saves/<sandbox>/<game>`.
    pub sandbox: Vec<GameId>,
    /// Games whose vault is shared, `saves/_shared/<game>`.
    pub shared: Vec<GameId>,
}

impl Parts {
    /// The parts of the runtime session ([`Sid::RUNTIME`]): its HOME and
    /// `env`, which may hold any variable the host does not set itself.
    /// Local caller only: the CLI's `runtime start` builds it from its own
    /// arguments. No request may reach it: `Sid`'s `Deserialize` accepts
    /// `_runtime`, so a route that takes a sid must refuse that one first.
    /// `gather` refuses [`Sid::RUNTIME`] with parts built any other way,
    /// and a sandbox with these.
    pub fn runtime(home: PathBuf, env: BTreeMap<String, String>) -> Parts {
        Parts {
            env,
            runtime_home: Some(home),
            ..Parts::default()
        }
    }

    /// The parts of a sandbox session that syncs `vaults`. The runtime
    /// session has no save binds: [`Parts::runtime`] sets none, and parts
    /// built here have no runtime HOME.
    pub fn syncing(vaults: Vaults) -> Parts {
        Parts {
            vaults,
            ..Parts::default()
        }
    }

    /// These parts with the games the session keeps on a shared prefix.
    /// `gather` binds each one's folder `DATA_DIR/games/<game>` writable
    /// and its `.backups.lock` read-only over itself (session-files
    /// contract, Bases): the runner writes the game's build record there.
    /// No other game's folder is bound. The runtime session binds none.
    pub fn shared_prefixes(self, games: Vec<GameId>) -> Parts {
        Parts {
            shared_prefixes: games,
            ..self
        }
    }

    /// These parts for a session whose Steam installs into `steamapps`, a
    /// folder of this host: bound writable over the HOME's own, which the
    /// session then does not see, and no host library beside it: one of
    /// them would be the lower layer of an overlay while it is written.
    pub fn installs_to(self, steamapps: PathBuf) -> Parts {
        Parts {
            steamapps: Some(steamapps),
            ..self
        }
    }

    /// These parts for Steam at work on orders in the HOME: where the
    /// sandbox writes the host libraries, they are read-only but for
    /// `games`, the folders of the games it is to update. Steam would
    /// update others beside them, and the end of the run cut those off.
    pub fn updating(self, games: Vec<PathBuf>) -> Parts {
        Parts {
            updates: Some(games),
            ..self
        }
    }
}

/// How a folder reaches the container at its host path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Storage {
    /// The host folder is the read-only lower layer; the session's writes
    /// land in the upper of `sandbox::overlay::dirs`.
    Overlay(OverlayDirs),
    /// A plain writable bind: writes reach the host folder.
    Plain,
    /// A plain bind that refuses every write.
    ReadOnly,
}

/// A host library or a game or extra folder, folded (no `..`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    pub storage: Storage,
}

/// A folder the session starts without, and why. The session start names
/// the game it belongs to (`games::mounts::Missing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub path: PathBuf,
    pub cause: Cause,
}

/// The host's 32-bit NVIDIA GL files, its Xwayland GLX module and the
/// folder of its Wine NGX files (DLSS), found by [`nvidia_files`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NvidiaFiles {
    /// Each bound read-only at `/usr/lib32/<name>`.
    pub lib32: Vec<PathBuf>,
    pub glxserver: Option<PathBuf>,
    pub wine: Option<PathBuf>,
}

/// The device nodes of the healthcheck mode, at their paths in the
/// container. Stream and shell bind the whole `/dev` instead.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Devices {
    /// `/dev/dri/renderD*`, sorted: render nodes only, no card node.
    pub render_nodes: Vec<PathBuf>,
    /// The ones of `/dev/uinput`, `/dev/uhid`, `/dev/cuse` that exist.
    pub input_nodes: Vec<PathBuf>,
    /// `/dev/ntsync` exists and opens read-write for this user (R-RUN-13).
    pub ntsync: bool,
}

/// A session's place in the LAN between the sessions. Its own host name
/// resolves to `address` ([`args`]): a game that asks for the addresses of
/// this machine by name then opens its LAN game there, and would else open
/// it on pasta's address, which no other session reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lan {
    pub host: String,
    /// In a /[`Lan::PREFIX`].
    pub address: Ipv4Addr,
}

impl Lan {
    pub const PREFIX: u8 = 24;

    /// `address/24`, as `ip` and [`LAN_ENV`] spell it.
    pub fn cidr(&self) -> String {
        format!("{}/{}", self.address, Self::PREFIX)
    }
}

/// The session's `/home` (F-GAM-06): `dir` holds the mount point of the
/// sandbox HOME and the one link `<user> -> <resolved home>`, and is
/// mounted read-only: it is one folder per instance, and a session that
/// could write it would break or retarget the link under every other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedHome {
    pub link: HomeLink,
    pub dir: PathBuf,
}

/// Everything [`args`] spells, found by [`gather`]. Every path in it is
/// UTF-8 and holds no `:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpec {
    pub sid: Sid,
    /// `Paths::instance`, empty for the default instance.
    pub instance: String,
    pub container: String,
    pub image: String,
    pub mode: Mode,
    /// `-it` instead of `-d`; set for [`Mode::Shell`]. A healthcheck runs
    /// neither: in the foreground, with `--timeout` ([`HEALTHCHECK_LIMIT`]).
    pub attach: bool,
    /// Never `Vendor::Unknown`: `gather` refuses it.
    pub vendor: Vendor,
    /// `--cdi-spec-dir`; None passes none (podman's own specs then).
    pub cdi_dir: Option<PathBuf>,
    pub seccomp: PathBuf,
    /// The session's place in the LAN between the sessions; None for a
    /// session that does not join it, whose arguments then hold nothing of
    /// it. `gather` sets none: the start does, once the LAN is up.
    pub lan: Option<Lan>,
    /// `--cgroup-parent` names [`cgroup::CONTAINER_SLICE`]: only under the
    /// systemd cgroup manager.
    pub cgroup_parent: bool,
    /// `--group-add` names [`group::CONTAINER_GID`], which opens the
    /// session's input devices: only when podman's map holds it, or the
    /// start would be refused.
    pub device_group: bool,
    pub home: PathBuf,
    pub share_dir: PathBuf,
    /// The host's session binary (`Paths::session_binary`), bound
    /// read-only at [`SESSION_BIN`]: what the entrypoint's watcher and
    /// every `podman exec` run. Outside the HOME, so nothing the session
    /// runs can change it.
    pub session_bin: PathBuf,
    /// The host libraries' `steamapps` and the Steam root's
    /// `compatibilitytools.d`: overlays, plain with `library_rw`, and then
    /// for orders as [`Parts::updating`] says.
    pub libraries: Vec<Folder>,
    /// The game folders and the sandbox's extra mounts, merged.
    pub folders: Vec<Folder>,
    pub binds: Vec<Bind>,
    pub home_link: Option<LinkedHome>,
    /// The data folder, set for a sandbox session: [`args`] hands it in as
    /// `PS_DATA_DIR`, the runner's anchor for the lock folder and the game
    /// folders bound at their own path. None for the runtime session.
    pub data_dir: Option<PathBuf>,
    /// Without the variables of [`HOST_ENV`] that [`args`] derives from the
    /// fields above.
    pub env: BTreeMap<String, String>,
    /// Each port once, in the caller's order: the list the session start
    /// probes and the one `-p` publishes, so a port pasta binds was probed
    /// (T-RUN-12).
    pub ports: Vec<Published>,
    pub nvidia: NvidiaFiles,
    pub devices: Devices,
    pub left_out: Vec<LeftOut>,
}

/// The arguments after `podman`, from `run` (or the global
/// `--cdi-spec-dir`) to the mode. Pure: reads no file, clock or
/// environment.
pub fn args(spec: &RunSpec) -> Vec<String> {
    let mut a = Args(Vec::new());
    let nvidia = spec.vendor == Vendor::Nvidia;
    let whole_dev = spec.mode != Mode::Healthcheck;
    if let Some(dir) = &spec.cdi_dir {
        a.push(["--cdi-spec-dir", &text(dir)]);
    }
    // Never pull: a missing image is a refusal, not a registry lookup.
    a.push(["run", "--rm", "--pull=never", "--name", &spec.container]);
    a.push(["--label", &format!("{SESSION_LABEL}={}", spec.sid)]);
    a.push(["--label", &format!("{INSTANCE_LABEL}={}", spec.instance)]);
    // The healthcheck runs in the foreground, within its limit.
    let limit = format!("--timeout={}", HEALTHCHECK_LIMIT.as_secs());
    let how = match (spec.attach, spec.mode) {
        (true, _) => "-it",
        (false, Mode::Healthcheck) => limit.as_str(),
        (false, _) => "-d",
    };
    a.push([how, "--log-driver=journald"]);
    if spec.cgroup_parent {
        // containers.conf may disable cgroups, which drops the parent.
        a.push(["--cgroups=enabled"]);
        a.push(["--cgroup-parent", cgroup::CONTAINER_SLICE]);
    }
    gpu_flags(&mut a, nvidia, whole_dev, &spec.devices.render_nodes);
    a.push(["--security-opt", "label=disable", "--userns=keep-id"]);
    if spec.device_group {
        a.push(["--group-add", &group::CONTAINER_GID.to_string()]);
    }
    a.push([
        "--network",
        &format!("pasta:--map-guest-addr,{MAP_GUEST_ADDR}"),
    ]);
    for p in &spec.ports {
        a.push(["-p", &format!("{0}:{0}/{1}", p.port, p.proto.as_str())]);
    }
    if let Some(lan) = &spec.lan {
        a.push(["--hostname", &lan.host]);
        a.push(["--add-host", &format!("{}:{}", lan.host, lan.address)]);
    }
    a.push(["--tz", "local", "--shm-size=1g"]);
    if !whole_dev {
        if spec.devices.ntsync {
            a.push(["--device", "/dev/ntsync"]);
        }
        for node in &spec.devices.input_nodes {
            a.push(["--device", &text(node)]);
        }
    }
    a.push([
        "--security-opt",
        &format!("seccomp={}", text(&spec.seccomp)),
    ]);
    a.push(["--security-opt", "unmask=/proc/*"]);
    if whole_dev {
        a.push(["-v", "/dev:/dev"]);
    }
    a.push([
        "--tmpfs",
        "/run:rw,mode=1777",
        "-v",
        "/run/udev:/run/udev:ro",
    ]);
    a.volume(&spec.share_dir, Path::new(SHARE_TARGET), "");
    a.volume(&spec.session_bin, Path::new(SESSION_BIN), ":ro");
    if nvidia {
        for lib in &spec.nvidia.lib32 {
            if let Some(name) = lib.file_name() {
                a.volume(lib, &Path::new(host::LIB32_TARGET).join(name), ":ro");
            }
        }
        if let Some(glx) = &spec.nvidia.glxserver
            && let Some(name) = glx.file_name()
        {
            a.volume(glx, &Path::new(host::GLX_TARGET).join(name), ":ro");
        }
        if let Some(wine) = &spec.nvidia.wine {
            a.volume(wine, Path::new(host::WINE_TARGET), ":ro");
        }
    }
    for folder in spec.libraries.iter().chain(&spec.folders) {
        match &folder.storage {
            Storage::Plain => a.volume(&folder.path, &folder.path, ""),
            Storage::ReadOnly => a.volume(&folder.path, &folder.path, ":ro"),
            Storage::Overlay(d) => {
                let opts = format!(":O,upperdir={},workdir={}", text(&d.upper), text(&d.work));
                a.volume(&folder.path, &folder.path, &opts);
            }
        }
    }
    for b in &spec.binds {
        a.volume(&b.host, &b.dest, if b.read_only { ":ro" } else { "" });
    }
    if let Some(linked) = &spec.home_link {
        a.volume(&linked.dir, Path::new("/home"), ":ro");
    }
    a.volume(&spec.home, Path::new(SANDBOX_HOME), "");
    let mut env = spec.env.clone();
    env.insert("PS_SESSION".into(), spec.sid.to_string());
    if let Some(data) = &spec.data_dir {
        env.insert("PS_DATA_DIR".into(), text(data));
    }
    env.insert("STEAM_COMPAT_MOUNTS".into(), compat_mounts(spec));
    if let Some(lan) = &spec.lan {
        env.insert(LAN_ENV.into(), lan.cidr());
    }
    for (key, value) in &env {
        a.push(["-e", &format!("{key}={value}")]);
    }
    a.push([spec.image.as_str(), spec.mode.as_str()]);
    a.0
}

/// The GPU flags: NVIDIA's CDI devices (with the modeset node while the
/// whole `/dev` is bound), Mesa's `/dev/dri`, or for a container without
/// the whole `/dev` the render nodes alone.
fn gpu_flags(a: &mut Args, nvidia: bool, whole_dev: bool, render_nodes: &[PathBuf]) {
    match (nvidia, whole_dev) {
        (true, true) => a.push(["--device", CDI_ALL, "--device", MODESET]),
        (true, false) => a.push(["--device", CDI_ALL]),
        (false, true) => a.push(["--device", "/dev/dri"]),
        (false, false) => {
            for node in render_nodes {
                a.push(["--device", &text(node)]);
            }
        }
    }
}

/// Creates the folders the arguments name and podman does not create:
/// upper and work of every overlay, and the `/home` folder with the mount
/// point of the HOME and its one link, put right whatever it holds (a
/// renamed or moved host user keeps no stale spelling). `Code::TargetExists`
/// when something there holds data, which is never deleted. Call after
/// [`gather`], before the run, under the sandbox lock.
pub fn prepare(spec: &RunSpec) -> Result<()> {
    for folder in spec.libraries.iter().chain(&spec.folders) {
        if let Storage::Overlay(d) = &folder.storage {
            for dir in [&d.upper, &d.work] {
                fs::create_dir_all(dir).map_err(|e| Error::io("create", dir, &e))?;
            }
        }
    }
    match &spec.home_link {
        Some(linked) => host::link_folder(linked),
        None => Ok(()),
    }
}

/// `STEAM_COMPAT_MOUNTS`: the libraries, each followed by its
/// `/home/<user>` spelling while `/home` is the link folder. Without it a
/// library list or a script in that spelling names a path pressure-vessel
/// never binds, and the game finds no files (T-RUN-19).
fn compat_mounts(spec: &RunSpec) -> String {
    let mut list = Vec::new();
    for lib in &spec.libraries {
        list.push(text(&lib.path));
        let alias = spec
            .home_link
            .as_ref()
            .and_then(|l| mounts::alias(&lib.path, &l.link));
        list.extend(alias.map(|a| text(&a)));
    }
    list.join(":")
}

/// `gather` admits UTF-8 paths only, so nothing is lost here.
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

struct Args(Vec<String>);

impl Args {
    fn push<const N: usize>(&mut self, items: [&str; N]) {
        self.0.extend(items.iter().map(|s| (*s).to_owned()));
    }

    fn volume(&mut self, host: &Path, dest: &Path, opts: &str) {
        self.push(["-v", &format!("{}:{}{opts}", text(host), text(dest))]);
    }
}
