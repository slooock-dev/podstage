//! How the list and the page that installs look: a line for each PC whose
//! games are missing, on that page the free space, then the rows below each
//! other, each section under its name where there are several. Only the rows
//! on the screen are drawn.

use podstage_proto::api::GameSource;
use podstage_sdlui::chrome::wrapped_height;
use podstage_sdlui::theme::{BODY, CAPTION, S8, S12, S16, S24, SIDE};
use podstage_sdlui::widgets::{Progress, Text, color};
use podstage_sdlui::{Frame, Header, Rect, line_height, tr};

use super::list::{BACK, Head, INSTALL, UPDATE};
use super::orders::{done, order_text, size_text};
use super::{Game, Games, Order, Row};
use crate::screens::layout::{more, scroll_by};
use crate::screens::pc::Pc;
use crate::screens::{App, bottom};

pub(super) const ROW_H: f32 = 68.0;
/// The dot before the line of a PC, with the space after it.
const DOT: f32 = 18.0;
/// The advance of a character in em at the right of a row, high for the
/// font: what is estimated too narrow is cut.
const WORD_EM: f32 = 0.62;
/// The bar of an order and the figure after it.
const BAR_W: f32 = 260.0;
const PERCENT_W: f32 = 62.0;

/// What a row says at its right.
enum End {
    Word(String, color::Color),
    Bar(f32),
}

impl App {
    /// Why the games of `pc` are missing in the list, or may be of before.
    fn games_line(&self, pc: &Pc) -> Option<(String, color::Color)> {
        let lang = self.lang();
        if let Some(line) = self.pc_line(pc) {
            return Some(line);
        }
        let text = if !self.gives_games(pc) {
            tr(lang, "podstage there is too old for this view.", &[])
        } else if pc.shelf.misses() {
            tr(lang, "Its games could not be read.", &[])
        } else {
            return None;
        };
        Some((text, color::WARNING))
    }

    /// The free space where the installs of each managed PC go.
    fn free_line(&self) -> Option<String> {
        let lang = self.lang();
        let free = |pc: &Pc| {
            let answers = pc.steam_games();
            let free = answers.iter().find_map(|(_, a)| a.free_bytes)?;
            let text = tr(lang, "{size} free", &[("size", &size_text(free))]);
            Some(self.of_host(pc.key, text))
        };
        let giving = self.pcs.iter().filter(|pc| self.gives_games(pc));
        let all: Vec<String> = giving.filter_map(free).collect();
        (!all.is_empty()).then(|| all.join("  \u{b7}  "))
    }

    /// Where `game` comes from. What was added by hand, from a folder or
    /// from a shortcut is the user's own.
    pub(super) fn origin_word(&self, game: &Game) -> String {
        match game.origin {
            _ if game.is_steam() => "Steam".to_owned(),
            Some(GameSource::Heroic) => "Heroic".to_owned(),
            Some(GameSource::Lutris) => "Lutris".to_owned(),
            _ => tr(self.lang(), "Own", &[]),
        }
    }

    /// What a game's row says at its right.
    fn game_word(&self, game: &Game) -> Option<(String, color::Color)> {
        let lang = self.lang();
        if self.lists_steam() && self.plays(game) {
            return Some((tr(lang, "Session running", &[]), color::SUCCESS));
        }
        if game.places.is_empty() {
            return Some((tr(lang, "In no sandbox", &[]), color::SECONDARY));
        }
        let (text, on) = if !game.updating.is_empty() {
            (tr(lang, "Update running", &[]), &game.updating)
        } else if !game.waiting.is_empty() {
            (tr(lang, "Update waiting", &[]), &game.waiting)
        } else {
            return None;
        };
        let text = if on.len() < game.hosts.len() {
            format!("{}: {text}", self.names_of(on))
        } else {
            text
        };
        Some((text, color::WARNING))
    }

    /// A session of one of its PCs has the game open.
    fn plays(&self, game: &Game) -> bool {
        let pcs = game.hosts.iter().filter_map(|key| self.pc(*key));
        let mut sessions = pcs
            .filter_map(|pc| pc.state.as_ref())
            .flat_map(|s| &s.sessions);
        sessions.any(|s| {
            let open = s.game.as_ref();
            open.is_some_and(|open| match game.key.appid() {
                Some(appid) => open.appid == Some(appid),
                None => open.game.as_ref().is_some_and(|id| game.key.is_own(id)),
            })
        })
    }

    /// The line in place of the rows while there is none.
    fn no_game_line(&self, page: &Games) -> Option<String> {
        let lang = self.lang();
        let mut giving = self.pcs.iter().filter(|pc| self.gives_games(pc)).peekable();
        giving.peek()?;
        Some(if giving.any(|pc| pc.shelf.games.is_none()) {
            tr(lang, "Reading the games ...", &[])
        } else if page.from.is_some() {
            tr(lang, "There is nothing left to install.", &[])
        } else if page.offers {
            tr(lang, "No games installed yet.", &[])
        } else if self.several() {
            tr(lang, "These PCs list no games.", &[])
        } else {
            tr(lang, "This PC lists no games.", &[])
        })
    }

    /// The name of the section `row` starts.
    fn section_name(&self, page: &Games, row: &Row) -> String {
        let lang = self.lang();
        match row {
            Row::Order(_) if page.orders.iter().any(Order::runs) => tr(lang, "Running now", &[]),
            Row::Order(_) if page.orders.iter().all(Order::failed) => tr(lang, "Not done", &[]),
            Row::Order(_) => tr(lang, "Waiting", &[]),
            Row::Game(_) => tr(lang, "Installed", &[]),
            // Of a page with one section, which has no name.
            Row::Offer(_) => String::new(),
        }
    }

    pub(in crate::screens) fn view_games(&self, page: &Games, f: &mut Frame) {
        let lang = self.lang();
        let installing = page.from.is_some();
        let back = self.back_word(page);
        let install = tr(lang, "Install a game", &[]);
        let games = tr(lang, "Games", &[]);
        let count = page.updates.to_string();
        let update = tr(lang, "Update all ({n})", &[("n", &count)]);
        let on = |head| page.head() == Some(head);
        let mut y = f.header(&Header {
            title: if installing { &install } else { &games },
            to: Some((BACK, &back, on(Head::Back))),
            act: (page.updates > 0).then_some((UPDATE, &*update, on(Head::Update))),
            also: page
                .offers
                .then_some((INSTALL, &*install, on(Head::Install))),
            ..Header::default()
        });
        let width = f.width() - 2.0 * SIDE;
        // A single PC that does not answer has an overlay for that.
        let pcs = self.pcs.iter();
        let pcs = pcs.filter(|pc| self.several() || pc.shelf.misses());
        let lines: Vec<_> = pcs
            .filter_map(|pc| Some((pc, self.games_line(pc)?)))
            .collect();
        for (pc, (text, ink)) in &lines {
            let text = format!("{}: {text}", self.pc_name(pc));
            let inner = width - DOT;
            let h = wrapped_height(&text, CAPTION, inner);
            let dot = self.pc_link(pc).color();
            f.circle(SIDE + 5.0, y + line_height(CAPTION) / 2.0, 5.0, dot);
            let text = Text::caption(text).color(*ink).wrapped();
            f.text(Rect::new(SIDE + DOT, y, inner, h), &text);
            y += h + S8;
        }
        if !lines.is_empty() {
            y += S8;
        }
        let note = f.notice(SIDE, y, width, &page.note, color::DANGER);
        if note > 0.0 {
            y += note + S16;
        }
        if let Some(free) = self.free_line().filter(|_| installing) {
            let h = line_height(CAPTION);
            let text = Text::caption(free).color(color::SECONDARY);
            f.text(Rect::new(SIDE, y, width, h), &text);
            y += h + S16;
        }
        let area = Rect::new(SIDE, y, width, bottom(f) - y);
        if page.rows().next().is_none() {
            if let Some(line) = self.no_game_line(page) {
                f.text(area, &Text::new(line).color(color::SECONDARY).wrapped());
            }
            return;
        }
        self.view_list(page, area, f);
    }

    fn view_list(&self, page: &Games, area: Rect, f: &mut Frame) {
        let sections = page.sections();
        let rows: Vec<Row> = page.rows().collect();
        let line_h = line_height(CAPTION);
        let named = |i: usize| {
            let starts = sections.iter().any(|(start, _)| *start == i);
            sections.len() > 1 && starts
        };
        let above = |i: usize| match named(i) {
            true if i > 0 => S8 + line_h + S8,
            true => line_h + S8,
            false => 0.0,
        };
        let height = |i: usize| above(i) + ROW_H;
        let (top, focus) = (page.top.get(), page.focus());
        let first = scroll_by(top, focus, rows.len(), area.h, S8, height);
        page.top.set(first);
        let (mut y, mut shown) = (area.y, 0);
        for (i, row) in rows.iter().enumerate().skip(first) {
            let end = y + height(i);
            if shown > 0 && end > area.y + area.h {
                more(f, area.x + area.w / 2.0, y - S8 + S16, 1.0);
                break;
            }
            let rect = Rect::new(area.x, end - ROW_H, area.w, ROW_H);
            if named(i) {
                let name = Text::caption(self.section_name(page, row)).semibold();
                let at = Rect::new(area.x, rect.y - S8 - line_h, area.w, line_h);
                f.text(at, &name.color(color::SECONDARY));
            }
            let focused = i == focus && page.head().is_none();
            self.view_listed(page, row, rect, focused, f);
            y = end + S8;
            shown += 1;
        }
        page.shown.set(shown);
    }

    /// What `row` says under its name and at its right.
    fn row_texts(&self, page: &Games, row: &Row) -> (Text, Option<End>) {
        let lang = self.lang();
        match row {
            Row::Order(order) => {
                let (mut text, ink) = order_text(lang, order);
                // Between other games by name there is nothing it goes after.
                if page.from.is_some() && order.is_later() {
                    text = tr(lang, "after other orders", &[]);
                }
                let below = Text::caption(self.of_host(order.host, text)).color(ink);
                let end = if order.failed() {
                    None
                } else if let Some(share) = done(&order.order) {
                    Some(End::Bar(share))
                } else if order.runs() {
                    None
                } else {
                    Some(End::Word(tr(lang, "waits", &[]), color::SECONDARY))
                };
                (below, end)
            }
            Row::Game(game) => {
                let hosts = self.names_of(&game.hosts);
                let told = page.told.as_ref() == Some(&game.key) && game.places.is_empty();
                let word = self.game_word(game).filter(|_| !told);
                let below = if page.waiting.as_ref() == Some(&game.key) {
                    Text::caption(tr(lang, "Reading the games ...", &[]))
                } else if told {
                    let line = tr(
                        lang,
                        "In no sandbox on {host} yet. Add it to one there, in podstage's web UI.",
                        &[("host", &hosts)],
                    );
                    Text::caption(line).color(color::WARNING)
                } else {
                    let origin = Some(self.origin_word(game));
                    Text::caption(self.facts(origin, hosts, game.size.map(size_text)))
                };
                (below, word.map(|(text, ink)| End::Word(text, ink)))
            }
            Row::Offer(offer) => {
                let mut hosts: Vec<_> = offer.rooms.iter().map(|room| room.host).collect();
                hosts.dedup();
                let size = offer.rooms.iter().find_map(|room| room.size);
                let size = size.map_or_else(|| tr(lang, "size unknown", &[]), size_text);
                let text = self.facts(None, self.names_of(&hosts), Some(size));
                (Text::caption(text), None)
            }
        }
    }

    /// Where a row's game comes from, its PCs where there are several, and
    /// with a signed-in Steam its size.
    fn facts(&self, origin: Option<String>, hosts: String, size: Option<String>) -> String {
        let size = size.filter(|_| self.lists_steam());
        let hosts = self.several().then_some(hosts);
        let all: Vec<String> = origin.into_iter().chain(hosts).chain(size).collect();
        all.join("  \u{b7}  ")
    }

    fn view_listed(&self, page: &Games, row: &Row, rect: Rect, focused: bool, f: &mut Frame) {
        f.card(rect, page.id(row), focused);
        let inner = rect.inset_x(S24);
        let (below, end) = self.row_texts(page, row);
        let right = match &end {
            Some(End::Word(text, _)) => {
                let width = text.chars().count() as f32 * CAPTION * WORD_EM;
                width.min(inner.w / 2.0)
            }
            Some(End::Bar(_)) => BAR_W + PERCENT_W,
            None => 0.0,
        };
        let left = inner.w - if right > 0.0 { right + S12 } else { 0.0 };
        let (name_h, below_h) = (line_height(BODY), line_height(CAPTION));
        let top = rect.y + ((rect.h - name_h - below_h) / 2.0).floor();
        let name = Text::new(row.name()).semibold();
        f.text(Rect::new(inner.x, top, left, name_h), &name);
        f.text(Rect::new(inner.x, top + name_h, left, below_h), &below);
        let at = Rect::new(inner.x + inner.w - right, rect.y, right, rect.h);
        match end {
            Some(End::Word(text, ink)) => {
                f.text_mid(at, &Text::caption(text).color(ink).right());
            }
            Some(End::Bar(share)) => {
                let bar = Rect::new(at.x, rect.y + rect.h / 2.0 - 4.0, BAR_W, 8.0);
                f.progress(bar, &Progress::Done(share));
                let percent = format!("{:.0} %", (share * 100.0).floor());
                f.text_mid(at, &Text::caption(percent).color(color::SECONDARY).right());
            }
            None => {}
        }
    }
}
