//! The `podman run` arguments of a session container: what `gather` looks
//! up, leaves out and refuses, what `args` spells, what `prepare` puts
//! right, the recordings of 0.10 and one snapshot per vendor and mode; and
//! those of the host's own containers (head, caps, identity).
//!
//! podman and nvidia-ctk never run here: a scripted runner answers in their
//! place. The host's `/sys`, `/dev` and `/usr/lib*` are a tree below the
//! test root (`gather_at`).

#[path = "argv/data.rs"]
mod data;
#[path = "argv/devices.rs"]
mod devices;
#[path = "argv/exec.rs"]
mod exec;
#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "support/podman.rs"]
mod fixtures;
#[path = "argv/head.rs"]
mod head;
#[path = "argv/links.rs"]
mod links;
#[path = "argv/own.rs"]
mod own;
#[path = "argv/recorded.rs"]
mod recorded;
#[allow(dead_code)]
#[path = "support/recordings.rs"]
mod recordings;
#[path = "argv/resolved.rs"]
mod resolved;
#[path = "argv/rows.rs"]
mod rows;
#[path = "support/sandbox_world.rs"]
mod sandbox_world;
#[path = "argv/scene.rs"]
mod scene;
#[path = "argv/session.rs"]
mod session;
mod support;
#[path = "argv/vaults.rs"]
mod vaults;
