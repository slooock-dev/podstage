//! What every page lays out: a column centred on the page with its title,
//! sentences and actions, and the dialogs of the overlays.

use std::cell::Cell;

use podstage_sdlui::chrome::{Dialog, wrapped_height};
use podstage_sdlui::theme::{BODY, GAP, HINT_BAR, PANEL_PAD, ROW, S8, S12, S16, SIDE, TOP};
use podstage_sdlui::widgets::{Button, Kind, Text, color};
use podstage_sdlui::{Action, Frame, Rect, line_height};

/// The widest column of text and actions on a page.
pub(crate) const COLUMN: f32 = 720.0;
/// Height of a secondary action.
pub(crate) const SECONDARY_H: f32 = 52.0;

/// The width of a page's column.
pub(crate) fn column(f: &Frame) -> f32 {
    (f.width() - 2.0 * SIDE).min(COLUMN)
}

/// The left edge of a page's column, centred on the page.
pub(crate) fn left(f: &Frame) -> f32 {
    ((f.width() - column(f)) / 2.0).floor()
}

/// The page's column: `draw` lays it out from the top and returns its end;
/// a short one is lowered to the middle between the top and the hint bar.
pub(crate) fn page(f: &mut Frame, draw: impl FnOnce(&mut Frame, f32) -> f32) {
    let floor = bottom(f);
    f.centred(TOP, floor, draw);
}

/// The lowest y content may reach: above the hint bar.
pub(crate) fn bottom(f: &Frame) -> f32 {
    f.height() - HINT_BAR - S16
}

/// The page's title at `y` in its column; returns where the next line
/// starts.
pub(crate) fn heading_at(f: &mut Frame, y: f32, title: &str) -> f32 {
    let text = Text::display(title);
    let h = line_height(text.size);
    f.text(Rect::new(left(f), y, column(f), h), &text);
    y + h + S8
}

/// A wrapped sentence below `y` in the page's column; returns where the
/// next starts.
pub(crate) fn paragraph(f: &mut Frame, y: f32, text: &str, ink: color::Color) -> f32 {
    if text.is_empty() {
        return y;
    }
    let width = column(f);
    let h = wrapped_height(text, BODY, width);
    f.text(
        Rect::new(left(f), y, width, h),
        &Text::new(text).color(ink).wrapped(),
    );
    y + h + S8
}

/// The page's actions below each other from `y` across its column, a
/// primary higher than the others; action `i` has the id `i`. Returns
/// where they end.
pub(crate) fn actions(f: &mut Frame, y: f32, buttons: &[Button]) -> f32 {
    let mut at = y;
    for (i, button) in buttons.iter().enumerate() {
        let h = if button.kind == Kind::Primary {
            ROW
        } else {
            SECONDARY_H
        };
        f.button(Rect::new(left(f), at, column(f), h), i, button);
        at += h + S12;
    }
    at
}

/// An overlay's dialog: title, sentences, buttons `0..` with the focus,
/// the first primary when `primary`.
pub(crate) fn dialog(
    f: &mut Frame,
    title: &str,
    lines: &[(String, color::Color)],
    labels: &[String],
    focus: usize,
    primary: bool,
) {
    let buttons: Vec<Button> = labels
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let b = Button::new(l.clone()).focused(i == focus);
            if primary && i == 0 { b.primary() } else { b }
        })
        .collect();
    let lines: Vec<(String, color::Color)> = lines
        .iter()
        .filter(|(l, _)| !l.is_empty())
        .cloned()
        .collect();
    f.dialog(&Dialog {
        title,
        lines: &lines,
        buttons: &buttons,
        ..Dialog::default()
    });
}

/// A question whose buttons may be more than the screen holds.
pub(crate) struct Question<'a> {
    pub title: &'a str,
    pub caption: &'a str,
    pub lines: &'a [(String, color::Color)],
    pub buttons: &'a [Button],
    /// So many of them fit.
    pub shown: usize,
}

/// Draws `question` with the button `focus` on the screen; `top` is the
/// first one drawn last.
pub(crate) fn question(f: &mut Frame, question: &Question, focus: usize, top: &Cell<usize>) {
    let len = question.buttons.len();
    let shown = len.min(question.shown);
    let room = shown as f32 * (ROW + GAP) - GAP;
    let first = scroll(top.get(), focus, len, room, |_| ROW);
    top.set(first);
    let panel = f.dialog(&Dialog {
        title: question.title,
        caption: question.caption,
        lines: question.lines,
        buttons: &question.buttons[first..first + shown],
        first,
        ..Dialog::default()
    });
    let (x, end) = (panel.x + panel.w / 2.0, panel.y + panel.h - PANEL_PAD);
    if first > 0 {
        more(f, x, end - room - S12, -1.0);
    }
    if first + shown < len {
        more(f, x, end + S12, 1.0);
    }
}

/// The mark around `(x, y)` that more follows below, or with `dir` -1 above.
pub(crate) fn more(f: &mut Frame, x: f32, y: f32, dir: f32) {
    let (base, tip) = (y - 4.0 * dir, y + 5.0 * dir);
    f.triangle(
        [(x - 9.0, base), (x + 9.0, base), (x, tip)],
        color::SECONDARY,
    );
}

/// [`scroll_by`] of rows [`S12`] apart.
pub(crate) fn scroll(
    top: usize,
    focus: usize,
    len: usize,
    room: f32,
    height: impl Fn(usize) -> f32,
) -> usize {
    scroll_by(top, focus, len, room, S12, height)
}

/// The first of `len` rows to draw into `room`, `height(i)` high and
/// `gap` apart: `top` as long as the row `focus` shows from there, else as
/// near to it as shows that row. A focus past the rows keeps `top`. No room
/// stays free below the last row while one above is hidden.
pub(crate) fn scroll_by(
    top: usize,
    focus: usize,
    len: usize,
    room: f32,
    gap: f32,
    height: impl Fn(usize) -> f32,
) -> usize {
    let fits =
        |from: usize, to: usize| (from..=to).map(|i| height(i) + gap).sum::<f32>() - gap <= room;
    let mut first = top.min(len - 1);
    if focus < len {
        first = first.min(focus);
        while first < focus && !fits(first, focus) {
            first += 1;
        }
    }
    while first > 0 && fits(first - 1, len - 1) {
        first -= 1;
    }
    first
}

/// Moves `focus` over `len` entries of a column; no wrap.
pub(crate) fn step(focus: &mut usize, len: usize, action: &Action) {
    use podstage_sdlui::Dir;
    match action {
        Action::Move(Dir::Up) => *focus = focus.saturating_sub(1),
        Action::Move(Dir::Down) => *focus = (*focus + 1).min(len.saturating_sub(1)),
        _ => {}
    }
}
