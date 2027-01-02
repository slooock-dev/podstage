//! What frames a screen: the header, the hint bar, dialogs on a panel, the
//! step dots of an assistant and the tinted notice.

use crate::focus::Rect;
use crate::hints::{Bind, Glyph, Hints};
use crate::paint::line_height;
use crate::theme::color::{self, Color};
use crate::theme::{
    BODY, CAPTION, GAP, HINT_BAR, PANEL_PAD, RADIUS, ROW, S4, S8, S12, S16, S24, S32, SIDE, TITLE,
    TOP,
};
use crate::widgets::{Align, Button, Frame, Id, Image, Part, Target, Text};

/// The header's row; content starts [`S24`] below it.
pub const HEADER_H: f32 = 48.0;
const MENU_W: f32 = 140.0;
const MENU_H: f32 = 44.0;
const GLYPH: f32 = 26.0;
const DIALOG_W: f32 = 640.0;
const DIALOG_WIDE: f32 = 960.0;
const PICTURE: (f32, f32) = (120.0, 180.0);
/// Average advance of a character in em, high for the font: an estimate of
/// a wrapped block that errs high leaves space, one that errs low cuts it.
const ADVANCE_EM: f32 = 0.58;

/// How the client reaches its host, as the header's dot shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Up,
    Retrying,
    Down,
}

impl Link {
    /// The colour of its dot.
    pub fn color(self) -> Color {
        match self {
            Link::Up => color::SUCCESS,
            Link::Retrying => color::WARNING,
            Link::Down => color::DANGER,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Header<'a> {
    pub title: &'a str,
    pub host: Option<(&'a str, Link)>,
    /// The Menu button: its id, label and focus.
    pub menu: Option<(Id, &'a str, bool)>,
    /// A button left of it, or in its place without one: it leads to another
    /// page.
    pub to: Option<(Id, &'a str, bool)>,
    /// A button left of both that acts on the page, as wide as its label.
    pub act: Option<(Id, &'a str, bool)>,
    /// A second one of these, left of it.
    pub also: Option<(Id, &'a str, bool)>,
}

/// A dialog on a [`panel`](Frame::panel): title, a caption, sentences, a
/// picture beside them, the rows of a log, a column of buttons, a hold
/// button and its own hints at the foot.
#[derive(Debug, Clone, Default)]
pub struct Dialog<'a> {
    pub title: &'a str,
    pub caption: &'a str,
    pub lines: &'a [(String, Color)],
    pub picture: Option<&'a Image>,
    /// Lines of a log below the rest across the panel, one caption row
    /// each, cut with an ellipsis.
    pub log: &'a [String],
    /// Wider than a dialog of a choice, for a log.
    pub wide: bool,
    /// Button `i` has the id `first + i`.
    pub buttons: &'a [Button],
    pub first: Id,
    pub hold: Option<&'a str>,
    pub hints: Option<&'a Hints>,
    /// Its buttons get lower, down to [`LOW_ROW`], before a sentence is cut.
    pub whole: bool,
}

/// The lowest button of a [`Dialog::whole`] dialog: still a finger high.
const LOW_ROW: f32 = 40.0;

/// The height of `text` wrapped to `width` at `size`, estimated from the
/// characters; at least one line.
pub fn wrapped_height(text: &str, size: f32, width: f32) -> f32 {
    let per_line = (width / (size * ADVANCE_EM)).max(1.0);
    let lines = text
        .lines()
        .map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.0))
        .sum::<f32>()
        .max(1.0);
    lines * line_height(size)
}

/// `text` cut with an ellipsis to the characters [`wrapped_height`]
/// estimates on one line of `width`: a row that measures at paint time
/// cannot hold a part before a text of unknown width.
pub fn clipped(text: &str, size: f32, width: f32) -> String {
    let fits = (width / (size * ADVANCE_EM)).max(1.0) as usize;
    if text.chars().count() <= fits {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(fits.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

impl Frame {
    /// The parts of `hints`: each badge, a hold's word, the label.
    pub fn hint_parts(&self, hints: &Hints) -> Vec<Part> {
        let mut parts = Vec::new();
        for (bind, label) in hints.shown(self.source) {
            if !parts.is_empty() {
                parts.push(Part::Gap(S24));
            }
            parts.push(Part::Glyph {
                glyph: Glyph::of(bind, self.source),
                size: GLYPH,
                hold: None,
            });
            if bind == Bind::Hold {
                parts.push(Part::Gap(S4));
                parts.push(Part::Text(Text::caption(&*hints.hold).color(color::FAINT)));
            }
            parts.push(Part::Gap(S8));
            parts.push(Part::Text(Text::caption(label).color(color::TEXT)));
        }
        parts
    }

    /// The bar at the foot of the screen: the shown hints at its right, the
    /// note in the width they leave, cut with an ellipsis.
    pub fn hint_bar(&mut self, hints: &Hints) {
        let bar = Rect::new(0.0, self.height() - HINT_BAR, self.width(), HINT_BAR);
        self.fill(bar, color::SURFACE);
        self.fill(Rect::new(0.0, bar.y, bar.w, 1.0), color::STROKE);
        let row = bar.inset_x(SIDE);
        let mut parts = Vec::new();
        if !hints.note.is_empty() {
            let ink = if hints.alert {
                color::DANGER
            } else {
                color::SECONDARY
            };
            parts.push(Part::Flex(Text::caption(&*hints.note).color(ink)));
            parts.push(Part::Gap(S32));
        }
        parts.extend(self.hint_parts(hints));
        self.inline(row, Align::Right, parts);
    }

    /// The header row: the title at the left; the host with its dot and the
    /// buttons at the right. Returns where the content starts.
    pub fn header(&mut self, header: &Header) -> f32 {
        let row = Rect::new(SIDE, TOP, self.width() - 2.0 * SIDE, HEADER_H);
        self.text_mid(row, &Text::title(header.title));
        let mut right = row.x + row.w;
        let menu = Glyph::of(Bind::Menu, self.source);
        let wide = |button: Option<(Id, &str, bool)>| {
            let chars = button.map_or(0, |(_, label, _)| label.chars().count());
            (chars as f32 * CAPTION * ADVANCE_EM + 2.0 * S24).max(MENU_W)
        };
        let buttons = [
            (header.menu, Some(menu), MENU_W),
            (header.to, None, MENU_W),
            (header.act, None, wide(header.act)),
            (header.also, None, wide(header.also)),
        ];
        for (button, glyph, width) in buttons {
            let Some((id, label, focused)) = button else {
                continue;
            };
            let y = row.y + (HEADER_H - MENU_H) / 2.0;
            let rect = Rect::new(right - width, y, width, MENU_H);
            self.header_button(rect, id, label, focused, glyph);
            right = rect.x - S24;
        }
        if let Some((host, link)) = header.host {
            let area = Rect::new(
                row.x + row.w / 3.0,
                row.y,
                right - row.x - row.w / 3.0,
                HEADER_H,
            );
            let parts = vec![
                Part::Dot(link.color().into(), 10.0),
                Part::Gap(S8),
                Part::Text(Text::new(clipped(host, BODY, area.w - 18.0)).color(color::SECONDARY)),
            ];
            self.inline(area, Align::Right, parts);
        }
        TOP + HEADER_H + S24
    }

    fn header_button(
        &mut self,
        rect: Rect,
        id: Id,
        label: &str,
        focused: bool,
        glyph: Option<Glyph>,
    ) {
        let fill = if focused {
            color::RAISED.mix(color::STROKE, 0.8)
        } else {
            color::RAISED
        };
        self.round_rect(rect, MENU_H / 2.0, fill);
        if focused {
            let t = self.focus(id);
            self.focus_ring(rect, MENU_H / 2.0, t);
        }
        let mut parts = Vec::new();
        if let Some(glyph) = glyph {
            parts.push(Part::Glyph {
                glyph,
                size: GLYPH,
                hold: None,
            });
            parts.push(Part::Gap(S8));
        }
        parts.push(Part::Text(Text::new(label).size(CAPTION).semibold()));
        self.inline(rect, Align::Center, parts);
        self.targets.push((rect, Target::Focus(id)));
    }

    /// `total` dots centred on `mid`, those before `current` done, `current`
    /// long. Returns their width.
    pub fn step_dots(&mut self, x: f32, mid: f32, total: usize, current: usize) -> f32 {
        let mut at = x;
        for i in 0..total {
            let (w, ink) = match i.cmp(&current) {
                std::cmp::Ordering::Less => (8.0, color::ACCENT),
                std::cmp::Ordering::Equal => (24.0, color::ACCENT),
                std::cmp::Ordering::Greater => (8.0, color::STROKE),
            };
            self.round_rect(Rect::new(at, mid - 4.0, w, 8.0), 4.0, ink);
            at += w + S8;
        }
        (at - S8 - x).max(0.0)
    }

    /// A card tinted with `tone` around a wrapped sentence. Returns its
    /// height.
    pub fn notice(&mut self, x: f32, y: f32, width: f32, text: &str, tone: Color) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let indent = S16 + 10.0 + S12;
        let inner = width - indent - S16;
        let h = wrapped_height(text, BODY, inner) + 2.0 * S12;
        let rect = Rect::new(x, y, width, h);
        self.round_rect(rect, RADIUS, color::SURFACE.mix(tone, 0.16));
        self.circle(x + S16 + 5.0, y + S12 + line_height(BODY) / 2.0, 5.0, tone);
        let block = Rect::new(x + indent, y + S12, inner, h - 2.0 * S12);
        let ink = tone.mix(color::TEXT, 0.55);
        self.text(block, &Text::new(text).color(ink).wrapped());
        h
    }

    /// `dialog` centred on a panel; returns the panel. A panel too high for
    /// the screen cuts its sentences and log at the bottom and marks the
    /// cut with a triangle: its buttons always stay on the screen.
    pub fn dialog(&mut self, d: &Dialog) -> Rect {
        let wanted = if d.wide { DIALOG_WIDE } else { DIALOG_W };
        let width = wanted.min(self.width() - 2.0 * SIDE);
        let inner_w = width - 2.0 * PANEL_PAD;
        let beside = if d.picture.is_some() {
            PICTURE.0 + S24
        } else {
            0.0
        };
        let line_w = inner_w - beside;
        let heights: Vec<f32> = d
            .lines
            .iter()
            .map(|(l, _)| wrapped_height(l, BODY, line_w))
            .collect();
        let mut lines_h: f32 = heights.iter().sum();
        if d.picture.is_some() {
            lines_h = lines_h.max(PICTURE.1);
        }
        let row_h = line_height(CAPTION);
        let log_gap = if lines_h > 0.0 { S12 } else { 0.0 };
        let log_h = if d.log.is_empty() {
            0.0
        } else {
            log_gap + d.log.len() as f32 * row_h
        };
        let block_h = lines_h + log_h;
        let caption_h = if d.caption.is_empty() {
            0.0
        } else {
            line_height(CAPTION) + S4
        };
        let n = d.buttons.len() + usize::from(d.hold.is_some());
        let hints_h = if d.hints.is_some() { S16 + 40.0 } else { 0.0 };
        let gaps = [block_h > 0.0, n > 0].iter().filter(|g| **g).count() as f32 * S24;
        let avail = if d.hints.is_some() {
            self.height()
        } else {
            self.height() - HINT_BAR
        };
        let around = 2.0 * PANEL_PAD + line_height(TITLE) + caption_h + gaps + hints_h;
        let row_of = |h: f32| ((h + GAP) / n.max(1) as f32 - GAP).clamp(LOW_ROW, ROW);
        let button_h = if d.whole {
            row_of(avail - 2.0 * S16 - around - block_h)
        } else {
            ROW
        };
        let buttons_h = n as f32 * button_h + n.saturating_sub(1) as f32 * GAP;
        let fixed = around + buttons_h;
        let room = (avail - 2.0 * S16 - fixed).max(0.0);
        let cut = block_h > room;
        let block = block_h.min(room);
        let height = fixed + block;
        let panel = Rect::new(
            (self.width() - width) / 2.0,
            ((avail - height) / 2.0).max(S16),
            width,
            height,
        );
        self.panel(panel);
        let x = panel.x + PANEL_PAD;
        let mut y = panel.y + PANEL_PAD;
        let title = Rect::new(x, y, inner_w, line_height(TITLE));
        self.text(title, &Text::title(d.title));
        y += title.h;
        if !d.caption.is_empty() {
            let caption = Rect::new(x, y + S4, inner_w, line_height(CAPTION));
            self.text(caption, &Text::caption(d.caption));
            y += caption_h;
        }
        if block_h > 0.0 {
            y += S24;
            let end = y + block - if cut { row_h } else { 0.0 };
            self.dialog_block(d, Rect::new(x, y, inner_w, end - y), &heights, lines_h);
            if cut {
                self.cut_mark(x + beside, end);
            }
            y += block;
        }
        if n > 0 {
            y += S24;
        }
        for (i, button) in d.buttons.iter().enumerate() {
            self.button(Rect::new(x, y, inner_w, button_h), d.first + i, button);
            y += button_h + GAP;
        }
        if let Some(label) = d.hold {
            self.hold_button(Rect::new(x, y, inner_w, button_h), label);
            y += button_h + GAP;
        }
        if let Some(hints) = d.hints {
            let row = Rect::new(x, y - GAP + S16, inner_w, 40.0);
            let parts = self.hint_parts(hints);
            self.inline(row, Align::Center, parts);
        }
        panel
    }

    /// The mark below a block cut at its bottom, a caption row high at
    /// `y`: more follows than is shown. Returns its height.
    pub fn cut_mark(&mut self, x: f32, y: f32) -> f32 {
        let row = line_height(CAPTION);
        let (cx, cy) = (x + 8.0, y + row / 2.0);
        let points = [(cx - 7.0, cy - 4.0), (cx + 7.0, cy - 4.0), (cx, cy + 4.0)];
        self.triangle(points, color::SECONDARY);
        row
    }

    /// The picture, sentences and log of `d` in `area`, each cut at its
    /// bottom: a sentence to whole lines, the log to whole rows.
    fn dialog_block(&mut self, d: &Dialog, area: Rect, heights: &[f32], lines_h: f32) {
        let end = area.y + area.h;
        let beside = if let Some(picture) = d.picture {
            let h = PICTURE.1.min(area.h);
            if h > 0.0 {
                let rect = Rect::new(area.x, area.y, PICTURE.0 * h / PICTURE.1, h);
                self.round_rect(rect, RADIUS, color::SURFACE);
                self.image_round(rect, RADIUS, picture);
            }
            PICTURE.0 + S24
        } else {
            0.0
        };
        let line = line_height(BODY);
        let mut at = area.y;
        for ((text, ink), h) in d.lines.iter().zip(heights) {
            let shown = h.min(((end - at) / line).floor() * line);
            if shown <= 0.0 {
                return;
            }
            let rect = Rect::new(area.x + beside, at, area.w - beside, shown);
            self.text(rect, &Text::new(&**text).color(*ink).wrapped());
            if shown < *h {
                return;
            }
            at += h;
        }
        let row_h = line_height(CAPTION);
        let mut at = area.y + lines_h + if lines_h > 0.0 { S12 } else { 0.0 };
        for text in d.log {
            if at + row_h > end {
                return;
            }
            let rect = Rect::new(area.x, at, area.w, row_h);
            self.text(rect, &Text::caption(&**text));
            at += row_h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_wrapped_estimate_counts_lines_and_errs_high() {
        let one = line_height(BODY);
        assert_eq!(wrapped_height("", BODY, 400.0), one);
        assert_eq!(wrapped_height("short", BODY, 400.0), one);
        // About 31 characters a line at 400 wide: 70 make three.
        assert_eq!(wrapped_height(&"x".repeat(70), BODY, 400.0), 3.0 * one);
        assert_eq!(wrapped_height("a\nb", BODY, 400.0), 2.0 * one);
    }

    /// Five long log lines beside a picture: the lines are cut with a cue,
    /// the panel and its button stay above the hint bar.
    #[test]
    fn test_a_long_dialog_keeps_its_buttons_on_the_screen() {
        use crate::widgets::{Item, Shape};
        let mut f = Frame::new(1280.0, 800.0, 0.0, 0);
        let picture = Image {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255].into(),
        };
        let lines: Vec<(String, Color)> = (0..5)
            .map(|_| ("podstage: ".to_owned() + &"x".repeat(110), color::SECONDARY))
            .collect();
        let buttons = [Button::new("Close").focused(true)];
        let panel = f.dialog(&Dialog {
            title: "Example Game",
            lines: &lines,
            picture: Some(&picture),
            buttons: &buttons,
            first: 7,
            ..Dialog::default()
        });
        let floor = 800.0 - HINT_BAR;
        assert!(panel.y >= 0.0 && panel.y + panel.h <= floor, "{panel:?}");
        let close = f
            .targets
            .iter()
            .find(|(_, t)| *t == Target::Focus(7))
            .map(|(r, _)| *r)
            .expect("the button is drawn");
        assert!(close.y + close.h <= floor, "{close:?}");
        let cue = f
            .items
            .iter()
            .any(|i| matches!(i, Item::Shape(Shape::Triangle(_), _)));
        assert!(cue, "a cut block shows that more follows");
    }

    /// Eight entries below three sentences on a 16:9 screen: the entries get
    /// lower and no sentence is cut.
    #[test]
    fn test_a_whole_dialog_lowers_its_buttons_and_keeps_its_sentences() {
        use crate::widgets::{Item, Shape};
        let lines: Vec<(String, Color)> = ["Host", "Device", "Version"]
            .map(|l| (l.to_owned(), color::SECONDARY))
            .into();
        for (n, height, full) in [(6, 800.0, true), (8, 800.0, false), (8, 720.0, false)] {
            let mut f = Frame::new(1280.0, height, 0.0, 0);
            let buttons = vec![Button::new("Close"); n];
            let panel = f.dialog(&Dialog {
                title: "Menu",
                lines: &lines,
                buttons: &buttons,
                whole: true,
                ..Dialog::default()
            });
            assert!(panel.y >= 0.0 && panel.y + panel.h <= height - HINT_BAR);
            let rows: Vec<Rect> = f.targets.iter().map(|(r, _)| *r).collect();
            assert_eq!(rows.len(), n);
            assert!(
                rows.windows(2)
                    .all(|r| r[0].y + r[0].h + GAP <= r[1].y + 0.1)
            );
            assert_eq!(rows[0].h == ROW, full, "{n} at {height}: {rows:?}");
            let cut = |i: &Item| matches!(i, Item::Shape(Shape::Triangle(_), _));
            assert!(!f.items.iter().any(cut), "{n} at {height}");
        }
    }
}
