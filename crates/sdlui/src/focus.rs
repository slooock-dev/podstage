//! Where the focus is and where it goes. A screen owns these; a move at an
//! edge answers `false` and the screen takes the focus elsewhere.

use std::cell::Cell;

/// A direction of [`Action::Move`](crate::Action).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// A rectangle in logical units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// Smaller by `by` on every side.
    pub fn inset(&self, by: f32) -> Rect {
        Rect::new(
            self.x + by,
            self.y + by,
            (self.w - 2.0 * by).max(0.0),
            (self.h - 2.0 * by).max(0.0),
        )
    }

    /// Smaller by `by` on the left and on the right.
    pub fn inset_x(&self, by: f32) -> Rect {
        Rect::new(self.x + by, self.y, (self.w - 2.0 * by).max(0.0), self.h)
    }

    /// Grown by `k` around its centre.
    pub fn scaled(&self, k: f32) -> Rect {
        let (w, h) = (self.w * k, self.h * k);
        Rect::new(
            self.x - (w - self.w) / 2.0,
            self.y - (h - self.h) / 2.0,
            w,
            h,
        )
    }
}

/// Rows of `height` that fit into `area` with `gap` between them, at least one.
fn rows_in(area: f32, height: f32, gap: f32) -> usize {
    (((area + gap) / (height + gap)) as usize).max(1)
}

/// Focus over `len` items in rows of `columns`.
#[derive(Debug, Clone)]
pub struct Grid {
    len: usize,
    columns: usize,
    focus: usize,
    /// The first row drawn last. It moves only when the focus leaves the
    /// visible rows: a pointer on an item would else scroll it away under
    /// itself.
    top: Cell<usize>,
    /// The focus is elsewhere on the screen: no item shows it.
    hidden: bool,
}

impl Grid {
    pub fn new(len: usize, columns: usize) -> Grid {
        Grid {
            len,
            columns: columns.max(1),
            focus: 0,
            top: Cell::new(0),
            hidden: false,
        }
    }

    /// A copy whose items show no focus; it scrolls as this one.
    pub fn unfocused(&self) -> Grid {
        Grid {
            hidden: true,
            ..self.clone()
        }
    }

    /// An item shows the focus.
    pub fn shows_focus(&self) -> bool {
        !self.hidden
    }

    /// Takes over where `drawn`, a copy of this grid, scrolled to. Without it
    /// the next picture of this grid can move under a resting pointer.
    pub fn keep_scroll(&self, drawn: &Grid) {
        self.top.set(drawn.top.get());
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn set_focus(&mut self, at: usize) {
        self.focus = at.min(self.len.saturating_sub(1));
    }

    pub fn set_len(&mut self, len: usize) {
        self.len = len;
        self.set_focus(self.focus);
    }

    /// No wrap; down into a short last row lands on its last item.
    pub fn go(&mut self, dir: Dir) -> bool {
        let (at, cols) = (self.focus, self.columns);
        let to = match dir {
            Dir::Left if at % cols > 0 => at - 1,
            Dir::Right if at % cols + 1 < cols && at + 1 < self.len => at + 1,
            Dir::Up if at >= cols => at - cols,
            Dir::Down if self.len > 0 && at / cols < (self.len - 1) / cols => {
                (at + cols).min(self.len - 1)
            }
            _ => return false,
        };
        self.focus = to;
        true
    }

    /// `(index, cell)` of the items visible in `area`, the focus among them.
    pub fn cells(&self, area: Rect, height: f32, gap: f32) -> Vec<(usize, Rect)> {
        let cols = self.columns;
        let width = (area.w - gap * (cols - 1) as f32) / cols as f32;
        let visible = rows_in(area.h, height, gap);
        let row = self.focus / cols;
        let top = self
            .top
            .get()
            .min(row)
            .max((row + 1).saturating_sub(visible))
            .min(self.len.div_ceil(cols).saturating_sub(visible));
        self.top.set(top);
        let first = top * cols;
        (first..self.len.min(first + visible * cols))
            .map(|i| {
                let (row, col) = ((i - first) / cols, i % cols);
                let x = area.x + col as f32 * (width + gap);
                let y = area.y + row as f32 * (height + gap);
                (i, Rect::new(x, y, width, height))
            })
            .collect()
    }
}

/// Focus over `len` items below each other.
#[derive(Debug, Clone)]
pub struct List(Grid);

impl Default for List {
    fn default() -> List {
        List::new(0)
    }
}

impl List {
    pub fn new(len: usize) -> List {
        List(Grid::new(len, 1))
    }

    pub fn len(&self) -> usize {
        self.0.len
    }

    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    pub fn focus(&self) -> usize {
        self.0.focus
    }

    pub fn set_focus(&mut self, at: usize) {
        self.0.set_focus(at);
    }

    pub fn set_len(&mut self, len: usize) {
        self.0.set_len(len);
    }

    pub fn go(&mut self, dir: Dir) -> bool {
        self.0.go(dir)
    }

    pub fn cells(&self, area: Rect, height: f32, gap: f32) -> Vec<(usize, Rect)> {
        self.0.cells(area, height, gap)
    }
}

/// The rows of the pairing code keyboard: the alphabet of the host's codes.
pub const CODE_ROWS: [&str; 3] = ["ABCDEFGHJKMN", "PQRSTUVWXYZ", "23456789"];

/// Focus over an on-screen keyboard of rows of characters.
#[derive(Debug, Clone)]
pub struct Picker {
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
    /// The focus is elsewhere on the screen: no key shows it.
    hidden: bool,
}

impl Picker {
    pub fn new<S: AsRef<str>>(rows: impl IntoIterator<Item = S>) -> Picker {
        let rows = rows
            .into_iter()
            .map(|r| r.as_ref().chars().collect::<Vec<_>>())
            .filter(|r| !r.is_empty())
            .collect();
        Picker {
            rows,
            row: 0,
            col: 0,
            hidden: false,
        }
    }

    /// A copy whose keys show no focus.
    pub fn unfocused(&self) -> Picker {
        Picker {
            hidden: true,
            ..self.clone()
        }
    }

    /// A key shows the focus.
    pub fn shows_focus(&self) -> bool {
        !self.hidden
    }

    pub fn rows(&self) -> &[Vec<char>] {
        &self.rows
    }

    pub fn selected(&self) -> Option<char> {
        self.rows.get(self.row)?.get(self.col).copied()
    }

    /// The focus as the index over all keys, row after row.
    pub fn focus(&self) -> usize {
        self.rows.iter().take(self.row).map(Vec::len).sum::<usize>() + self.col
    }

    pub fn set_focus(&mut self, mut at: usize) {
        for (row, keys) in self.rows.iter().enumerate() {
            if at < keys.len() {
                (self.row, self.col) = (row, at);
                return;
            }
            at -= keys.len();
        }
    }

    /// No wrap; a shorter row clamps the column.
    pub fn go(&mut self, dir: Dir) -> bool {
        let (mut row, mut col) = (self.row, self.col);
        match dir {
            Dir::Left if col > 0 => col -= 1,
            Dir::Right if col + 1 < self.rows.get(row).map_or(0, Vec::len) => col += 1,
            Dir::Up if row > 0 => row -= 1,
            Dir::Down if row + 1 < self.rows.len() => row += 1,
            _ => return false,
        }
        (self.row, self.col) = (row, col.min(self.rows[row].len() - 1));
        true
    }
}
