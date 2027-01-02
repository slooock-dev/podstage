//! How the start page of several hosts looks: under each PC's name its line
//! and its rows of tiles, scrolled as one page.

use std::ops::Range;

use podstage_sdlui::chrome::{clipped, wrapped_height};
use podstage_sdlui::theme::{BODY, CAPTION, S8, S12, S16};
use podstage_sdlui::tile::LABEL_H;
use podstage_sdlui::widgets::{Align, Part, Text, color};
use podstage_sdlui::{Frame, Grid, Rect, Tile, line_height};

use super::{COLUMNS, Tiles};
use crate::screens::App;
use crate::screens::layout::scroll;

/// A row of tiles with what scrolls along with it: the PCs named above it,
/// those without tiles included, and in the last one those below it. Only a
/// tile takes the focus, so every name is reached with the row it is in.
#[derive(Debug, PartialEq)]
struct Block {
    above: Vec<usize>,
    tiles: Range<usize>,
    below: Vec<usize>,
}

/// The blocks of the groups, `tiles` their tiles.
fn blocks(tiles: &[Range<usize>]) -> Vec<Block> {
    let mut all: Vec<Block> = Vec::new();
    let mut above = Vec::new();
    for (group, own) in tiles.iter().enumerate() {
        above.push(group);
        for first in own.clone().step_by(COLUMNS) {
            all.push(Block {
                above: std::mem::take(&mut above),
                tiles: first..(first + COLUMNS).min(own.end),
                below: Vec::new(),
            });
        }
    }
    match all.last_mut() {
        Some(last) => last.below = above,
        None => all.push(Block {
            above,
            tiles: 0..0,
            below: Vec::new(),
        }),
    }
    all
}

/// A PC's name, its line and how high both are.
struct Head {
    name: String,
    link: podstage_sdlui::Link,
    line: Option<(Text, f32)>,
    height: f32,
}

impl App {
    fn heads(&self, page: &Tiles, width: f32) -> Vec<Head> {
        let head = |key| {
            let pc = self.pc(key)?;
            let line = self.pc_line(pc).map(|(text, ink)| {
                let h = wrapped_height(&text, CAPTION, width);
                (Text::caption(text).color(ink).wrapped(), h)
            });
            Some(Head {
                name: self.pc_name(pc),
                link: self.pc_link(pc),
                height: line_height(BODY) + S12 + line.as_ref().map_or(0.0, |(_, h)| h + S8),
                line,
            })
        };
        page.groups
            .iter()
            .filter_map(|(key, _)| head(*key))
            .collect()
    }

    pub(super) fn view_groups(&self, page: &Tiles, area: Rect, f: &mut Frame) {
        let heads = self.heads(page, area.w);
        let tiles: Vec<Range<usize>> = page.groups.iter().map(|(_, t)| t.clone()).collect();
        let mut blocks = blocks(&tiles);
        let cols = COLUMNS as f32;
        let row_h = (area.w - S16 * (cols - 1.0)) / cols * 9.0 / 16.0 + LABEL_H;
        let head_h = |all: &[usize]| all.iter().map(|g| heads[*g].height).sum::<f32>();
        let height = |b: &Block| {
            let row = if b.tiles.is_empty() { 0.0 } else { row_h };
            head_h(&b.above) + row + head_h(&b.below) + S12 * b.below.len() as f32
        };
        // Names past the room give way to the tiles they are with.
        for block in &mut blocks {
            while height(block) > area.h && block.above.len() + block.below.len() > 1 {
                if block.below.pop().is_none() {
                    block.above.remove(0);
                }
            }
        }
        let focus = blocks
            .iter()
            .position(|b| b.tiles.contains(&page.grid.focus()))
            .unwrap_or(0);
        let first = scroll(page.top.get(), focus, blocks.len(), area.h, |i| {
            height(&blocks[i])
        });
        page.top.set(first);
        let mut y = area.y;
        for (i, block) in blocks.iter().enumerate().skip(first) {
            if i > first && y + height(block) > area.y + area.h {
                let (x, y) = (area.x + area.w / 2.0, y + S8 / 2.0);
                let points = [(x - 9.0, y - 4.0), (x + 9.0, y - 4.0), (x, y + 6.0)];
                f.triangle(points, color::SECONDARY);
                break;
            }
            for group in &block.above {
                y = view_head(&heads[*group], area, y, f);
            }
            if !block.tiles.is_empty() {
                self.view_row(page, &block.tiles, Rect::new(area.x, y, area.w, row_h), f);
                y += row_h;
            }
            for group in &block.below {
                y = view_head(&heads[*group], area, y + S12, f);
            }
            y += S12;
        }
    }

    /// One row of tiles; none shows the focus while the header has it.
    fn view_row(&self, page: &Tiles, row: &Range<usize>, area: Rect, f: &mut Frame) {
        let place = &page.places[row.start];
        let Some(pc) = self.pc(place.host) else {
            return;
        };
        let own = &page.places[row.clone()];
        let tiles: Vec<Tile> = own.iter().map(|p| self.tile(pc, p)).collect();
        let mut grid = Grid::new(own.len(), COLUMNS);
        let focus = page.grid.focus();
        if row.contains(&focus) && page.head().is_none() {
            grid.set_focus(focus - row.start);
        } else {
            grid = grid.unfocused();
        }
        f.grid(area, &page.ids(row.clone()), &grid, &tiles);
    }
}

/// A PC's name with its dot, its line below; returns where the next starts.
fn view_head(head: &Head, area: Rect, y: f32, f: &mut Frame) -> f32 {
    let row = Rect::new(area.x, y, area.w, line_height(BODY));
    let name = clipped(&head.name, BODY, area.w - 18.0);
    let parts = vec![
        Part::Dot(head.link.color().into(), 10.0),
        Part::Gap(S8),
        Part::Text(Text::new(name).semibold()),
    ];
    f.inline(row, Align::Left, parts);
    if let Some((line, h)) = &head.line {
        f.text(Rect::new(area.x, y + row.h, area.w, *h), line);
    }
    y + head.height
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_pc_without_tiles_scrolls_with_a_row_of_another() {
        podstage_testkit::covers!("F-CLT-04");
        let block = |above: &[usize], tiles, below: &[usize]| Block {
            above: above.to_vec(),
            tiles,
            below: below.to_vec(),
        };
        // Six tiles, none, one, none.
        assert_eq!(
            blocks(&[0..6, 6..6, 6..7, 7..7]),
            [
                block(&[0], 0..4, &[]),
                block(&[], 4..6, &[]),
                block(&[1, 2], 6..7, &[3]),
            ]
        );
        assert_eq!(blocks(&[0..0, 0..0]), [block(&[0, 1], 0..0, &[])]);
    }
}
