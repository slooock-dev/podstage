//! The Steam button of this device's own on one pad: whether its buttons
//! are Guide, and which of their presses the game gets after all. Time only
//! comes in as an argument; nothing here waits.
//!
//! A button of the choice is kept back only as long as it takes to decide.
//! A press that was not meant then reaches the game late, with its length
//! and its distance to the others.

use podstage_sdlui::steam_button::{Choice, How};

use super::state::{COMBO, button_flag};

/// `SPECIAL_FLAG`.
const GUIDE: u32 = 0x0400;
/// A part of a combination waits this long for the others.
const CHORD_MS: u64 = 100;
/// A choice that is a part of the overlay's combination waits this long for
/// the rest of it: Steam opens its menu on Guide's release, so a Guide taken
/// back would open it.
const OVERLAY_MS: u64 = 200;
/// From the beginning of the first press to that of the second.
const TWICE_MS: u64 = 400;
/// Guide for a choice that is held: a short press opens Steam's menu, and one
/// as long as the hand still holds the button opens its power menu.
const TAP_MS: u64 = 100;
/// Between a late press and the next one of the same button.
const GAP_MS: u64 = 30;
/// Presses under way at once; further ones are lost.
const MOST: usize = 32;

/// A press of one button of the choice, or of Guide for one too short to
/// have been sent as it was held or held until its time was over.
#[derive(Debug, Clone, Copy)]
struct Press {
    flag: u32,
    down: u64,
    up: Option<u64>,
    /// It was not meant: the host gets it, this much later.
    late: Option<u64>,
}

impl Press {
    fn begin(&self) -> Option<u64> {
        Some(self.down + self.late?)
    }

    fn end(&self) -> Option<u64> {
        Some(self.up? + self.late?)
    }

    fn shows(&self, at: u64) -> bool {
        self.begin().is_some_and(|b| b <= at) && self.end().is_none_or(|e| at < e)
    }
}

/// How the held choice stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// Not all of it is held.
    Part,
    /// All of it, since then; not decided.
    Whole(u64),
    /// It is Guide until one is let go.
    Steam,
    /// It is nothing until one is let go.
    Void,
}

/// See the module's text.
#[derive(Debug)]
pub struct SteamButton {
    /// Flags of the choice.
    all: u32,
    how: How,
    /// Those of them held now.
    held: u32,
    /// Those held since before a reset: they do not count.
    stale: u32,
    stands: Stands,
    /// When the first of two presses began.
    first: Option<u64>,
    presses: Vec<Press>,
    /// The last look.
    at: u64,
}

impl SteamButton {
    pub fn new(choice: Choice) -> SteamButton {
        let flags = choice.buttons().each().filter_map(button_flag);
        SteamButton {
            all: flags.fold(0, |all, flag| all | flag),
            how: choice.how(),
            held: 0,
            stale: 0,
            stands: Stands::Part,
            first: None,
            presses: Vec::new(),
            at: 0,
        }
    }

    /// The buttons as the host sees them, of `buttons` held on the pad.
    pub fn sent(&self, buttons: u32) -> u32 {
        let guide = if self.stands == Stands::Steam {
            GUIDE
        } else {
            0
        };
        let late = self.presses.iter().filter(|p| p.shows(self.at));
        late.fold(buttons & !self.all | guide, |all, p| all | p.flag)
    }

    /// The presses kept here.
    pub fn waiting(&self) -> usize {
        self.presses.len()
    }

    /// Forgets all. Of `buttons`, held on the pad now, none counts until it is
    /// pressed anew.
    pub fn reset(&mut self, buttons: u32) {
        self.presses.clear();
        (self.held, self.stands, self.first) = (0, Stands::Part, None);
        self.stale = buttons & self.all;
    }

    /// The pad's `buttons` changed. `overlay`: its combination is held.
    pub fn held(&mut self, buttons: u32, overlay: bool, now: u64) {
        self.turn(now);
        self.stale &= buttons;
        let held = buttons & self.all & !self.stale;
        let (down, up) = (held & !self.held, self.held & !held);
        self.held = held;
        for flag in bits(up) {
            let mut open = self.presses.iter_mut().rev();
            if let Some(p) = open.find(|p| p.flag == flag && p.up.is_none()) {
                p.up = Some(now);
            }
        }
        for flag in bits(down) {
            self.press(flag, now, None);
        }
        if held != self.all {
            self.let_go(now);
        } else if self.stands == Stands::Part {
            self.whole(now);
        }
        if overlay && self.stands != Stands::Part {
            self.first = None;
            self.stands = Stands::Void;
        }
        if overlay || self.stands == Stands::Void {
            self.not_meant(now);
        }
        // Let go before the others came: they cannot come any more.
        if up != 0 && self.stands == Stands::Part && self.first.is_none() {
            self.not_meant(now);
        }
        self.turn(now);
    }

    fn press(&mut self, flag: u32, down: u64, up: Option<u64>) {
        if self.presses.len() < MOST {
            self.presses.push(Press {
                flag,
                down,
                up,
                late: None,
            });
        }
    }

    /// All of the choice is held.
    fn whole(&mut self, now: u64) {
        self.stands = Stands::Whole(now);
        match self.how {
            How::Press if !self.of_the_overlay() => self.steam(),
            How::Twice if self.first.is_some() => self.steam(),
            How::Twice => self.first = Some(now),
            How::Press | How::Hold(_) => {}
        }
    }

    /// Not all of the choice is held any more, or never was.
    fn let_go(&mut self, now: u64) {
        let stood = std::mem::replace(&mut self.stands, Stands::Part);
        if let (Stands::Whole(since), How::Press) = (stood, self.how) {
            // Too short to be sent while it was held.
            self.presses.retain(|p| p.late.is_some());
            self.press(GUIDE, since, Some(now));
            self.not_meant(now);
        }
    }

    /// Guide from now on; no press of its buttons is the game's.
    fn steam(&mut self) {
        self.presses.clear();
        (self.stands, self.first) = (Stands::Steam, None);
    }

    /// Every press not decided goes to the game, from now on and in the
    /// rhythm it had. A single button that is Steam at a press never does.
    fn not_meant(&mut self, now: u64) {
        if self.how == How::Press && self.all.is_power_of_two() {
            let all = self.all;
            self.presses.retain(|p| p.late.is_some() || p.flag != all);
        }
        let waits = |p: &&Press| p.late.is_none();
        let Some(oldest) = self.presses.iter().filter(waits).map(|p| p.down).min() else {
            return;
        };
        let mut late = now - oldest;
        for p in self.presses.iter().filter(waits) {
            let before = self.presses.iter().filter(|b| b.flag == p.flag);
            if let Some(end) = before.filter_map(Press::end).max() {
                late = late.max((end + GAP_MS).saturating_sub(p.down));
            }
        }
        for p in self.presses.iter_mut().filter(|p| p.late.is_none()) {
            p.late = Some(late);
        }
    }

    fn of_the_overlay(&self) -> bool {
        self.all & !COMBO == 0
    }

    /// When the held choice is decided by time.
    fn whole_at(&self) -> Option<u64> {
        let Stands::Whole(since) = self.stands else {
            return None;
        };
        match self.how {
            How::Press => Some(since + OVERLAY_MS),
            How::Hold(ms) => Some(since + u64::from(ms)),
            How::Twice => None,
        }
    }

    /// When the presses kept back are the game's.
    fn given_at(&self) -> Option<u64> {
        if self.how == How::Twice
            && let Some(first) = self.first
        {
            return Some(first + TWICE_MS);
        }
        let mut waiting = self.presses.iter().filter(|p| p.late.is_none());
        let part = self.stands == Stands::Part;
        waiting.next().filter(|_| part).map(|p| p.down + CHORD_MS)
    }

    /// When [`turn`](SteamButton::turn) has something to do next.
    pub fn due(&self) -> Option<u64> {
        let edges = self.presses.iter().flat_map(|p| [p.begin(), p.end()]);
        let edges = edges.flatten().filter(|t| *t > self.at);
        edges.chain(self.whole_at()).chain(self.given_at()).min()
    }

    /// Decides what `now` decides. Called at each [`due`](SteamButton::due)
    /// in turn, no state between is left out.
    pub fn turn(&mut self, now: u64) {
        self.at = now;
        if self.whole_at().is_some_and(|t| t <= now) {
            self.steam();
            if let How::Hold(_) = self.how {
                self.stands = Stands::Void;
                self.press(GUIDE, now, Some(now + TAP_MS));
                self.not_meant(now);
            }
        }
        if self.given_at().is_some_and(|t| t <= now) {
            self.first = None;
            self.not_meant(now);
        }
        self.presses.retain(|p| p.end().is_none_or(|e| e > now));
    }
}

/// Each flag of `flags`.
fn bits(flags: u32) -> impl Iterator<Item = u32> {
    (0..u32::BITS)
        .map(|n| 1 << n)
        .filter(move |f| flags & f != 0)
}
