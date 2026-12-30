//! Values a test hands to the core or reads back from it: a sandbox id, a
//! context over a test root and its config file, a paired device as the
//! caller, progress sinks that drop or collect their lines, the fields an
//! error names.

use std::path::Path;
use std::sync::Mutex;

use podstage_core::error::Error;
use podstage_core::paths::Paths;
use podstage_core::run::{Caller, Ctx, Progress};
use podstage_proto::{DeviceId, Sid};

use crate::{lock, must, put};

/// The sandbox id `name`; a name the core refuses fails the test.
pub fn sid(name: &str) -> Sid {
    must(Sid::parse(name), "sandbox id")
}

/// The system context over `root`: [`Paths::under`] with the real runner,
/// process table and clock. A test whose code starts programs or reads
/// processes uses [`World::ctx`](crate::World::ctx) instead.
pub fn ctx(root: &Path) -> Ctx {
    Ctx::system(Paths::under(root))
}

/// Writes `text` as the config file of `ctx`, creating its folder.
pub fn write_config(ctx: &Ctx, text: &str) {
    put(ctx.paths.config_file(), text);
}

/// A paired device as the caller, id `0a1b2c3d`.
pub fn device() -> Caller {
    Caller::Device(must(DeviceId::parse("0a1b2c3d"), "device id"))
}

/// A progress sink that drops every line.
pub struct Quiet;

impl Progress for Quiet {
    fn step(&self, _line: &str) {}
}

/// Collects the progress lines of a call, in order.
#[derive(Default)]
pub struct Lines(pub Mutex<Vec<String>>);

impl Lines {
    /// The lines so far.
    pub fn all(&self) -> Vec<String> {
        lock(&self.0).clone()
    }

    /// The lines so far; none are kept.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.0))
    }
}

impl Progress for Lines {
    fn step(&self, line: &str) {
        lock(&self.0).push(line.to_owned());
    }
}

/// The keys `e` names in its `fields`; empty when it names none.
pub fn fields(e: &Error) -> Vec<String> {
    e.extra
        .get("fields")
        .and_then(|f| f.as_object())
        .map(|f| f.keys().cloned().collect())
        .unwrap_or_default()
}
