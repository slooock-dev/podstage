//! The screens and the input that reaches them, without SDL.

use crate::focus::{Dir, Rect};
use crate::hints::{Hints, Source};
use crate::input::{Action, Mapper, Raw};
use crate::scale::BASE_HEIGHT;
use crate::theme::{FADE_MS, SCRIM_ALPHA, color, ease};
use crate::widgets::{Frame, GAP, Id, Motion, ROW, Target};

/// From this far on the pointer moves, after a reset.
const WAKE: f32 = 8.0;
/// Frames are no closer together than this.
pub(crate) const FRAME_MS: u64 = 33;
/// A touch or a held button that moved this far up or down scrolls a row.
const DRAG_STEP: f32 = ROW + GAP;
/// Wheel notches of one event that count.
const WHEEL_MAX: f32 = 8.0;

/// One screen of the client or the launcher.
pub trait Screen {
    fn view(&self, f: &mut Frame);
    fn on(&mut self, a: Action) -> Next;

    /// The pointer is on the widget `id`: focus it. A Confirm follows a tap.
    fn point(&mut self, _id: Id) {}

    /// Called between events, for what happens without input. What changes
    /// the picture answers [`Next::Redraw`], else it is not drawn.
    fn tick(&mut self, _now_ms: u64) -> Next {
        Next::Stay
    }

    /// The keyboard types: see [`Action::Text`].
    fn takes_text(&self) -> bool {
        false
    }

    /// What the buttons do here: the screen's hint bar draws these, and the
    /// router passes on no confirm, back, menu or hold they lack. None
    /// passes every action.
    fn hints(&self) -> Option<Hints> {
        None
    }
}

/// What follows an action or a tick.
pub enum Next {
    Stay,
    /// The same screen looks different now.
    Redraw,
    /// A screen on top; `Pop` returns here.
    Push(Box<dyn Screen>),
    Replace(Box<dyn Screen>),
    /// Back to the screen below; without one the loop ends.
    Pop,
    Quit,
}

/// The stack of screens and the input that reaches the top one. A change of
/// screen ends a running hold, press and drag: none may act on a screen that
/// did not show what it was for.
pub struct Router {
    stack: Vec<Box<dyn Screen>>,
    mapper: Mapper,
    /// Of the last frame.
    targets: Vec<(Rect, Target)>,
    pressed: Option<(Rect, Target)>,
    /// The pointer button or finger is down.
    down: bool,
    /// The height from which the next row of a drag counts.
    drag: Option<f32>,
    /// The widget under the free pointer.
    hover: Option<Id>,
    /// The free pointer has not moved since the last reset.
    rests: bool,
    /// Where it was seen first since then.
    seen: Option<(f32, f32)>,
    /// Wheel travel short of a notch.
    wheel: f32,
    dirty: bool,
    animated: bool,
    drawn: Option<u64>,
    /// Where the last input came from.
    source: Source,
    motion: Motion,
    /// The screen changed and its first frame is to come.
    changed: bool,
    /// When the shown screen's first frame was drawn: its fade.
    faded: Option<u64>,
}

impl Router {
    pub fn new(screen: Box<dyn Screen>) -> Router {
        Router {
            stack: vec![screen],
            mapper: Mapper::new(),
            targets: Vec::new(),
            pressed: None,
            down: false,
            drag: None,
            hover: None,
            rests: false,
            seen: None,
            wheel: 0.0,
            dirty: true,
            animated: false,
            drawn: None,
            source: Source::default(),
            // The window's first picture shows its focus without motion.
            motion: Motion {
                settled: true,
                ..Motion::default()
            },
            changed: false,
            faded: None,
        }
    }

    pub fn running(&self) -> bool {
        !self.stack.is_empty()
    }

    pub(crate) fn takes_text(&self) -> bool {
        self.stack.last().is_some_and(|s| s.takes_text())
    }

    /// The picture is stale for a reason the router does not see.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// The next frame draws every motion as ended: a shot shows the screen
    /// at rest.
    pub fn settle(&mut self) {
        self.motion.settled = true;
        self.changed = false;
        self.faded = None;
        self.dirty = true;
    }

    /// Where the last input came from.
    pub fn source(&self) -> Source {
        self.source
    }

    /// Something changed or moves, and the last frame is old enough.
    pub fn redraw_due(&self, now: u64) -> bool {
        (self.dirty || self.animated || self.mapper.holding())
            && self
                .drawn
                .is_none_or(|at| now.saturating_sub(at) >= FRAME_MS)
    }

    /// The top screen's picture, `width` logical units wide. Its widgets are
    /// what the pointer hits from now on. A new screen fades in from the
    /// scrim's darkness over [`FADE_MS`].
    pub fn frame(&mut self, width: f32, now: u64) -> Frame {
        let hold = self.mapper.hold_progress(now);
        let mut frame = Frame::new(width, BASE_HEIGHT, hold, now);
        frame.source = self.source;
        frame.motion = self.motion.clone();
        if std::mem::take(&mut self.changed) {
            self.faded = Some(now);
        }
        if let Some(screen) = self.stack.last() {
            screen.view(&mut frame);
        }
        if let Some(since) = self.faded {
            let t = now.saturating_sub(since) as f32 / FADE_MS as f32;
            if t < 1.0 {
                let all = Rect::new(0.0, 0.0, width, BASE_HEIGHT);
                frame.fill(all, color::SCRIM.alpha(SCRIM_ALPHA * (1.0 - ease(t))));
                frame.animated = true;
            } else {
                self.faded = None;
            }
        }
        self.motion = frame.motion.next();
        self.targets.clone_from(&frame.targets);
        self.animated = frame.animated;
        self.dirty = false;
        self.drawn = Some(now);
        frame
    }

    /// The last widget drawn wins: it lies on top.
    fn hit(&self, x: f32, y: f32) -> Option<(Rect, Target)> {
        self.targets
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .copied()
    }

    /// One input event. False when no screen is left.
    pub fn input(&mut self, raw: Raw, now: u64) -> bool {
        let held = self.mapper.holding();
        match raw {
            Raw::PointerDown { x, y } => {
                self.down = true;
                self.pressed = self.hit(x, y);
                if let Some((_, Target::Hold)) = self.pressed {
                    self.mapper.pointer_hold(true, now);
                    self.drag = None;
                } else {
                    self.drag = Some(y);
                }
            }
            Raw::PointerMove { x, y } if self.down => self.drag_to(x, y, now),
            Raw::PointerMove { x, y } => self.hover(x, y),
            Raw::PointerUp { x, y } => {
                self.down = false;
                self.drag = None;
                self.mapper.pointer_hold(false, now);
                if let Some((r, Target::Focus(id))) = self.pressed.take()
                    && r.contains(x, y)
                {
                    self.point(id);
                    self.act(Action::Confirm);
                }
            }
            Raw::Wheel { y } => self.scroll(y),
            raw => {
                let text = self.takes_text();
                let source = match &raw {
                    Raw::Key { down: true, .. } | Raw::Text(_) => Some(Source::Keyboard),
                    Raw::Pad { down: true, .. } => Some(Source::Pad),
                    _ => None,
                };
                let stick = matches!(raw, Raw::Stick { .. });
                let actions = self.mapper.feed(raw, now, text);
                let source = source.or((stick && !actions.is_empty()).then_some(Source::Pad));
                if let Some(source) = source.filter(|s| *s != self.source) {
                    self.source = source;
                    self.dirty = true;
                }
                actions.into_iter().for_each(|a| self.act(a));
            }
        }
        self.dirty |= held != self.mapper.holding();
        self.running()
    }

    fn point(&mut self, id: Id) {
        if let Some(screen) = self.stack.last_mut() {
            screen.point(id);
            self.dirty = true;
        }
    }

    /// The focus follows the free pointer. A hold that runs was begun on
    /// what had the focus before, so it ends. After a reset the pointer has
    /// to move first: the desktop names its place when a menu frees it, and
    /// the focus would leave the entry the menu opens on.
    fn hover(&mut self, x: f32, y: f32) {
        if self.rests {
            let (from_x, from_y) = *self.seen.get_or_insert((x, y));
            if (x - from_x).hypot(y - from_y) < WAKE {
                return;
            }
            self.rests = false;
        }
        let under = match self.hit(x, y) {
            Some((_, Target::Focus(id))) => Some(id),
            _ => None,
        };
        if under == self.hover {
            return;
        }
        self.hover = under;
        if let Some(id) = under {
            self.mapper.cancel_hold();
            self.point(id);
        }
    }

    /// The pointer moved while down: off a target ends its press, up or down
    /// by a row scrolls. A finger going up pulls the content up, so the
    /// focus goes down.
    fn drag_to(&mut self, x: f32, y: f32, now: u64) {
        if self.pressed.is_some_and(|(r, _)| !r.contains(x, y)) {
            self.pressed = None;
            self.mapper.pointer_hold(false, now);
        }
        // A screen change inside the loop clears `drag`.
        while let Some(from) = self.drag {
            let (dir, step) = if y - from <= -DRAG_STEP {
                (Dir::Down, -DRAG_STEP)
            } else if y - from >= DRAG_STEP {
                (Dir::Up, DRAG_STEP)
            } else {
                break;
            };
            self.drag = Some(from + step);
            self.pressed = None;
            self.mapper.cancel_hold();
            self.act(Action::Move(dir));
        }
    }

    fn scroll(&mut self, y: f32) {
        if !y.is_finite() {
            return;
        }
        self.wheel = (self.wheel + y).clamp(-WHEEL_MAX, WHEEL_MAX);
        while self.wheel.abs() >= 1.0 {
            let (dir, step) = if self.wheel > 0.0 {
                (Dir::Up, 1.0)
            } else {
                (Dir::Down, -1.0)
            };
            self.wheel -= step;
            self.hover = None;
            self.mapper.cancel_hold();
            self.act(Action::Move(dir));
        }
    }

    /// Time passes: holds, repeats and the screen's own work.
    pub fn tick(&mut self, now: u64) -> bool {
        for action in self.mapper.tick(now) {
            self.act(action);
        }
        if let Some(screen) = self.stack.last_mut() {
            let next = screen.tick(now);
            self.apply(next);
        }
        self.running()
    }

    /// An action from outside, for input this crate does not read. A bound
    /// action the screen's hints lack is dropped. A dropped hold still ends
    /// the ring a hold button under an overlay drew while Y was held.
    pub fn act(&mut self, action: Action) {
        if let Some(screen) = self.stack.last_mut() {
            if screen.hints().is_some_and(|h| !h.allows(&action)) {
                self.dirty |= matches!(action, Action::Hold(_));
                return;
            }
            let next = screen.on(action);
            self.dirty = true;
            self.apply(next);
        }
    }

    /// Forgets held buttons, presses and the pointer: the window lost the
    /// focus, or a menu opened over a stream.
    pub fn reset(&mut self) {
        self.dirty |= self.mapper.holding();
        self.mapper.reset();
        self.pressed = None;
        self.down = false;
        self.drag = None;
        self.hover = None;
        self.rests = true;
        self.seen = None;
        self.wheel = 0.0;
    }

    fn apply(&mut self, next: Next) {
        match next {
            Next::Stay => return,
            Next::Redraw => {
                self.dirty = true;
                return;
            }
            Next::Push(s) => self.stack.push(s),
            Next::Replace(s) => {
                self.stack.pop();
                self.stack.push(s);
            }
            Next::Pop => {
                self.stack.pop();
            }
            Next::Quit => self.stack.clear(),
        }
        self.mapper.cancel_hold();
        self.pressed = None;
        self.drag = None;
        self.hover = None;
        self.wheel = 0.0;
        self.targets.clear();
        self.motion = Motion::default();
        self.changed = true;
        self.dirty = true;
    }
}
