//! Prefixes: the lock of a folder outside the sandboxes, desktop processes
//! that use one, the switches between prefix kinds with their journal and
//! backups, the shared prefix's deletion, pin and seed.
//!
//! Every folder lies in the testkit's world; the host's processes come
//! from its process table and podman answers from its table.

#[path = "prefix/support.rs"]
pub(crate) mod support;

#[path = "prefix/backups.rs"]
mod backups;
#[path = "prefix/claims.rs"]
mod claims;
#[path = "prefix/crash.rs"]
mod crash;
#[path = "prefix/desktop.rs"]
mod desktop;
#[path = "prefix/fence.rs"]
mod fence;
#[path = "prefix/global.rs"]
mod global;
#[path = "prefix/journal.rs"]
mod journal;
#[path = "prefix/locks.rs"]
mod locks;
#[path = "prefix/recorded.rs"]
mod recorded;
#[path = "prefix/shared.rs"]
mod shared;
#[path = "prefix/switch.rs"]
mod switch;
#[path = "prefix/vaults.rs"]
mod vaults;
