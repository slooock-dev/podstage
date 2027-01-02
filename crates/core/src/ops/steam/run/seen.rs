//! What the looks at a run remember: when Steam moved last, and what came
//! since.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::run::Ctx;
use crate::steam::orders::Order;

/// Steam moves nothing for so long: it waits for an answer, or the account
/// may not load the game. It says neither in a file.
const STILL: Duration = Duration::from_secs(120);
/// So long an update is clear that does not name the build it is for:
/// Steam clears it by what it knew at its last start, and hears of a newer
/// one seconds after it signed in.
const CLEAR: Duration = Duration::from_secs(30);
/// A new remove waits for further ones before it interrupts a download.
const GATHER: Duration = Duration::from_secs(10);
/// Every so many looks podman is asked whether the container lives.
const ASK_PODMAN: u32 = 8;

/// What the looks at one run have in common.
pub(super) struct Seen {
    looks: u32,
    pulse: Option<(u64, u64)>,
    /// The state of the game folders Steam writes outside its own.
    files: u64,
    moved: Instant,
    /// The updates Steam has nothing left to do for, and since when.
    clear: BTreeMap<u32, Instant>,
    /// The removes that came since, and when the last one did.
    removes: Vec<u32>,
    came: Instant,
    pub(super) idle: u32,
    pub(super) progressed: bool,
}

impl Seen {
    pub(super) fn new(ctx: &Ctx, files: u64) -> Seen {
        let now = ctx.clock.monotonic();
        Seen {
            looks: 0,
            pulse: None,
            files,
            moved: now,
            clear: BTreeMap::new(),
            removes: Vec::new(),
            came: now,
            idle: 0,
            progressed: false,
        }
    }

    /// Counts a look; true for the ones that ask podman.
    pub(super) fn look(&mut self) -> bool {
        self.looks += 1;
        self.looks.is_multiple_of(ASK_PODMAN)
    }

    /// True once `removes` are there and no further one came for
    /// [`GATHER`].
    pub(super) fn gathered(&mut self, now: Instant, removes: &[Order]) -> bool {
        let ids: Vec<u32> = removes.iter().map(|o| o.appid).collect();
        if ids != self.removes {
            self.removes = ids;
            self.came = now;
        }
        !self.removes.is_empty() && now.saturating_duration_since(self.came) >= GATHER
    }

    /// True once `appid` is clear for [`CLEAR`]; `is`: it is so now.
    pub(super) fn clear(&mut self, now: Instant, appid: u32, is: bool) -> bool {
        if !is {
            self.clear.remove(&appid);
            return false;
        }
        let since = *self.clear.entry(appid).or_insert(now);
        now.saturating_duration_since(since) >= CLEAR
    }

    /// Nothing moved for [`STILL`]. `files` is asked only then: Steam says
    /// nothing while it copies a large file into the game's folder.
    pub(super) fn still(
        &mut self,
        now: Instant,
        pulse: (u64, u64),
        files: impl FnOnce() -> u64,
    ) -> bool {
        if self.pulse != Some(pulse) {
            self.pulse = Some(pulse);
            self.moved = now;
        }
        if now.saturating_duration_since(self.moved) < STILL {
            return false;
        }
        let files = files();
        if files == self.files {
            return true;
        }
        self.files = files;
        self.moved = now;
        false
    }
}
