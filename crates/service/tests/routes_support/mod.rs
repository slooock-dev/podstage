//! The fixture of the game and save route tests: a service on a world with
//! sandboxes `stream-a` and `stream-b`, the contract, and the calls.

#![allow(dead_code)] // each test binary uses a part of it

use std::fs;
use std::path::{Path, PathBuf};

use podstage_core::steam::binvdf::{BinDoc, Field, Value as Vdf};
use podstage_proto::api::{Method, ROUTES};
use podstage_proto::contract::{Contract, check_sample};
use podstage_service::Running;
use podstage_testkit::{ACCOUNTS, World, wait};
use serde_json::Value;

use crate::common::{Answer, Request, local, send, start, token};

pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

pub struct Fix {
    pub world: World,
    pub svc: Running,
    pub token: String,
    contract: Contract,
}

/// A game in the config without any file on disk: a proton game with a
/// prefix per sandbox.
pub const EXAMPLE: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
"#;

/// The same game, shared, with a save pair.
pub const SHARED: &str = r#"
[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "proton_experimental"
prefix_mode = "shared"

[[game.saves]]
host = "/srv/saves/example"
sandbox = "${PREFIX}/drive_c/users/steamuser/Saved Games/Example"
"#;

/// A game that runs in the desktop's prefix on one of Steam's own Proton
/// builds.
pub const TAKEOVER: &str = r#"
[[game]]
id = "demo-racer"
name = "Demo Racer"
kind = "proton"
target = "/srv/games/racer/Racer.exe"
compat_tool = "proton_experimental"
prefix_mode = "desktop"
prefix_path = "/srv/steam/steamapps/compatdata/4000"
desktop_appid = 4000
"#;

pub fn fix(games: &str) -> Fix {
    let world = World::new();
    world.run().podman();
    let svc = start(&world);
    let f = Fix::around(world, svc);
    f.config(games);
    for sid in ["stream-a", "stream-b"] {
        fs::create_dir_all(f.home(sid).join(".local/share/Steam/steamapps/compatdata")).unwrap();
    }
    f
}

impl Fix {
    /// The fixture of a service a test started itself.
    pub fn around(world: World, svc: Running) -> Fix {
        let token = token(&world);
        let contract =
            Contract::load(include_str!("../../../../contracts/client-v2.json")).unwrap();
        Fix {
            world,
            svc,
            token,
            contract,
        }
    }

    pub fn config(&self, games: &str) {
        self.world.config(&format!(
            "schema = 1\n\n[web]\nlan = true\n\n\
             [[sandbox]]\nname = \"stream-a\"\nport_base = 52000\n\n\
             [[sandbox]]\nname = \"stream-b\"\nport_base = 52400\n{games}"
        ));
    }

    pub fn data(&self) -> PathBuf {
        self.world.paths().data_dir
    }

    pub fn config_text(&self) -> String {
        fs::read_to_string(self.world.paths().config_file()).unwrap()
    }

    pub fn home(&self, sid: &str) -> PathBuf {
        self.data().join("homes").join(sid)
    }

    /// The host's home of this world, where the local caller browses.
    pub fn host_home(&self) -> PathBuf {
        self.world.paths().home.unwrap()
    }

    pub fn game_dir(&self, id: &str) -> PathBuf {
        self.data().join("games").join(id)
    }

    /// A session container of `sid`, running.
    pub fn session_runs(&self, sid: &str) {
        let pm = self.world.run().podman();
        let image = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        pm.image(image)
            .name("localhost/podstage-session:latest")
            .add();
        pm.container(&format!("podstage-session-{sid}"))
            .id("aaaaaaaaaaaa")
            .image(image)
            .state("running")
            .session(sid)
            .add();
    }

    /// The container of 0.10, running.
    pub fn old_session_runs(&self) {
        let pm = self.world.run().podman();
        let image = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        pm.image(image)
            .name("localhost/podstage-runtime:latest")
            .add();
        pm.container("podstage-runtime")
            .id("bbbbbbbbbbbb")
            .image(image)
            .state("running")
            .add();
    }

    /// `method path` as a signed-in device over TCP.
    pub fn device(&self, method: &str, path: &str, body: Option<&Value>) -> Answer {
        send(&self.svc, &request(method, path, body).bearer(&self.token))
    }

    /// `method path` over the unix socket.
    pub fn local(&self, method: &str, path: &str, body: Option<&Value>) -> Answer {
        local(&self.svc, &request(method, path, body))
    }

    pub fn get(&self, path: &str) -> Answer {
        self.device("GET", path, None)
    }

    pub fn post(&self, path: &str, body: Value) -> Answer {
        self.device("POST", path, Some(&body))
    }

    pub fn patch(&self, path: &str, body: Value) -> Answer {
        self.device("PATCH", path, Some(&body))
    }

    pub fn delete(&self, path: &str, body: Value) -> Answer {
        self.device("DELETE", path, Some(&body))
    }

    /// The body of a `status` answer, checked against contract object
    /// `object`.
    pub fn ok(&self, answer: Answer, status: u16, object: &str) -> Value {
        assert_eq!(
            answer.status,
            status,
            "{}",
            String::from_utf8_lossy(&answer.body)
        );
        let json = answer.json();
        check_sample(&self.contract, object, &json).unwrap_or_else(|e| panic!("{object}: {e}"));
        json
    }

    /// The finished job a 202 answer started, read over the socket.
    pub fn job(&self, answer: Answer) -> Value {
        let json = self.ok(answer, 202, "JobStarted");
        let id = json["job"].as_str().unwrap().to_owned();
        wait::until_some(&format!("the end of job {id}"), || {
            let job = self
                .local("GET", &format!("/api/v1/jobs/{id}"), None)
                .json();
            (job["state"] != "running").then_some(job)
        })
    }

    /// The result of a job that ended well, checked against `object`.
    pub fn done(&self, answer: Answer, object: &str) -> Value {
        let job = self.job(answer);
        assert_eq!(job["state"], "done", "{job}");
        let result = job["result"].clone();
        check_sample(&self.contract, object, &result).unwrap_or_else(|e| panic!("{object}: {e}"));
        result
    }

    /// The code a job that failed ended with.
    pub fn failed(&self, answer: Answer) -> String {
        let job = self.job(answer);
        assert_ne!(job["state"], "done", "{job}");
        job["code"].as_str().unwrap().to_owned()
    }
}

/// `method path` with a JSON body, when one is given.
pub fn request(method: &str, path: &str, body: Option<&Value>) -> Request {
    let req = Request::new(method, path);
    match body {
        Some(body) => req
            .header("Content-Type", "application/json")
            .body(body.to_string().as_bytes()),
        None => req,
    }
}

/// Every route of `ids`, with its captures filled.
pub fn routes_of(ids: &[&str]) -> Vec<(&'static str, &'static str, String)> {
    ROUTES
        .iter()
        .filter(|r| ids.contains(&r.id))
        .map(|r| {
            let path = r
                .path
                .replace("{sid}", "stream-a")
                .replace("{game}", "example-game")
                .replace("{index}", "0")
                .replace("{slot}", "grid")
                .replace("{source}", "scan");
            let method = match r.method {
                Method::Get => "GET",
                Method::Post => "POST",
                Method::Patch => "PATCH",
                Method::Delete => "DELETE",
            };
            (r.id, method, path)
        })
        .collect()
}

pub fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A Wine prefix in `dir`: `pfx/system.reg` and `drive_c/users`.
pub fn make_prefix(dir: &Path) {
    fs::create_dir_all(dir.join("pfx/drive_c/users/steamuser")).unwrap();
    fs::write(dir.join("pfx/system.reg"), "reg").unwrap();
    fs::write(dir.join("version"), "1700000000 proton-9.0-1\n").unwrap();
}

/// A Heroic sideload of Sample Quest on the desktop's Proton Experimental,
/// its prefix started. Call once per world, then [`heroic_args`] to change
/// the launcher arguments Heroic holds.
pub fn heroic_sideload(f: &Fix) {
    let _ = f.world.host_steam().proton_experimental();
    let home = f.host_home();
    let exe = home.join("games/quest/Quest.exe");
    put(&exe, "MZ");
    let prefix = home.join("games/prefix-quest");
    make_prefix(&prefix);
    let root = home.join(".config/heroic");
    put(
        &root.join("sideload_apps/library.json"),
        &serde_json::json!({"games": [{"app_name": "side1", "title": "Sample Quest",
            "install": {"executable": exe, "platform": "Windows"}}]})
        .to_string(),
    );
    let (bin, prefix) = heroic_paths(f);
    heroic_args(f, "", &bin, &prefix);
}

/// Rewrites the sideload's settings with launcher arguments `args`.
pub fn heroic_args(f: &Fix, args: &str, bin: &Path, prefix: &Path) {
    put(
        &f.host_home().join(".config/heroic/GamesConfig/side1.json"),
        &serde_json::json!({"side1": {"winePrefix": prefix, "launcherArgs": args,
            "wineVersion": {"bin": bin, "type": "proton"}}})
        .to_string(),
    );
}

/// The Proton and the prefix [`heroic_sideload`] names.
pub fn heroic_paths(f: &Fix) -> (PathBuf, PathBuf) {
    (
        f.host_home()
            .join(".local/share/Steam/steamapps/common/Proton - Experimental/proton"),
        f.host_home().join("games/prefix-quest"),
    )
}

/// The appid of the shortcut [`desktop_takeover`] makes.
pub const RACER_ID: u32 = 3_000_000_002;

/// A desktop Steam with one non-Steam shortcut, Demo Racer on Proton
/// Experimental, already started there: a row that offers the take-over in
/// place, which asks for `library_rw` in every overlay sandbox.
pub fn desktop_takeover(f: &Fix) {
    let steam = f
        .world
        .host_steam()
        .logged_in("player_one")
        .proton_experimental()
        .compat_mapping(RACER_ID, "proton_experimental");
    let root = steam.steam().to_path_buf();
    make_prefix(&root.join("steamapps/compatdata").join(RACER_ID.to_string()));
    let exe = f.host_home().join("games/racer/Racer.exe");
    put(&exe, "MZ");
    let text = |key: &str, value: String| Field {
        key: key.as_bytes().to_vec(),
        value: Vdf::Str(value.into_bytes()),
    };
    let record = vec![
        Field {
            key: b"appid".to_vec(),
            value: Vdf::Int32(RACER_ID),
        },
        text("AppName", "Demo Racer".into()),
        text("Exe", format!("\"{}\"", exe.display())),
        text(
            "StartDir",
            format!("\"{}\"", exe.parent().unwrap().display()),
        ),
    ];
    let doc = BinDoc {
        root: vec![Field {
            key: b"shortcuts".to_vec(),
            value: Vdf::Map(vec![Field {
                key: b"0".to_vec(),
                value: Vdf::Map(record),
            }]),
        }],
    };
    let dir = root.join(format!("userdata/{}/config", ACCOUNTS[0].account_id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("shortcuts.vdf"), doc.to_bytes().unwrap()).unwrap();
}
