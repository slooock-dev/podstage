//! `stream.json` and `stats.json` in the share folder. Every write of
//! `stream.json` holds [`Streamer::writes`] from its look at the state to
//! the write, so a state read before a change is never written after the
//! newer one.

use std::path::Path;

use podstage_core::fsx;
use podstage_proto::session_files::paths;
use serde::Serialize;

use super::{Point, Streamer, Tracker, lock};
use crate::engine::{Engine, Link};

impl<E: Engine> Streamer<E> {
    /// Applies `f` to the tracker; a change goes to `stream.json` and to
    /// the subscribers at once, as the state is when the write's turn
    /// comes ([`Streamer::writes`]).
    pub(super) fn change(&self, f: impl FnOnce(&mut Tracker, u64) -> bool) {
        if !f(&mut self.tracker(), self.now()) {
            return;
        }
        let state = {
            let _writes = lock(&self.writes);
            let state = self.state();
            write_json(&self.share.join(paths::STREAM), &state);
            self.states.send_replace(state.clone());
            state
        };
        if let Some(probe) = &self.probe {
            probe(Point::Written(&state));
        }
    }

    /// `stream.json` and `stats.json`, each replaced whole: a reader never
    /// sees half a file, and a link a game planted at either name is
    /// replaced, not written through. `stream.json` in one hold of
    /// [`Streamer::writes`] with the look at the state.
    pub(super) fn write_files(&self, link: Option<Link>) {
        let stats = self.counter().take(self.now(), link);
        {
            let _writes = lock(&self.writes);
            let state = self.state();
            if let Some(probe) = &self.probe {
                probe(Point::Refresh(&state));
            }
            write_json(&self.share.join(paths::STREAM), &state);
        }
        write_json(&self.share.join(paths::STATS), &stats);
    }
}

/// Writes `value` to `path` through a temp file and a rename. A failure is
/// logged; the next tick tries again.
fn write_json(path: &Path, value: &impl Serialize) {
    let written = serde_json::to_vec(value)
        .map_err(|e| e.to_string())
        .and_then(|bytes| fsx::write_atomic(path, &bytes).map_err(|e| e.to_string()));
    if let Err(e) = written {
        tracing::warn!("cannot write {}: {e}", path.display());
    }
}
