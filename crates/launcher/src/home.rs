//! The home screen: the focused game's hero, "Recently played" (hidden when
//! empty) and "All games (n)". The hint bar below is the launcher's.

use std::cell::Cell;

use podstage_proto::GameId;
use podstage_sdlui::theme::{BODY, BUTTON_RADIUS, CAPTION, RADIUS, S8, S12, S16, SIDE, TITLE, TOP};
use podstage_sdlui::widgets::{Align, Frame, Image, Part, Text, color};
use podstage_sdlui::{Art, Dir, Rect, line_height, tr};

/// Tile size, 2:3 as Steam's portrait grid art.
pub const TILE: (f32, f32) = (120.0, 180.0);
const HERO: f32 = 190.0;
const CAPTION_PAD: f32 = 8.0;
/// The space between two tiles of a row.
const TILE_GAP: f32 = S16;

/// What a tile's corner and the hero's status say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    #[default]
    None,
    Running,
    Elsewhere,
    Conflict,
    /// Not startable: dimmed, still focusable.
    Off,
}

pub struct Tile {
    pub name: String,
    pub image: Option<Image>,
    pub mark: Mark,
}

/// The two rows and where the focus is in them.
#[derive(Debug, Clone, Default)]
pub struct Rows {
    recent: Vec<GameId>,
    all: Vec<GameId>,
    /// Every game ever listed. A tile's pointer id is its game's place here,
    /// so a list that changes under a press never turns it into another
    /// game's.
    seen: Vec<GameId>,
    row: usize,
    col: [usize; 2],
    /// The first column of each row drawn last. It moves only when the focus
    /// leaves the tiles shown: the row would else scroll away under a resting
    /// pointer, and a click start the game that moved there.
    first: [Cell<usize>; 2],
}

impl Rows {
    fn ids(&self, row: usize) -> &[GameId] {
        if row == 0 { &self.recent } else { &self.all }
    }

    /// The row the focus is in: "All games" without a recent one.
    fn row(&self) -> usize {
        if self.recent.is_empty() { 1 } else { self.row }
    }

    /// The pointer's id of `game`'s tile in `row`.
    fn id(&self, row: usize, game: &GameId) -> usize {
        // `set` lists every game it takes, the only way into a row.
        let at = self.seen.iter().position(|g| g == game).unwrap_or_default();
        at * 2 + row
    }

    /// The first column to draw of `row` when `fit` tiles show: the one drawn
    /// last, moved as far as the focus needs.
    fn scroll(&self, row: usize, fit: usize) -> usize {
        let col = self.col[row];
        let first = self.first[row]
            .get()
            .min(col)
            .max((col + 1).saturating_sub(fit))
            .min(self.ids(row).len().saturating_sub(fit));
        self.first[row].set(first);
        first
    }

    pub fn focused(&self) -> Option<&GameId> {
        let row = self.row();
        self.ids(row).get(self.col[row])
    }

    /// New rows, the focus on the game focused before, else the first tile.
    pub fn set(&mut self, recent: Vec<GameId>, all: Vec<GameId>) {
        let before = self.focused().cloned();
        let row = self.row();
        self.recent = recent;
        self.all = all;
        for game in self.recent.iter().chain(&self.all) {
            if !self.seen.contains(game) {
                self.seen.push(game.clone());
            }
        }
        self.row = 0;
        self.col = [0, 0];
        if let Some(id) = before {
            self.focus_in([row, 1 - row], &id);
        }
    }

    /// Focus on `id`, in "Recently played" if it is there.
    pub fn focus_game(&mut self, id: &GameId) {
        self.focus_in([0, 1], id);
    }

    /// Focus on `id` in the first of `rows` that lists it; false when none
    /// does.
    fn focus_in(&mut self, rows: [usize; 2], id: &GameId) -> bool {
        let at = |r: usize| Some((r, self.ids(r).iter().position(|g| g == id)?));
        let Some((row, col)) = rows.into_iter().find_map(at) else {
            return false;
        };
        self.row = row;
        self.col[row] = col;
        true
    }

    /// Focus on the tile of pointer id `id`, in the other row if its game
    /// left that one; false when the game is listed no more.
    pub fn point(&mut self, id: usize) -> bool {
        let row = id % 2;
        let game = self.seen.get(id / 2).cloned();
        game.is_some_and(|game| self.focus_in([row, 1 - row], &game))
    }

    pub fn go(&mut self, dir: Dir) -> bool {
        let row = self.row();
        let col = self.col[row];
        match dir {
            Dir::Left if col > 0 => self.col[row] -= 1,
            Dir::Right if col + 1 < self.ids(row).len() => self.col[row] += 1,
            Dir::Up if row == 1 && !self.recent.is_empty() => self.row = 0,
            Dir::Down if row == 0 && !self.all.is_empty() => self.row = 1,
            _ => return false,
        }
        true
    }
}

/// What the home screen draws.
pub struct View<'a> {
    pub lang: &'a str,
    pub sandbox: &'a str,
    pub rows: &'a Rows,
    pub tile: &'a dyn Fn(&GameId) -> Tile,
    /// The focused game's name, info line and status line.
    pub caption: Option<(String, String, (String, color::Color))>,
    pub hero: Option<Image>,
}

/// The height of a row: its title over its tiles.
fn row_height() -> f32 {
    line_height(CAPTION) + S8 + TILE.1
}

fn row(f: &mut Frame, v: &View, row: usize, title: &str, y: f32) {
    let ids = v.rows.ids(row);
    let area = f.width() - 2.0 * SIDE;
    let head = line_height(CAPTION);
    f.text(
        Rect::new(SIDE, y, area, head),
        &Text::caption(title).semibold(),
    );
    let fit = (((area + TILE_GAP) / (TILE.0 + TILE_GAP)) as usize).max(1);
    let col = v.rows.col[row];
    let first = v.rows.scroll(row, fit);
    let focused = v.rows.row() == row;
    for (i, id) in ids.iter().enumerate().skip(first).take(fit) {
        let cell = Rect::new(
            SIDE + (i - first) as f32 * (TILE.0 + TILE_GAP),
            y + head + S8,
            TILE.0,
            TILE.1,
        );
        let tile = (v.tile)(id);
        let dot = match tile.mark {
            Mark::Running => Some(color::SUCCESS),
            Mark::Elsewhere => Some(color::SECONDARY),
            Mark::Conflict => Some(color::DANGER),
            Mark::None | Mark::Off => None,
        };
        let art = Art {
            image: tile.image,
            name: tile.name,
            dimmed: tile.mark == Mark::Off,
            dot,
        };
        f.art_tile(cell, v.rows.id(row, id), focused && i == col, &art);
    }
}

/// The caption card over the foot of `hero` and its lines: name, info,
/// status. Each line is as high as its text, or the glyphs are cut.
fn hero_caption(hero: Rect) -> (Rect, [Rect; 3]) {
    let heights = [TITLE, BODY, BODY].map(line_height);
    let height = heights.iter().sum::<f32>() + 2.0 * CAPTION_PAD;
    let caption = Rect::new(
        hero.x + S12,
        hero.y + hero.h - height - S12,
        hero.w - 2.0 * S12,
        height,
    );
    let mut y = caption.y + CAPTION_PAD;
    let lines = heights.map(|h| {
        let line = Rect::new(caption.x + S16, y, caption.w - 2.0 * S16, h);
        y += h;
        line
    });
    (caption, lines)
}

pub fn draw(f: &mut Frame, v: &View) {
    let area = f.width() - 2.0 * SIDE;
    let head = line_height(TITLE);
    let mut parts = vec![Part::Text(Text::title("podstage"))];
    if !v.sandbox.is_empty() {
        parts.push(Part::Gap(S12));
        parts.push(Part::Text(Text::new(v.sandbox).color(color::SECONDARY)));
    }
    f.inline(Rect::new(SIDE, TOP, area, head), Align::Left, parts);
    let mut y = TOP + head + S12;
    if let Some((name, info, (status, ink))) = &v.caption {
        let hero = Rect::new(SIDE, y, area, HERO);
        match &v.hero {
            Some(image) => {
                f.round_rect(hero, RADIUS, color::SURFACE);
                f.image_round(hero, RADIUS, image);
            }
            None => f.placeholder(hero, RADIUS, name),
        }
        let (caption, [title, under, state]) = hero_caption(hero);
        f.round_rect(caption, BUTTON_RADIUS, color::SCRIM.alpha(0.72));
        f.text(title, &Text::title(&**name));
        f.text(under, &Text::new(&**info).color(color::SECONDARY));
        f.text(state, &Text::new(&**status).color(*ink));
        y += HERO + S16;
    }
    if !v.rows.recent.is_empty() {
        row(f, v, 0, &tr(v.lang, "Recently played", &[]), y);
        y += row_height() + S16;
    }
    if v.rows.all.is_empty() {
        f.text(
            Rect::new(SIDE, y, area, line_height(BODY)),
            &Text::new(tr(
                v.lang,
                "No games yet. Add them in podstage on the host.",
                &[],
            ))
            .color(color::SECONDARY),
        );
    } else {
        let n = v.rows.all.len().to_string();
        row(f, v, 1, &tr(v.lang, "All games ({n})", &[("n", &n)]), y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_sdlui::input::Raw;
    use podstage_sdlui::{Action, Next, Router, Screen};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The home screen over `Rows` alone.
    struct Home(Rc<RefCell<Rows>>);

    impl Screen for Home {
        fn view(&self, f: &mut Frame) {
            let tile = |_: &GameId| Tile {
                name: "example-game".to_owned(),
                image: None,
                mark: Mark::None,
            };
            let view = View {
                lang: "en",
                sandbox: "",
                rows: &self.0.borrow(),
                tile: &tile,
                caption: None,
                hero: None,
            };
            draw(f, &view);
        }

        fn on(&mut self, a: Action) -> Next {
            if let Action::Move(dir) = a {
                self.0.borrow_mut().go(dir);
            }
            Next::Redraw
        }

        fn point(&mut self, id: usize) {
            self.0.borrow_mut().point(id);
        }
    }

    #[test]
    fn test_hover_does_not_scroll_a_row() {
        podstage_testkit::covers!("F-LCH-02");
        let games = (0..20).map(|i| {
            serde_json::from_value(serde_json::json!(format!("game-{i:02}"))).expect("id")
        });
        let mut rows = Rows::default();
        rows.set(Vec::new(), games.collect());
        let rows = Rc::new(RefCell::new(rows));
        let mut router = Router::new(Box::new(Home(rows.clone())));
        router.frame(1152.0, 0);
        for _ in 0..19 {
            rows.borrow_mut().go(Dir::Right);
            router.frame(1152.0, 0);
        }
        let focused = || rows.borrow().col[1];
        // The middle of the only row's tiles.
        let y = TOP + line_height(TITLE) + S12 + line_height(CAPTION) + S8 + TILE.1 / 2.0;
        let x = SIDE + TILE.0 / 2.0;
        router.input(Raw::PointerMove { x, y }, 0);
        let under = focused();
        assert!((1..19).contains(&under), "a scrolled row: {under}");
        router.frame(1152.0, 1000);
        router.input(Raw::PointerMove { x: 1.0, y: 1.0 }, 1000);
        router.input(Raw::PointerMove { x, y }, 1000);
        assert_eq!(focused(), under, "the row moved under the pointer");
    }

    #[test]
    fn test_hero_caption_holds_a_line_per_text() {
        podstage_testkit::covers!("F-LCH-02");
        let hero = Rect::new(SIDE, 56.0, 800.0, HERO);
        let (caption, lines) = hero_caption(hero);
        let sizes = [TITLE, BODY, BODY];
        let mut y = caption.y;
        for (line, size) in lines.iter().zip(sizes) {
            assert!(line.h >= line_height(size), "{size}: {line:?}");
            assert!(line.y >= y, "lines overlap: {line:?}");
            y = line.y + line.h;
        }
        assert!(y <= caption.y + caption.h, "{caption:?}");
        assert!(caption.y >= hero.y && caption.y + caption.h <= hero.y + hero.h);
    }
}
