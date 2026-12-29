//! The host library list kept between reads. The scan
//! ([`host_folders`]) reads every library's manifests; a page that polls
//! the game status would pay it per game and sandbox every few seconds.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::error::Result;
use crate::run::Ctx;

use super::{HostFolders, host_folders};

/// The host libraries a start mounts by, shared by every read one value
/// serves. [`KeptLibraries::for_call`] scans once for one call (a start, a
/// write, a doctor run, the status of one game). The service keeps one for
/// the status reads: scanned anew after its start, when a job starts or
/// ends ([`KeptLibraries::note`]) and once the scan is `max_age` old. A library
/// added or removed on the host shows in a status at most that late; a
/// start never reads this one and scans on its own.
#[derive(Debug)]
pub struct KeptLibraries {
    max_age: Duration,
    held: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    /// The last scan and when it began. A scan that failed is not kept.
    scan: Option<(Instant, Arc<HostFolders>)>,
    /// The epoch the scan began in.
    stored: u64,
    /// Raised by a new mark: a scan under way then is not kept as
    /// current.
    epoch: u64,
    /// The last mark [`KeptLibraries::note`] was given.
    mark: Option<u64>,
}

impl KeptLibraries {
    pub fn new(max_age: Duration) -> KeptLibraries {
        KeptLibraries {
            max_age,
            held: Mutex::new(Held::default()),
        }
    }

    /// One scan for the life of the value: the reads of one call share it.
    pub fn for_call() -> KeptLibraries {
        KeptLibraries::new(Duration::MAX)
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `mark` is the jobs' generation: when it is not the one noted last,
    /// the next read scans anew.
    pub fn note(&self, mark: u64) {
        let mut held = self.lock();
        if held.mark.is_some_and(|m| m != mark) {
            held.epoch += 1;
        }
        held.mark = Some(mark);
    }

    /// The scan held while current, else a new one. No lock is held during
    /// the scan: two readers at once may both scan.
    pub(crate) fn get(&self, ctx: &Ctx) -> Result<Arc<HostFolders>> {
        let now = ctx.clock.monotonic();
        let epoch = {
            let held = self.lock();
            if let Some((at, scan)) = &held.scan
                && held.stored == held.epoch
                && now.saturating_duration_since(*at) < self.max_age
            {
                return Ok(scan.clone());
            }
            held.epoch
        };
        let scan = Arc::new(host_folders(ctx)?);
        let mut held = self.lock();
        held.scan = Some((now, scan.clone()));
        held.stored = epoch;
        Ok(scan)
    }
}
