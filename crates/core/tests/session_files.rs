//! The session files of a sandbox start (F-GAM-09): the games list, the
//! stubs, the staged binary and the art copies in the sandbox HOME,
//! `session.json` in the share dir, and what the session's binds need on
//! the host before the arguments are built, pinned on the built `podman
//! run` arguments.
//!
//! podman and nvidia-ctk never run here: the argument builder's scripted
//! runner answers in their place (`argv/scene.rs`).

#[path = "session_files/binds.rs"]
mod binds;
#[path = "support/fake_procs.rs"]
mod fake_procs;
#[path = "session_files/fix.rs"]
mod fix;
#[path = "support/podman.rs"]
mod fixtures;
#[path = "game_support/mod.rs"]
mod game_support;
#[path = "session_files/home.rs"]
mod home;
#[path = "session_files/manifest.rs"]
mod manifest;
#[path = "support/sandbox_world.rs"]
mod sandbox_world;
#[allow(dead_code)]
#[path = "argv/scene.rs"]
mod scene;
#[path = "session_files/share.rs"]
mod share;
mod support;
