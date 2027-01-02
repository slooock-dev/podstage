//! Which video packets came and when, as the control message 0x5547. The
//! host lowers the bitrate of a stream that sends these, never above the one
//! asked, and leaves every other stream alone: sending them is the whole
//! switch (`--adaptive-bitrate`).

/// The control message of a report.
pub const REPORT: u16 = 0x5547;
/// How long a report collects.
const EVERY_US: u64 = 50_000;
/// The most packets a report holds.
const MAX: usize = 480;
/// The unit of a report's times.
const TICK_US: u64 = 4;
const LOST: u16 = 0xFFFF;
/// Came, but too long after the report's first packet to say when.
const TOO_LATE: u16 = 0xFFFE;
/// Flag: the report does not start where the one before ended.
const SKIPPED: u8 = 1;

/// The report being collected: the packets from `base`, each with its time.
#[derive(Default)]
pub struct Arrivals {
    base: Option<u16>,
    came: Vec<Option<u64>>,
    opened_us: u64,
    flags: u8,
    sequence: u32,
    /// Packets that came after the report that held their place.
    late: u16,
}

impl Arrivals {
    /// The packet `id` came. A report that is complete with it.
    pub fn packet(&mut self, id: u16, at_us: u64) -> Option<Vec<u8>> {
        let Some(base) = self.base else {
            self.open(id, 0, at_us);
            return None;
        };
        let ahead = usize::from(id.wrapping_sub(base));
        if ahead >= 0x8000 {
            self.late = self.late.saturating_add(1);
            return None;
        }
        if ahead >= MAX && self.came.is_empty() {
            // Right after a report: the host refuses one of nothing.
            self.flags |= SKIPPED;
            self.open(id, 0, at_us);
            return None;
        }
        if ahead >= MAX {
            let (report, next) = self.close(base);
            let gap = usize::from(id.wrapping_sub(next));
            if gap < MAX {
                self.open(next, gap, at_us);
            } else {
                self.flags |= SKIPPED;
                self.open(id, 0, at_us);
            }
            return Some(report);
        }
        if self.came.len() <= ahead {
            self.came.resize(ahead + 1, None);
        }
        self.came[ahead] = Some(at_us);
        if at_us.saturating_sub(self.opened_us) < EVERY_US {
            return None;
        }
        let (report, next) = self.close(base);
        self.base = Some(next);
        self.opened_us = at_us;
        Some(report)
    }

    fn open(&mut self, base: u16, at: usize, at_us: u64) {
        self.base = Some(base);
        self.came.resize(at + 1, None);
        self.came[at] = Some(at_us);
        self.opened_us = at_us;
    }

    /// The report of what was collected, and the id after it.
    fn close(&mut self, base: u16) -> (Vec<u8>, u16) {
        let came = std::mem::take(&mut self.came);
        let first = came.iter().flatten().min().copied().unwrap_or(0);
        let count = came.len() as u16;
        let mut body = vec![1, std::mem::take(&mut self.flags)];
        body.extend(count.to_le_bytes());
        body.extend(base.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(self.sequence.to_le_bytes());
        body.extend((first as u32).to_le_bytes());
        body.extend(std::mem::take(&mut self.late).to_le_bytes());
        body.extend([0, 0]);
        for at in came {
            let entry = at.map_or(LOST, |at| {
                ((at - first) / TICK_US).min(u64::from(TOO_LATE)) as u16
            });
            body.extend(entry.to_le_bytes());
        }
        self.sequence = self.sequence.wrapping_add(1);
        (body, base.wrapping_add(count))
    }
}
