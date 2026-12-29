//! Shared test support for the workspace.
//!
//! [`World`] is one test's private root with a fake runner, a fake process
//! table and a fixed clock; [`SandboxFix`] and [`HostSteamFix`] fill it
//! with Steam-shaped files; [`Tree`] compares folders; [`covers!`] ties a
//! test to the feature inventory; `fixture-service` answers like the API
//! from recorded JSON; `fake-streamer` speaks the streamer's side of the
//! host contract, `fake-head` the head's; [`browser`] drives headless
//! Chromium; `enet-probe` connects to a running session's control port the
//! way a host that is not the client would ([`enet_probe`]); [`wait`]
//! bounds every condition wait; [`script`] writes an executable stand-in
//! and [`Chmod`] closes a folder for one test.
//!
//! This crate is test support: a helper that cannot do its job (a fixture
//! file that cannot be written, a call nobody declared) panics with a
//! message that names it, so the test fails where the cause is. Every such
//! panic goes through [`fail`] or an assertion helper named `assert_*`.
//!
//! Core unit tests (`#[cfg(test)]` inside `podstage-core`) cannot use
//! [`World`]: the crate is then compiled twice and its `Ctx` is another
//! type than the one this crate builds. Use an integration test.

pub mod browser;
pub mod contract;
pub mod cover;
pub mod enet_probe;
pub mod fake_head;
pub mod fake_podman;
pub mod fake_procs;
pub mod fake_run;
pub mod fake_streamer;
pub mod files;
pub mod fixture_service;
pub mod logs;
pub(crate) mod safe;
pub mod steam_fix;
pub mod tree;
pub mod wait;
pub mod world;

pub use fake_podman::PodmanFake;
pub use fake_procs::{Facet, FakeProcs, ProcBuilder, fake_pid};
pub use fake_run::{Declare, FakeRun};
pub use files::{Chmod, script};
pub use steam_fix::{ACCOUNTS, Account, HostSteamFix, SandboxFix};
pub use tree::Tree;
pub use world::{FixedClock, World};

/// Fails the running test with `message`.
pub(crate) fn fail(message: impl AsRef<str>) -> ! {
    panic!("testkit: {}", message.as_ref())
}

/// The value of `result`, or a test failure that names `what` and the error.
pub(crate) fn must<T, E: std::fmt::Display>(result: Result<T, E>, what: impl AsRef<str>) -> T {
    result.unwrap_or_else(|e| fail(format!("{}: {e}", what.as_ref())))
}

/// Locks `mutex`; a test that panicked while holding it must not hide the
/// first failure behind a poison error.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
