//! One line of text with an on-screen keyboard: the pad moves over the keys
//! and A types one, a keyboard types directly and its Return confirms.
//! Below the keys: Delete, OK, Cancel.

use podstage_sdlui::theme::{GAP, ROW, S16, S24, SIDE, TOP};
use podstage_sdlui::widgets::{Button, Text, TextField, color};
use podstage_sdlui::{Action, Bind, Dir, Frame, Hints, Id, Picker, Rect, line_height, tr};

/// Ids of the buttons below the keys.
const BAR: Id = 1000;
const BAR_LEN: usize = 3;
/// Width of a button below the keys.
const BAR_W: f32 = 220.0;

pub enum Typed {
    Pending,
    Done(String),
    Cancelled,
}

pub struct Field {
    title: String,
    /// Shown faint in the empty field: what to put in.
    placeholder: String,
    value: podstage_sdlui::Entry,
    picker: Picker,
    keys: String,
    /// The focus is on the buttons below the keys.
    bar: Option<usize>,
    upper: bool,
    /// Cuts a pasted URL down to `host[:port]`.
    address: bool,
    pub error: String,
}

/// `host[:port]` of a pasted address or URL: left in, the scheme and path
/// glue into a wrong host once the other characters are dropped.
pub fn address_from_paste(text: &str) -> &str {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(_, rest)| rest);
    text.split(['/', '?', '#']).next().unwrap_or(text)
}

impl Field {
    pub fn new(title: String, rows: &[&str], max: usize, value: &str) -> Field {
        let upper = rows
            .iter()
            .any(|r| r.contains(|c: char| c.is_ascii_uppercase()));
        let mut field = Field {
            title,
            placeholder: String::new(),
            value: podstage_sdlui::Entry::new(max),
            picker: Picker::new(rows.iter().copied()),
            keys: rows.concat(),
            bar: None,
            upper,
            address: false,
            error: String::new(),
        };
        field.push(value);
        field
    }

    pub fn placeholder(mut self, text: String) -> Field {
        self.placeholder = text;
        self
    }

    pub fn address(mut self) -> Field {
        self.address = true;
        self
    }

    pub fn value(&self) -> &str {
        self.value.value()
    }

    /// Appends the characters the keys offer; true when `text` holds a
    /// Return.
    fn push(&mut self, text: &str) -> bool {
        let pasted = text.chars().count() > 1;
        let text = if self.address && pasted {
            address_from_paste(text)
        } else {
            text
        };
        let mut submit = false;
        for c in text.chars() {
            match c {
                '\n' => submit = true,
                '\u{8}' => {
                    self.value.apply("\u{8}");
                }
                c => {
                    let c = if self.upper {
                        c.to_ascii_uppercase()
                    } else {
                        c.to_ascii_lowercase()
                    };
                    if self.keys.contains(c) {
                        self.value.apply(c.encode_utf8(&mut [0; 4]));
                    }
                }
            }
        }
        submit
    }

    pub fn on(&mut self, a: &Action) -> Typed {
        self.error.clear();
        match a {
            Action::Text(t) if self.push(t) => return Typed::Done(self.value().to_owned()),
            Action::Back => return Typed::Cancelled,
            Action::Confirm => match self.bar {
                None => {
                    if let Some(c) = self.picker.selected() {
                        self.value.apply(c.encode_utf8(&mut [0; 4]));
                    }
                }
                Some(0) => {
                    self.value.apply("\u{8}");
                }
                Some(1) => return Typed::Done(self.value().to_owned()),
                Some(_) => return Typed::Cancelled,
            },
            Action::Move(d) => match (self.bar, d) {
                (None, Dir::Down) => {
                    if !self.picker.go(Dir::Down) {
                        self.bar = Some(0);
                    }
                }
                (None, _) => {
                    self.picker.go(*d);
                }
                (Some(_), Dir::Up) => self.bar = None,
                (Some(i), Dir::Left) => self.bar = Some(i.saturating_sub(1)),
                (Some(i), Dir::Right) => self.bar = Some((i + 1).min(BAR_LEN - 1)),
                (Some(_), Dir::Down) => {}
            },
            _ => {}
        }
        Typed::Pending
    }

    pub fn point(&mut self, id: Id) {
        if id >= BAR {
            self.bar = Some((id - BAR).min(BAR_LEN - 1));
        } else {
            self.bar = None;
            self.picker.set_focus(id);
        }
    }

    fn bar_labels(lang: &str) -> [String; BAR_LEN] {
        [
            tr(lang, "Delete", &[]),
            tr(lang, "OK", &[]),
            tr(lang, "Cancel", &[]),
        ]
    }

    /// A focused key types; a focused button below does what it says.
    /// Return arrives as typed text and submits wherever the focus is: the
    /// keyboard's hint says OK.
    pub fn hints(&self, lang: &str, h: Hints) -> Hints {
        let confirm = match self.bar {
            Some(i) => Field::bar_labels(lang)[i].clone(),
            None => tr(lang, "Type", &[]),
        };
        h.on(Bind::Confirm, confirm)
            .keys(Bind::Confirm, tr(lang, "OK", &[]))
            .on(Bind::Back, tr(lang, "Cancel", &[]))
    }

    /// The title, the field with the caret, the keys and the buttons
    /// below them, across the page: the keys want the width.
    pub fn view(&self, lang: &str, f: &mut Frame) {
        let title = Text::display(&*self.title);
        let width = f.width() - 2.0 * SIDE;
        f.text(Rect::new(SIDE, TOP, width, line_height(title.size)), &title);
        let mut y = TOP + line_height(title.size) + S16;
        let field = TextField::new("", self.value())
            .placeholder(&*self.placeholder)
            .caret();
        y += f.text_field(Rect::new(SIDE, y, width, 0.0), None, &field) + S16;
        if !self.error.is_empty() {
            y += f.notice(SIDE, y, width, &self.error, color::DANGER) + S16;
        }
        let rows = self.picker.rows().len() as f32;
        let area = Rect::new(SIDE, y, width, rows * (ROW + GAP));
        // The keys show their focus only while they have it.
        let picker = if self.bar.is_some() {
            self.picker.unfocused()
        } else {
            self.picker.clone()
        };
        f.picker(area, 0, &picker);
        let y = y + rows * (ROW + GAP) + S24 - GAP;
        for (i, label) in Field::bar_labels(lang).into_iter().enumerate() {
            let rect = Rect::new(SIDE + i as f32 * (BAR_W + GAP), y, BAR_W, ROW);
            let button = Button::new(label).focused(self.bar == Some(i));
            // OK takes the value: the primary.
            let button = if i == 1 { button.primary() } else { button };
            f.button(rect, BAR + i, &button);
        }
    }
}
