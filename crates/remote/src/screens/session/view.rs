//! How the session screen looks: the preview large on the left, the name,
//! its pill, the figures and the actions on the right, End session on a
//! hold below them.

use podstage_proto::Sid;
use podstage_proto::api::Surface;
use podstage_sdlui::chrome::{clipped, wrapped_height};
use podstage_sdlui::theme::{BODY, CAPTION, RADIUS, ROW, S8, S12, S16, S24, S32, SIDE, TOP};
use podstage_sdlui::widgets::{Button, Text, color};
use podstage_sdlui::{Bind, Frame, Hints, Rect, line_height, tr};

use super::{Do, Row};
use crate::screens::{App, SECONDARY_H, Session, bottom};

/// The preview's share of the width between the side margins.
const PREVIEW_SHARE: f32 = 0.54;

impl App {
    pub(crate) fn label(&self, sid: &Sid, row: &Row) -> String {
        let lang = self.lang();
        match row {
            Row::Back => tr(lang, "Back", &[]),
            Row::Surface => {
                let current = self
                    .entry_of(sid)
                    .and_then(|e| e.surface)
                    .or_else(|| self.sandbox(sid).map(|s| s.surface));
                let name = match current {
                    Some(Surface::Podstage) => "podstage".to_owned(),
                    _ => "Big Picture".to_owned(),
                };
                tr(lang, "Surface: {name}", &[("name", &name)])
            }
            Row::Beside(sends) => super::beside::label(lang, *sends),
            Row::Main(Do::Start) => tr(lang, "Start", &[]),
            Row::Main(Do::Connect) => {
                if self.host().local.get(sid).is_some_and(|l| l.returned) {
                    tr(lang, "Continue playing", &[])
                } else {
                    tr(lang, "Connect", &[])
                }
            }
            Row::Main(Do::Retry) => tr(lang, "Try again", &[]),
            Row::Main(Do::CheckAgain) => tr(lang, "Check again", &[]),
            Row::Main(Do::Login) => tr(lang, "Steam login", &[]),
            Row::Main(Do::Cancel) => tr(lang, "Cancel", &[]),
            Row::Main(Do::ViewOther(other)) => tr(lang, "View {name}", &[("name", other.as_str())]),
        }
    }

    pub(crate) fn session_hints(&self, page: &Session, h: Hints) -> Hints {
        let lang = self.lang();
        let sid = &page.sandbox;
        let rows = self.rows(sid);
        let focused = &rows[page.focus.min(rows.len() - 1)];
        let h = h
            .on(Bind::Confirm, self.label(sid, focused))
            .on(Bind::Back, tr(lang, "Back", &[]));
        if self.stoppable(sid) {
            h.on(Bind::Hold, tr(lang, "End session", &[]))
        } else {
            h
        }
    }

    pub(crate) fn view_session(&self, page: &Session, f: &mut Frame) {
        let lang = self.lang();
        let sid = &page.sandbox;
        let inner = f.width() - 2.0 * SIDE;
        let preview_w = (inner * PREVIEW_SHARE).round();
        let preview = Rect::new(SIDE, TOP, preview_w, (preview_w * 9.0 / 16.0).round());
        match self.session_preview(page) {
            Some(image) => f.image_round(preview, RADIUS, image),
            None => f.placeholder(preview, RADIUS, sid.as_str()),
        }
        let x = preview.x + preview.w + S32;
        let width = f.width() - SIDE - x;
        let title = Text::title(sid.as_str());
        let mut y = TOP;
        f.text(Rect::new(x, y, width, line_height(title.size)), &title);
        y += line_height(title.size) + S8;
        if self.several() {
            // Another PC may have a sandbox of this name.
            let name = clipped(&self.pc_name(self.host()), CAPTION, width);
            let row = Rect::new(x, y, width, line_height(CAPTION));
            f.text(row, &Text::caption(name));
            y += row.h + S8;
        }
        let pill = self
            .sandbox(sid)
            .and_then(|sandbox| self.tile_pill(self.host(), sandbox).0);
        if let Some(pill) = pill {
            f.pill(Rect::new(x, y, width, 28.0), &pill);
            y += 28.0 + S16;
        }
        let rows = self.rows(sid);
        let stoppable = self.stoppable(sid);
        // The main action is the primary; without one every row is
        // secondary.
        let height = |row: &Row| match row {
            Row::Main(_) => ROW,
            _ => SECONDARY_H,
        };
        let stack: f32 = rows.iter().map(|r| height(r) + S12).sum::<f32>() - S12;
        let hold = if stoppable { S24 + ROW } else { 0.0 };
        let floor = bottom(f) - stack - hold - S16;
        // The figures and the hints of the other side are captions.
        let lines: Vec<(Text, f32)> = self
            .session_lines(sid)
            .into_iter()
            .map(|(text, ink)| {
                let size = if ink == color::TEXT { BODY } else { CAPTION };
                let h = wrapped_height(&text, size, width);
                (Text::new(text).size(size).color(ink).wrapped(), h)
            })
            .collect();
        let heights: Vec<f32> = lines.iter().map(|(_, h)| h + S8).collect();
        let shown = fit(&heights, floor - y, line_height(CAPTION));
        for (text, h) in &lines[..shown] {
            f.text(Rect::new(x, y, width, *h), text);
            y += h + S8;
        }
        if shown < lines.len() {
            y += f.cut_mark(x, y);
        }
        let focus = page.focus.min(rows.len() - 1);
        let mut at = y + S16;
        for (i, row) in rows.iter().enumerate() {
            let button = Button::new(self.label(sid, row))
                .focused(i == focus)
                .enabled(self.row_enabled(sid, row));
            let button = match row {
                Row::Main(_) => button.primary(),
                _ => button,
            };
            let h = height(row);
            f.button(Rect::new(x, at, width, h), i, &button);
            at += h + S12;
        }
        if stoppable {
            let rect = Rect::new(x, bottom(f) - ROW, width, ROW);
            f.hold_button(rect, &tr(lang, "End session", &[]));
        }
    }
}

/// How many of the lines `heights` high fit in `room`, `cue` left for the
/// mark of a cut when not all do.
fn fit(heights: &[f32], room: f32, cue: f32) -> usize {
    if heights.iter().sum::<f32>() <= room {
        return heights.len();
    }
    let mut used = cue;
    heights
        .iter()
        .take_while(|h| {
            used += **h;
            used <= room
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn test_lines_that_do_not_fit_leave_room_for_their_cue() {
        // All fit: no cue needed.
        assert_eq!(fit(&[30.0, 30.0], 60.0, 20.0), 2);
        // Not all fit: as many as fit beside the cue.
        assert_eq!(fit(&[30.0, 30.0, 30.0], 70.0, 20.0), 1);
        // Not even one beside the cue: the cue alone says what is missing.
        assert_eq!(fit(&[90.0, 30.0], 50.0, 20.0), 0);
    }
}
