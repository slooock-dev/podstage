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
#[path = "argv/head.rs"]
mod head;
#[path = "argv/links.rs"]
mod links;
#[path = "argv/own.rs"]
mod own;
#[path = "argv/recorded.rs"]
mod recorded;
#[path = "argv/resolved.rs"]
mod resolved;
#[path = "argv/rows.rs"]
mod rows;
#[path = "argv/scene.rs"]
pub(crate) mod scene;
#[path = "argv/session.rs"]
mod session;
#[path = "argv/shared.rs"]
mod shared;
#[path = "argv/vaults.rs"]
mod vaults;
