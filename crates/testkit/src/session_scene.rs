//! A machine for the session start and stop: sandboxes `stream-a` and
//! `stream-b` (launcher surface, no Steam unless a test says so), each HOME
//! with its Steam folder, the session image (with the launcher and the
//! contract label) in podman's table, podman's seccomp answer, a host tree
//! with the AMD device nodes, and a `podman run` that puts a running
//! container in the table, as `--rm` would after removing the last one of
//! that name, and starts a [`Streamer`] in the share dir on a
//! thread of the test ([`Plan`]). Ports are probed for real: every test has
//! port bases of its own.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use podstage_core::config::Surface;
use podstage_core::error::Result;
use podstage_core::paths::Paths;
use podstage_core::podman::argv::Host;
use podstage_core::run::{Caller, Cmd, Ctx, Outcome};
use podstage_core::session::lifecycle;
use podstage_core::session::state::{self, Record};
use podstage_core::session::{CONTRACT_LABEL, Kind, LAUNCHER_LABEL};
use podstage_proto::Sid;
use podstage_proto::api::{Origin, StartRequest, Started};
use podstage_proto::host::{CONTRACT, ProbeCause, ProbeProblem};

use crate::fake_streamer::{Options, Streamer};
use crate::{FakeProcs, PodmanFake, World, fail, fake_podman, lock, must, wait};

pub use crate::{Lines, put, sid};

/// The session image's id.
pub const IMAGE: &str = "1111111111111111111111111111111111111111111111111111111111111111";

pub struct Scene {
    pub w: World,
    pub ctx: Ctx,
    pub pod: PodmanFake,
    /// The process table of `ctx`, for a scripted answer to change.
    pub procs: Arc<FakeProcs>,
    pub host: Host,
    base: u16,
    /// The `podman run` calls that reached the table, in order.
    pub runs: Arc<AtomicU32>,
    /// What a run starts as the session's streamer.
    pub plan: Arc<Mutex<Plan>>,
    /// The streamers the runs started, in order; stopped with the scene.
    pub streamers: Arc<Mutex<Vec<Streamer>>>,
    /// The init pid each new container gets (`{{.State.Pid}}`); 0 names
    /// none, as podman does.
    pub init_pid: Arc<AtomicU32>,
    /// The cgroup manager `podman info` names.
    pub manager: Arc<Mutex<&'static str>>,
}

/// What a `podman run` of the scene starts in the share dir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// A fake streamer of this contract major.
    Speaks(u32),
    /// A fake streamer that reads each request and closes without an answer.
    Mute,
    /// A fake streamer that binds and dies at once, its socket left behind.
    Dies,
    /// Nothing listens.
    Nothing,
    /// A fake streamer whose probe found no codec, for this cause.
    NoCodec(ProbeCause),
}

/// The probe a fake streamer names for `cause`, its detail the failed
/// check as the stream library words it.
pub fn probe_of(cause: ProbeCause) -> ProbeProblem {
    let detail = match cause {
        ProbeCause::GpuDevice => {
            "Vulkan: Failed to initialize Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY"
        }
        ProbeCause::NoEncoder => "Codecs: No video encode codec supported (H.264, HEVC, AV1).",
        ProbeCause::Failed => "Vulkan: Failed to initialize Vulkan: no suitable device",
    };
    ProbeProblem {
        cause: cause.into(),
        detail: detail.to_owned(),
    }
}

/// The scene with port bases `base` (stream-a) and `base + 300`
/// (stream-b), both HOMEs made; nothing runs.
pub fn scene(base: u16) -> Scene {
    let s = bare(base);
    s.w.sandbox("stream-a");
    s.w.sandbox("stream-b");
    s
}

/// [`scene`] without the HOMEs: the test makes them.
pub fn bare(base: u16) -> Scene {
    let w = World::new();
    let pod = w.run().podman();
    let mut ctx = w.ctx();
    let procs = Arc::new(FakeProcs::new());
    ctx.procs = procs.clone();
    ctx.paths.gpu_vendor_override = Some("amd".to_owned());
    let root = w.root().to_path_buf();
    let exe = root.join("bin/podstage");
    put(&exe, b"#!/bin/sh\n");
    ctx.paths.exe = Some(exe);
    pod.image(IMAGE)
        .name(&ctx.paths.session_image())
        .label(LAUNCHER_LABEL, "1")
        .label(CONTRACT_LABEL, &CONTRACT.to_string())
        .add();
    let host = root.join("host");
    for node in ["dri/card1", "dri/renderD128", "uinput", "uhid"] {
        put(host.join("dev").join(node), b"");
    }
    let ntsync = host.join("dev/ntsync");
    put(&ntsync, b"");
    must(
        fs::set_permissions(&ntsync, fs::Permissions::from_mode(0o666)),
        "the mode of ntsync",
    );
    must(
        fs::create_dir_all(ctx.paths.locks_dir()),
        "the locks folder",
    );
    let profile = root.join("seccomp.json");
    put(
        &profile,
        br#"{"defaultAction":"SCMP_ACT_ERRNO","syscalls":[{"names":["kcmp","read"],"action":"SCMP_ACT_ALLOW"}]}"#,
    );
    let manager = Arc::new(Mutex::new("systemd"));
    let named = manager.clone();
    // A host without a keyboard layout of its own.
    w.run().on("localectl", ["status"]).not_found();
    w.run()
        .on("podman", ["info", "--format", "json"])
        .answer_with(move |_| {
            let mut info = fake_podman::info();
            info["host"]["cgroupManager"] = serde_json::json!(*lock(&named));
            info["host"]["security"] = serde_json::json!({"seccompProfilePath": profile});
            Outcome::Ran {
                status: 0,
                out: info.to_string(),
                err: String::new(),
                truncated: false,
            }
        });
    let runs = Arc::new(AtomicU32::new(0));
    let s = Scene {
        w,
        ctx,
        pod,
        procs,
        host: Host {
            root: host,
            link: None,
        },
        base,
        runs,
        manager,
        plan: Arc::new(Mutex::new(Plan::Speaks(CONTRACT))),
        streamers: Arc::new(Mutex::new(Vec::new())),
        init_pid: Arc::new(AtomicU32::new(0)),
    };
    s.config("", "");
    s
}

impl Drop for Scene {
    /// A process fact read before it was set fails the test, as the world
    /// does for its own table.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.procs.assert_no_unset_reads();
        }
    }
}

/// The id podman gives the `n`-th container of a scene.
pub fn container_id(n: u32) -> String {
    format!("{:064x}", 0xc0ffee00_u64 + u64::from(n))
}

/// The state a play start on podstage's surface writes for the HOME
/// `home`; owner, start time and container are the test's.
pub fn record(home: PathBuf, owner: &str, started: u64, container: Option<String>) -> Record {
    Record {
        owner: owner.to_owned(),
        started,
        origin: Origin::Surface,
        kind: Kind::Play,
        surface: Surface::Podstage,
        resolution: "1920x1080@60".to_owned(),
        container,
        home,
        library_rw: false,
        writes: None,
        prefixes: Vec::new(),
        kept: Vec::new(),
        app: None,
        ends_with_app: false,
        mouse_keyboard: true,
        lan: None,
    }
}

/// A container of a session of `name` that podman lists as running.
pub fn add_running(pod: &PodmanFake, paths: &Paths, name: &str, id: &str) {
    pod.container(&paths.container_name(&sid(name)))
        .id(id)
        .state("running")
        .image(IMAGE)
        .session(name)
        .add();
}

/// The value of `flag` in `args` (`--name x`).
pub fn flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

/// The `-e` variables of `args`.
pub fn env_of(args: &[String]) -> Vec<(String, String)> {
    args.windows(2)
        .filter(|w| w[0] == "-e")
        .filter_map(|w| w[1].split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

pub fn args_of(cmd: &Cmd) -> Vec<String> {
    cmd.args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

impl Scene {
    pub fn root(&self) -> PathBuf {
        self.w.root().to_path_buf()
    }

    pub fn home(&self, name: &str) -> PathBuf {
        self.ctx.paths.data_dir.join("homes").join(name)
    }

    /// Rewrites the config: `a` and `b` go into the entries of stream-a
    /// and stream-b, `tail` after them (games, host settings). The sessions
    /// join no LAN unless `tail` sets `session_lan`.
    pub fn config(&self, a: &str, b: &str) {
        self.config_with(a, b, "");
    }

    pub fn config_with(&self, a: &str, b: &str, tail: &str) {
        let (pa, pb) = (self.base, self.base + 300);
        let tail = match tail.contains("session_lan") {
            true => tail.to_owned(),
            false if tail.contains("[host]\n") => {
                tail.replacen("[host]\n", "[host]\nsession_lan = false\n", 1)
            }
            false => format!("{tail}\n[host]\nsession_lan = false\n"),
        };
        let steam = |extra: &str| {
            if extra.contains("steam =") {
                String::new()
            } else {
                "steam = false\n".to_owned()
            }
        };
        self.w.config(&format!(
            "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = {pa}\n{}{a}\n\n\
             [[sandbox]]\nname = \"stream-b\"\nport_base = {pb}\n{}{b}\n{tail}",
            steam(a),
            steam(b),
        ));
    }

    /// `podman run` answers with a new container that runs. `check` sees
    /// the call first, on the thread of the start.
    pub fn runs_with(&self, check: impl Fn(&Cmd) + Send + Sync + 'static) {
        self.runs_on("podman", &["run"], "running", check);
    }

    /// A run through `program` with the leading words `prefix` answers
    /// with a new container in podman's `state`.
    pub fn runs_on(
        &self,
        program: &str,
        prefix: &[&str],
        state: &str,
        check: impl Fn(&Cmd) + Send + Sync + 'static,
    ) {
        let pod = self.pod.clone();
        let runs = self.runs.clone();
        let state = state.to_owned();
        let plan = self.plan.clone();
        let streamers = self.streamers.clone();
        let init_pid = self.init_pid.clone();
        let paths = self.ctx.paths.clone();
        self.w
            .run()
            .on(program, prefix.iter().copied())
            .answer_with(move |cmd| {
                check(cmd);
                let args = args_of(cmd);
                let Some(name) = flag(&args, "--name").map(str::to_owned) else {
                    fail(format!("a run without --name: {}", cmd.display()));
                };
                let Some(label) = args
                    .windows(2)
                    .find_map(|w| {
                        (w[0] == "--label")
                            .then(|| w[1].strip_prefix("io.podstage.session="))
                            .flatten()
                    })
                    .map(str::to_owned)
                else {
                    fail(format!("a run without a session label: {}", cmd.display()));
                };
                let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
                let id = container_id(n);
                pod.remove_container(&name);
                pod.container(&name)
                    .id(&id)
                    .state(&state)
                    .image(IMAGE)
                    .session(&label)
                    .pid(init_pid.load(Ordering::SeqCst))
                    .add();
                // The runtime session runs no streamer.
                let plan = match label.as_str() {
                    "_runtime" => Plan::Nothing,
                    _ => *lock(&plan),
                };
                let share = paths.share_dir(&Sid::parse(&label).unwrap_or(Sid::RUNTIME));
                let opts = match plan {
                    Plan::Speaks(contract) => Some(Options::new(&share, contract)),
                    Plan::Mute => Some(Options {
                        mute: true,
                        ..Options::new(&share, CONTRACT)
                    }),
                    Plan::Dies => Some(Options {
                        die_after: Some(Duration::ZERO),
                        ..Options::new(&share, CONTRACT)
                    }),
                    Plan::Nothing => None,
                    Plan::NoCodec(cause) => Some(Options {
                        codecs: 0,
                        probe: Some(probe_of(cause)),
                        ..Options::new(&share, CONTRACT)
                    }),
                };
                if let Some(opts) = opts {
                    let mut streamer = Streamer::start(opts);
                    if plan == Plan::Dies {
                        streamer.wait(wait::LIVENESS);
                    }
                    lock(&streamers).push(streamer);
                }
                Outcome::Ran {
                    status: 0,
                    out: format!("{id}\n"),
                    err: String::new(),
                    truncated: false,
                }
            });
    }

    pub fn runs(&self) {
        self.runs_with(|_| {});
    }

    /// What the next runs start as the streamer.
    pub fn plan(&self, plan: Plan) {
        *lock(&self.plan) = plan;
    }

    /// The requests the `n`-th streamer (from 0) got, by type.
    pub fn streamer_requests(&self, n: usize) -> Vec<String> {
        lock(&self.streamers)[n].requests()
    }

    /// A container of a session of `name` that podman lists as running.
    pub fn running(&self, name: &str, id: &str) {
        add_running(&self.pod, &self.ctx.paths, name, id);
    }

    pub fn start_req(&self, req: &StartRequest, lines: &Lines) -> Result<Started> {
        lifecycle::start_on(&self.ctx, Caller::Local, req, lines, &self.host)
    }

    pub fn start(&self, name: &str) -> Result<Started> {
        self.start_req(&req(name), &Lines::default())
    }

    pub fn record(&self, name: &str) -> Option<Record> {
        must(state::load(&self.ctx, &sid(name)), "the session state")
    }

    pub fn state_file(&self, name: &str) -> PathBuf {
        self.ctx
            .paths
            .state_dir()
            .join("sessions")
            .join(name)
            .join(state::FILE)
    }

    /// Sets the time of the last write of `name`'s state `age` before the
    /// scene's clock.
    pub fn age(&self, name: &str, age: Duration) {
        let at: SystemTime = self.ctx.clock.now() - age;
        let file = must(
            fs::File::options().write(true).open(self.state_file(name)),
            "the state file",
        );
        must(file.set_modified(at), "the time of the state file");
    }

    /// A state of `name` as a start of `owner` at `started` writes it.
    pub fn plant(&self, name: &str, owner: &str, started: u64, container: Option<&str>) {
        self.plant_kept(name, owner, started, container, &[]);
    }

    /// [`Scene::plant`] with the kept games `kept`.
    pub fn plant_kept(
        &self,
        name: &str,
        owner: &str,
        started: u64,
        container: Option<&str>,
        kept: &[&str],
    ) {
        let home = self.home(name);
        let planted = Record {
            writes: Some(vec![home.clone()]),
            kept: kept.iter().map(|k| (*k).to_owned()).collect(),
            ..record(home, owner, started, container.map(str::to_owned))
        };
        must(
            state::save(&self.ctx, &sid(name), &planted),
            "plant the state",
        );
    }

    /// The podman calls so far, each as its words after `podman`.
    pub fn podman_calls(&self) -> Vec<Vec<String>> {
        self.w
            .run()
            .calls()
            .iter()
            .filter(|c| c.program == "podman")
            .map(args_of)
            .collect()
    }

    /// The last `podman run`'s words.
    pub fn last_run(&self) -> Vec<String> {
        self.podman_calls()
            .into_iter()
            .rfind(|c| c.first().map(String::as_str) == Some("run"))
            .unwrap_or_else(|| fail("no podman run was called"))
    }

    /// The games list of `name`'s HOME.
    pub fn games_json(&self, name: &str) -> serde_json::Value {
        let path = self
            .home(name)
            .join(podstage_proto::session_files::paths::GAMES);
        let bytes = must(fs::read(&path), "the games list");
        must(serde_json::from_slice(&bytes), "the games list")
    }
}

/// A start of `name` with no answers given.
pub fn req(name: &str) -> StartRequest {
    StartRequest {
        sandbox: sid(name),
        resolution: None,
        surface: None,
        force: false,
        close_sandbox_steam: false,
        confirm_desktop_steam: false,
        always_close_desktop_steam: false,
        leave_out_taken_over: false,
        game: None,
    }
}
