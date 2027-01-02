//! How the page of a game looks: its name, its size and its update, then the
//! rows, those of the sandboxes under a caption of their own.

use podstage_sdlui::theme::{BODY, BUTTON_RADIUS, CAPTION, S4, S8, S16, S24, SIDE};
use podstage_sdlui::widgets::{Align, Part, Text, color};
use podstage_sdlui::{Frame, Header, Rect, line_height, tr};

use super::super::merge::work;
use super::super::orders::{order_text, size_text};
use super::super::view::ROW_H;
use super::{OneGame, OneRow};
use crate::screens::layout::{more, scroll_by};
use crate::screens::{App, bottom};

/// A check box and its stroke.
const BOX: f32 = 22.0;
const STROKE: f32 = 2.0;

/// What draws a row at its right.
enum End {
    Nothing,
    Checked(bool),
    Word(String),
}

impl App {
    /// The line under the name: where the game comes from, the PC, the size,
    /// what Steam does or waits for.
    fn one_facts(&self, one: &OneGame) -> Vec<Part> {
        let lang = self.lang();
        let mut facts: Vec<(String, color::Color)> = Vec::new();
        let game = one.game();
        if let Some(game) = game {
            facts.push((self.origin_word(game), color::SECONDARY));
        }
        let pc = self.pc(one.host);
        if let Some(pc) = pc.filter(|_| self.several()) {
            facts.push((self.pc_name(pc), color::SECONDARY));
        }
        if let Some(size) = game.and_then(|g| g.size) {
            facts.push((size_text(size), color::SECONDARY));
        }
        let mut orders = one.list.orders.iter();
        let order = orders.find(|o| (o.host, o.order.appid) == (one.host, one.appid));
        if let Some(order) = order {
            facts.push(order_text(lang, order));
        } else if pc.and_then(work).is_none()
            || !game.is_some_and(|g| g.updating.contains(&one.host))
        {
            if game.is_some_and(|g| g.waiting.contains(&one.host)) {
                facts.push((tr(lang, "Update waiting", &[]), color::WARNING));
            }
        } else {
            facts.push((tr(lang, "Update running", &[]), color::WARNING));
        }
        let mut parts = Vec::new();
        for (text, ink) in facts {
            if !parts.is_empty() {
                let dot = Text::caption("  \u{b7}  ").color(color::SECONDARY);
                parts.push(Part::Text(dot));
            }
            parts.push(Part::Text(Text::caption(text).color(ink)));
        }
        parts
    }

    fn one_row(&self, one: &OneGame, row: &OneRow) -> (String, End) {
        let lang = self.lang();
        match row {
            OneRow::Play => (tr(lang, "Play", &[]), End::Nothing),
            OneRow::Update => (tr(lang, "Update", &[]), End::Nothing),
            OneRow::Shown(sid) => {
                let on = one.sandbox(sid).is_some_and(|b| one.shows(b));
                (sid.to_string(), End::Checked(on))
            }
            OneRow::Start => {
                let on = |b: &&podstage_proto::api::Sandbox| b.autostart_app == Some(one.appid);
                let boxes = one.boxes.iter().flatten().filter(on);
                let names: Vec<&str> = boxes.map(|b| b.name.as_str()).collect();
                let word = if names.is_empty() {
                    tr(lang, "Off", &[])
                } else {
                    names.join(", ")
                };
                (tr(lang, "Start with the session", &[]), End::Word(word))
            }
            OneRow::Remove => (tr(lang, "Remove", &[]), End::Nothing),
        }
    }

    pub(in crate::screens) fn view_one(&self, one: &OneGame, f: &mut Frame) {
        let lang = self.lang();
        let mut y = f.header(&Header {
            title: &one.name,
            ..Header::default()
        });
        let (width, line_h) = (f.width() - 2.0 * SIDE, line_height(CAPTION));
        f.inline(
            Rect::new(SIDE, y, width, line_h),
            Align::Left,
            self.one_facts(one),
        );
        y += line_h + S16;
        let note = f.notice(SIDE, y, width, &one.note, color::DANGER);
        if note > 0.0 {
            y += note + S16;
        }
        let rows = self.one_rows(one);
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let first_box = rows.iter().position(|r| matches!(r, OneRow::Shown(_)));
        let after = rows
            .iter()
            .rposition(|r| matches!(r, OneRow::Shown(_)))
            .map(|i| i + 1);
        // A game in a HOME and one whose sandboxes are still read have a
        // line in place of the boxes.
        let instead = if self.is_alone(one) {
            let places = one.places();
            let names: Vec<&str> = places.iter().map(|p| p.sandbox.as_str()).collect();
            Some(tr(
                lang,
                "It lies in {sandbox} and shows there alone.",
                &[("sandbox", &names.join(", "))],
            ))
        } else if one.boxes.is_none() {
            Some(tr(lang, "Reading the sandboxes ...", &[]))
        } else {
            None
        };
        if let Some(line) = instead {
            let text = Text::caption(line).color(color::SECONDARY);
            f.text(Rect::new(SIDE, y, width, line_h), &text);
            y += line_h + S16;
        }
        // The caption over the boxes, and what an every-game sandbox loses.
        let every = one.boxes.iter().flatten().any(|b| b.apps.is_empty());
        let captions = if every { 2.0 } else { 1.0 };
        let extra = |i: usize| match i {
            _ if Some(i) == first_box => captions * (line_h + S4) + S8,
            _ if Some(i) == after => S8,
            _ => 0.0,
        };
        let height = |i: usize| ROW_H + extra(i);
        let focus = Self::one_focus(one, &rows);
        let room = bottom(f) - y;
        let first = scroll_by(one.top.get(), focus, rows.len(), room, S8, height);
        one.top.set(first);
        let mut drawn = first;
        for (i, row) in rows.iter().enumerate().skip(first) {
            if y + height(i) > bottom(f) + 0.5 {
                break;
            }
            if Some(i) == first_box {
                let mut at = y + S4;
                let title = Text::caption(tr(lang, "In these sandboxes", &[])).semibold();
                f.text(
                    Rect::new(SIDE, at, width, line_h),
                    &title.color(color::SECONDARY),
                );
                at += line_h + S4;
                if every {
                    let line = tr(
                        lang,
                        "Once a game is taken out of a sandbox that shows all of them, games installed later are added there by hand.",
                        &[],
                    );
                    let text = Text::caption(line).color(color::SECONDARY);
                    f.text(Rect::new(SIDE, at, width, line_h), &text);
                }
            }
            let rect = Rect::new(SIDE, y + extra(i), width, ROW_H);
            self.view_one_row(one, row, rect, i == focus, f);
            y += height(i) + S8;
            drawn = i;
        }
        let x = SIDE + width / 2.0;
        if drawn < last {
            more(f, x, y + S4, 1.0);
        }
    }

    fn view_one_row(&self, one: &OneGame, row: &OneRow, rect: Rect, focused: bool, f: &mut Frame) {
        f.card(rect, Some(one.id(row)), focused);
        let inner = rect.inset_x(S24);
        let (label, end) = self.one_row(one, row);
        let ink = match row {
            OneRow::Remove => color::DANGER,
            _ => color::TEXT,
        };
        let mut parts = vec![Part::Flex(
            Text::new(label).size(BODY).semibold().color(ink),
        )];
        if let End::Word(word) = &end {
            parts.push(Part::Gap(S16));
            parts.push(Part::Text(Text::caption(&**word).color(color::SECONDARY)));
        }
        f.inline(inner, Align::Left, parts);
        if let End::Checked(on) = end {
            let y = rect.y + (rect.h - BOX) / 2.0;
            check_box(f, Rect::new(inner.x + inner.w - BOX, y, BOX, BOX), on);
        }
    }
}

/// The font has no tick: two strokes make it.
fn check_box(f: &mut Frame, rect: Rect, on: bool) {
    let radius = BUTTON_RADIUS / 2.0;
    if on {
        f.round_rect(rect, radius, color::ACCENT);
        let at = |x: f32, y: f32| (rect.x + x, rect.y + y);
        stroke(f, at(5.5, 11.0), at(9.5, 15.0));
        stroke(f, at(9.5, 15.0), at(16.5, 7.5));
    } else {
        f.round_rect(rect, radius, color::SECONDARY);
        f.round_rect(rect.inset(STROKE), radius - STROKE, color::SURFACE);
    }
}

fn stroke(f: &mut Frame, from: (f32, f32), to: (f32, f32)) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let half = STROKE / 2.0 / dx.hypot(dy);
    // Along the stroke, so that two of them meet, and across it.
    let (along, across) = ((dx * half, dy * half), (-dy * half, dx * half));
    let corner = |p: (f32, f32), end: f32, side: f32| {
        (
            p.0 + along.0 * end + across.0 * side,
            p.1 + along.1 * end + across.1 * side,
        )
    };
    let (a, b) = (corner(from, -1.0, 1.0), corner(from, -1.0, -1.0));
    let (c, d) = (corner(to, 1.0, -1.0), corner(to, 1.0, 1.0));
    f.triangle([a, b, c], color::WHITE);
    f.triangle([a, c, d], color::WHITE);
}
