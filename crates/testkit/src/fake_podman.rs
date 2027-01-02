//! A podman for the tests above the podman layer: a table of containers
//! and images that answers the command lines `podman::{calls, image,
//! prune}` send, the way podman would, so a test builds the table and calls
//! the real function instead of scripting raw output.
//!
//! [`FakeRun::podman`] registers one answer per leading command words; the
//! answer accepts only the exact shapes below and a call of any other shape
//! (another `--format`, another filter key, a flag such as `-f`) fails the
//! test as an undeclared call with its argv. That is the point: an answer
//! to a shape the real code reads differently would let wrong code pass.
//!
//! | argv after `podman`                                    | sent by                                   |
//! |---------------------------------------------------------|-------------------------------------------|
//! | `info --format json`                                    | `seccomp::asked`, `group::asked`          |
//! | `ps -a --filter name=^podstage-session- --filter name=^podstage-runtime$ --format json` | `calls::ps_sessions`, `calls::running` |
//! | `ps -a --filter label=io.podstage.head --format json`   | `calls::head`                             |
//! | `ps -a --format json`                                   | `calls::containers` (prune)               |
//! | `container inspect --format {{.State.Status}} <name>`   | `calls::inspect`                          |
//! | `container inspect --format {{.State.Pid}} <name>`      | `calls::init_pid`                         |
//! | `stop -t <n> -- <name>`                                 | `calls::stop`                             |
//! | `rm -- <id>`                                            | `prune::remove`                           |
//! | `rm -f -t 0 -- <name or id>` (the LAN switch only)      | `calls::remove_switch`                    |
//! | `images --filter label=<key>[=<v>] --format json`       | `prune::builds`, `doctor::older_images`, `setup::uninstall` |
//! | `image exists <tag or id>`                              | `image::labels`, `setup::uninstall`       |
//! | `image inspect --format json <tag or id>`               | `image::labels`                           |
//! | `image rm -- <id>` (untagged, or tagged without `io.podstage.image`) | `prune::remove`, the fix `old-images.remove` |
//! | `image rm -- <tag>`                                     | `renew::image`, `prune::remove`, `setup::uninstall` |
//! | `build -t <tag> [--build-arg <k>=<v> \| --label <k>=<v>]… <folder>` | `renew::image` |
//! | `tag <tag or id> <new tag>`                             | `renew::image`                            |
//! | `run --rm --pull=never --entrypoint …/podstage-healthcheck … <tag>` | `renew::image` |
//!
//! A container is found by its name or its whole id, an image by its tag
//! or its whole id, as the callers pass them. podman's own state words are
//! kept as given, so an unknown word reaches the caller. A listing keeps
//! the order the table was filled in. An image may have several tags, a
//! tag names one image. `image rm` by a tag takes the tag, and the image
//! with its last one.
//!
//! The builders refuse what podman cannot have: a container whose image id
//! names no added image (compared as the core's `same_image` does: case,
//! `sha256:`, a prefix of 12 or more characters), a duplicate container
//! name or id, a duplicate image id, a tag another image has. `image rm` keeps an
//! image any container still uses by that same comparison. `image rm` by
//! id of a tagged image that carries `io.podstage.image` fails the test:
//! only the uninstall removes this version's tagged build, and by its tag.
//!
//! Refusals carry podman's exit status and message shape: a container that
//! does not exist is exit 125 for `container inspect` and `stop` and exit 1
//! for `rm`; `rm` of a container that is not stopped is exit 2; `image rm`
//! of an image a container still uses is exit 2, of an unknown one exit 1;
//! `image exists` answers exit 1 for a missing image.
//!
//! Not modelled, so covered only by the core's scripted tests: image layers
//! (an untagged image with children is dangling here and not in podman, so
//! the later rounds of the prune loop do not occur), a container that `ps`
//! does not list and `rm` or `image rm` then refuse (the table lists every
//! container, so `KeptWhy::Refused` and a refused `rm` are unreachable
//! through `prune`), a `stop` that takes time.

use std::sync::{Arc, Mutex};

use podstage_core::podman::calls::{HEAD_LABEL, LAN_LABEL, OLD_CONTAINER, OLD_NAME, SESSION_NAMES};
use podstage_core::podman::image::{CONTRACT_LABEL, HOST_BUILD_LABEL, IMAGE_LABEL, SRC_HASH_LABEL};
use podstage_core::run::{Cmd, Outcome};
use podstage_proto::host::CONTRACT;
use serde_json::{Value, json};

use crate::fake_run::{FakeRun, State};
use crate::lock;

mod answers;
mod build;
use answers::*;
pub use build::SOUND_REPORT;

/// States from which a container can be removed without force.
const REMOVABLE: [&str; 6] = [
    "exited",
    "stopped",
    "dead",
    "created",
    "configured",
    "initialized",
];

/// States a `stop` brings to `exited`.
const STOPPABLE: [&str; 3] = ["running", "paused", "stopping"];

#[derive(Clone)]
struct ContainerRow {
    name: String,
    id: String,
    state: String,
    labels: Vec<(String, String)>,
    image_id: String,
    /// The host pid of its init; 0 (podman's word for none) unless set.
    pid: u32,
}

#[derive(Clone)]
struct ImageRow {
    id: String,
    names: Vec<String>,
    labels: Vec<(String, String)>,
    size: i64,
}

#[derive(Default)]
struct Table {
    containers: Vec<ContainerRow>,
    images: Vec<ImageRow>,
    builds: build::Builds,
}

/// The table behind [`FakeRun::podman`]; clones share it.
#[derive(Clone)]
pub struct PodmanFake {
    table: Arc<Mutex<Table>>,
}

/// `podman info --format json` of a rootless podman whose user has the
/// group range from 10000 on.
pub fn info() -> serde_json::Value {
    serde_json::json!({"host": {
        "cgroupManager": "systemd",
        "idMappings": {"gidmap": [
            {"container_id": 0, "host_id": 1000, "size": 1},
            {"container_id": 1, "host_id": 10000, "size": 65536},
        ]},
    }})
}

/// The host's number of a session's device group under [`info`]'s map, for
/// a test that does not run with the main group 2900 or above.
pub const DEVICE_GID: u32 = 12_899;

impl PodmanFake {
    pub(crate) fn install(run: &FakeRun) -> PodmanFake {
        let table = Arc::new(Mutex::new(Table::default()));
        let state = run.state.clone();
        let register =
            |prefix: &[&str], f: fn(&mut Table, &[String]) -> Result<Outcome, String>| {
                let (table, state) = (table.clone(), state.clone());
                run.dynamic(prefix, move |cmd| {
                    let args: Vec<String> = cmd
                        .args
                        .iter()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect();
                    // The table lock is not held while the test fails.
                    let answer = f(&mut lock(&table), &args);
                    answer.unwrap_or_else(|why| reject(&state, cmd, &why))
                });
            };
        // What a start asks beside the containers (`podman::cgroup`): the
        // forwarder slice's weight and, for the head, the cgroup manager. The
        // whole answer holds the group map (`podman::group`). A test's
        // longer declaration wins.
        run.on("systemctl", ["--user", "set-property"]).ok("");
        run.on("podman", ["info", "--format"]).answer_with(|cmd| {
            let json = cmd.args.last().is_some_and(|a| a == "json");
            Outcome::Ran {
                status: 0,
                out: if json {
                    info().to_string()
                } else {
                    "systemd\n".to_owned()
                },
                err: String::new(),
                truncated: false,
            }
        });
        register(&["ps"], ps);
        register(&["container"], container_inspect);
        register(&["stop"], stop);
        register(&["rm"], rm);
        register(&["images"], images);
        register(&["image"], image);
        register(&["build"], build::build);
        register(&["tag"], build::tag);
        // More words than the throwaway runs a test declares itself.
        let check = ["run", "--rm", "--pull=never", "--entrypoint"];
        register(&check, build::check);
        PodmanFake { table }
    }

    /// A container in the making; [`ContainerBuilder::add`] puts it in the
    /// table. `state` is podman's own word, `image` the id of its image.
    pub fn container(&self, name: &str) -> ContainerBuilder<'_> {
        ContainerBuilder {
            fake: self,
            row: ContainerRow {
                name: name.into(),
                id: String::new(),
                state: "running".into(),
                labels: Vec::new(),
                image_id: String::new(),
                pid: 0,
            },
        }
    }

    /// An image in the making, untagged until [`ImageBuilder::name`].
    pub fn image(&self, id: &str) -> ImageBuilder<'_> {
        ImageBuilder {
            fake: self,
            row: ImageRow {
                id: id.into(),
                names: Vec::new(),
                labels: Vec::new(),
                size: 0,
            },
        }
    }

    /// Moves the container to `state`, as podman would on its own.
    pub fn set_state(&self, container: &str, state: &str) {
        let mut t = lock(&self.table);
        match t.containers.iter_mut().find(|c| c.name == container) {
            Some(c) => c.state = state.into(),
            None => crate::fail(format!("podman preset: no container {container}")),
        }
    }

    /// Gives the container another init pid, as a restart of its init
    /// would.
    pub fn set_pid(&self, container: &str, pid: u32) {
        let mut t = lock(&self.table);
        match t.containers.iter_mut().find(|c| c.name == container) {
            Some(c) => c.pid = pid,
            None => crate::fail(format!("podman preset: no container {container}")),
        }
    }

    pub fn remove_container(&self, container: &str) {
        lock(&self.table).containers.retain(|c| c.name != container);
    }

    pub fn remove_image(&self, id: &str) {
        lock(&self.table).images.retain(|i| i.id != id);
    }

    /// The id of the image `tag` names.
    pub fn tagged(&self, tag: &str) -> Option<String> {
        let t = lock(&self.table);
        find_image(&t, tag).map(|n| t.images[n].id.clone())
    }

    /// The ids of all images, in the order they came.
    pub fn image_ids(&self) -> Vec<String> {
        let t = lock(&self.table);
        t.images.iter().map(|i| i.id.clone()).collect()
    }

    /// Every build from now on ends with `status` and prints `out`.
    pub fn build_ends(&self, status: i32, out: &str) {
        lock(&self.table).builds.build = (status, out.into());
    }

    /// Every check of a build from now on ends with `status` and prints
    /// `report`; without this it is [`SOUND_REPORT`].
    pub fn check_ends(&self, status: i32, report: &str) {
        lock(&self.table).builds.check = (status, report.into());
    }

    pub fn has_container(&self, name: &str) -> bool {
        lock(&self.table).containers.iter().any(|c| c.name == name)
    }

    pub fn has_image(&self, id: &str) -> bool {
        lock(&self.table).images.iter().any(|i| i.id == id)
    }

    /// The state word of the container, None when the table has none.
    pub fn state_of(&self, name: &str) -> Option<String> {
        let t = lock(&self.table);
        t.containers
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.state.clone())
    }
}

/// See [`PodmanFake::container`].
#[must_use = "the container is in the table only after `add`"]
pub struct ContainerBuilder<'a> {
    fake: &'a PodmanFake,
    row: ContainerRow,
}

impl ContainerBuilder<'_> {
    pub fn id(mut self, id: &str) -> Self {
        self.row.id = id.into();
        self
    }

    pub fn state(mut self, state: &str) -> Self {
        self.row.state = state.into();
        self
    }

    pub fn image(mut self, image_id: &str) -> Self {
        self.row.image_id = image_id.into();
        self
    }

    pub fn label(mut self, key: &str, value: &str) -> Self {
        set_label(&mut self.row.labels, key, value);
        self
    }

    /// The host pid of the container's init, which `{{.State.Pid}}` names.
    pub fn pid(mut self, pid: u32) -> Self {
        self.row.pid = pid;
        self
    }

    /// The labels of a session container of this program: the session id.
    pub fn session(self, sid: &str) -> Self {
        self.label("io.podstage.session", sid)
            .label("io.podstage.instance", "")
    }

    /// The labels of the switch of the LAN between the sessions.
    pub fn switch(self) -> Self {
        self.label(LAN_LABEL, "1").label("io.podstage.instance", "")
    }

    /// The labels of this program's head container.
    pub fn head(self) -> Self {
        self.label(HEAD_LABEL, "1")
            .label("io.podstage.instance", "")
    }

    /// The instance a session container belongs to (`session` first).
    pub fn instance(self, instance: &str) -> Self {
        self.label("io.podstage.instance", instance)
    }

    /// Fails the test for a container podman cannot have (see the module
    /// doc).
    pub fn add(self) {
        let row = self.row;
        let refusal = {
            let mut t = lock(&self.fake.table);
            let refusal = if row.id.is_empty() {
                Some("has no id".to_string())
            } else if t.containers.iter().any(|c| c.name == row.name) {
                Some("repeats a container name".to_string())
            } else if t.containers.iter().any(|c| c.id == row.id) {
                Some("repeats a container id".to_string())
            } else if !t.images.iter().any(|i| same_image(&i.id, &row.image_id)) {
                Some(format!(
                    "is made from image {:?}, which is not in the table",
                    row.image_id
                ))
            } else {
                None
            };
            if refusal.is_none() {
                t.containers.push(row.clone());
            }
            refusal
        };
        if let Some(why) = refusal {
            crate::fail(format!("podman preset: container {} {why}", row.name));
        }
    }
}

/// See [`PodmanFake::image`].
#[must_use = "the image is in the table only after `add`"]
pub struct ImageBuilder<'a> {
    fake: &'a PodmanFake,
    row: ImageRow,
}

impl ImageBuilder<'_> {
    /// A tag; an image with none is dangling.
    pub fn name(mut self, name: &str) -> Self {
        self.row.names.push(name.into());
        self
    }

    pub fn label(mut self, key: &str, value: &str) -> Self {
        set_label(&mut self.row.labels, key, value);
        self
    }

    pub fn size(mut self, bytes: i64) -> Self {
        self.row.size = bytes;
        self
    }

    /// Fails the test for an image id or a tag that is already in the
    /// table.
    pub fn add(self) {
        let row = self.row;
        let repeated = {
            let mut t = lock(&self.fake.table);
            let keys: Vec<&String> = row.names.iter().chain([&row.id]).collect();
            let repeated = keys.into_iter().find(|key| find_image(&t, key).is_some());
            let repeated = repeated.cloned();
            if repeated.is_none() {
                t.images.push(row);
            }
            repeated
        };
        if let Some(key) = repeated {
            crate::fail(format!(
                "podman preset: image {key} is already in the table"
            ));
        }
    }
}

fn set_label(labels: &mut Vec<(String, String)>, key: &str, value: &str) {
    labels.retain(|(k, _)| k != key);
    labels.push((key.into(), value.into()));
}
