//! The scene of the sandbox route tests: a service on a test world with two
//! sandboxes, the requests of a device and of the socket caller, and the
//! reading of a job.

use std::fs;
use std::path::PathBuf;

use podstage_proto::contract::{Contract, check_sample};
use podstage_service::Running;
use podstage_testkit::World;
use serde_json::Value;

use crate::common::jobs::wait_done;
use crate::common::{self, Answer, Request, local, send, start_with, token};

pub const CONFIG: &str = "schema = 1\n\n[web]\nlan = true\n\n\
    [[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\n\
    [[sandbox]]\nname = \"stream-b\"\nport_base = 53000\n";

pub fn contract() -> Contract {
    Contract::load(include_str!("../../../../contracts/client-v2.json")).unwrap()
}

/// What podman says.
#[derive(Clone, Copy)]
pub enum Podman {
    Idle,
    /// The session of `stream-a` runs.
    Running,
    /// The 0.10 container runs.
    Foreign,
    Silent,
}

pub struct Scene {
    pub world: World,
    pub svc: Running,
    token: String,
}

fn set_podman(world: &World, podman: Podman) {
    let fake = world.run();
    if let Podman::Silent = podman {
        fake.on("podman", ["ps"]).no_answer();
        // The longer prefix also wins over a table made before.
        fake.on("podman", ["ps", "-a"]).no_answer();
    }
    let table = fake.podman();
    match podman {
        Podman::Running => {
            table.image("img1").add();
            table
                .container("podstage-session-stream-a")
                .id("aaa")
                .image("img1")
                .session("stream-a")
                .add();
        }
        Podman::Foreign => {
            table.image("img1").add();
            table
                .container("podstage-runtime")
                .id("bbb")
                .image("img1")
                .add();
        }
        Podman::Idle | Podman::Silent => {}
    }
}

pub fn scene(podman: Podman) -> Scene {
    let world = World::new();
    world.config(CONFIG);
    set_podman(&world, podman);
    let token = token(&world);
    let svc = start_with(&world, common::opts());
    Scene { world, svc, token }
}

impl Scene {
    pub fn homes(&self) -> PathBuf {
        self.world.paths().data_dir.join("homes")
    }

    pub fn home(&self, name: &str) -> PathBuf {
        let home = self.homes().join(name);
        fs::create_dir_all(&home).unwrap();
        home
    }

    /// A Steam of the sandbox `name` runs on the host.
    pub fn steam_in(&self, name: &str) {
        let home = self.home(name);
        self.world
            .procs()
            .add_complete(40, "steam")
            .cmdline(["/usr/lib/steam/steam"])
            .environ([("HOME", home.to_str().unwrap())]);
    }

    /// What podman says from now on.
    pub fn podman_says(&self, podman: Podman) {
        set_podman(&self.world, podman);
    }

    pub fn device(&self, req: Request) -> Answer {
        send(&self.svc, &req.bearer(&self.token))
    }

    pub fn socket(&self, req: Request) -> Answer {
        local(&self.svc, &req)
    }

    /// The 202 of a job route, its job's end as the socket caller reads it.
    pub fn job(&self, answer: Answer) -> Value {
        assert_eq!(answer.status, 202, "{answer:?}");
        check_sample(&contract(), "JobStarted", &answer.json()).unwrap();
        let id = answer.json()["job"].as_str().unwrap().to_owned();
        wait_done(self.svc.jobs(), &id);
        let job = self
            .socket(Request::get(&format!("/api/v1/jobs/{id}")))
            .json();
        check_sample(&contract(), "Job", &job).unwrap();
        job
    }

    /// A finished job's result, checked against the contract object.
    pub fn result(&self, answer: Answer, object: &str) -> Value {
        let job = self.job(answer);
        assert_eq!(job["state"], "done", "{job}");
        check_sample(&contract(), object, &job["result"]).unwrap();
        job["result"].clone()
    }
}

/// A move target that is not below the temp folder, where a root is
/// refused.
pub fn new_root() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path().canonicalize().unwrap().join("homes");
    let root = root.to_str().unwrap().to_owned();
    (dir, root)
}

pub fn post(path: &str, body: Value) -> Request {
    Request::post(path, &body.to_string())
}

pub fn request(method: &str, path: &str, body: Value) -> Request {
    Request::new(method, path)
        .header("Content-Type", "application/json")
        .body(body.to_string().as_bytes())
}

pub fn ok(answer: &Answer, status: u16, object: &str) -> Value {
    assert_eq!(answer.status, status, "{answer:?}");
    let body = answer.json();
    check_sample(&contract(), object, &body).unwrap();
    body
}

pub const A: &str = "/api/v1/sandboxes/stream-a";
