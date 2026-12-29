//! A text field: its caption above a value well, a faint placeholder while
//! it is empty, the caret while it takes typing.

use super::{Align, Frame, Id, Part, Target, Text, controls::secondary_fill};
use crate::chrome::clipped;
use crate::focus::Rect;
use crate::paint::line_height;
use crate::theme::color;
use crate::theme::{BODY, BUTTON_RADIUS, CAPTION, S4, S8, S16};

/// The height of a field's well.
const WELL_H: f32 = 56.0;

/// A labelled field; the label may be empty where the page's title names
/// it.
#[derive(Debug, Clone, Default)]
pub struct TextField {
    pub label: String,
    pub value: String,
    /// Shown faint while the value is empty: what to put in.
    pub placeholder: String,
    pub focused: bool,
    /// The caret at the value's end: the field takes typing now.
    pub caret: bool,
}

impl TextField {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> TextField {
        TextField {
            label: label.into(),
            value: value.into(),
            ..TextField::default()
        }
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> TextField {
        self.placeholder = text.into();
        self
    }

    pub fn focused(mut self, focused: bool) -> TextField {
        self.focused = focused;
        self
    }

    pub fn caret(mut self) -> TextField {
        self.caret = true;
        self
    }

    /// The height the field takes: its label and its well.
    pub fn height(&self) -> f32 {
        let label = if self.label.is_empty() {
            0.0
        } else {
            line_height(CAPTION) + S8
        };
        label + WELL_H
    }
}

impl Frame {
    /// `field` from the top of `rect` across its width; the well takes the
    /// focus as `id`. Returns the height it took.
    pub fn text_field(&mut self, rect: Rect, id: Option<Id>, field: &TextField) -> f32 {
        let mut y = rect.y;
        if !field.label.is_empty() {
            let label = Rect::new(rect.x, y, rect.w, line_height(CAPTION));
            self.text(label, &Text::caption(&*field.label));
            y += line_height(CAPTION) + S8;
        }
        let well = Rect::new(rect.x, y, rect.w, WELL_H);
        let fill = if field.focused {
            secondary_fill(true)
        } else {
            color::SURFACE
        };
        self.round_rect(well, BUTTON_RADIUS, fill);
        self.ring(well, BUTTON_RADIUS, -1.0, 1.0, color::STROKE);
        if field.focused
            && let Some(id) = id
        {
            let t = self.focus(id);
            self.focus_ring(well, BUTTON_RADIUS, t);
        }
        let inner = well.inset_x(S16);
        let mut parts = Vec::new();
        if field.caret {
            // The end of a long value: the caret's side is what changes.
            if !field.value.is_empty() {
                let tail = tail_clipped(&field.value, BODY, inner.w - S16);
                parts.push(Part::Text(Text::new(tail).color(color::TEXT)));
                parts.push(Part::Gap(2.0));
            }
            parts.push(Part::Text(Text::new("|").color(color::ACCENT)));
            if field.value.is_empty() && !field.placeholder.is_empty() {
                parts.push(Part::Gap(S4));
                parts.push(Part::Flex(
                    Text::new(&*field.placeholder).color(color::FAINT),
                ));
            }
        } else if field.value.is_empty() {
            parts.push(Part::Flex(
                Text::new(&*field.placeholder).color(color::FAINT),
            ));
        } else {
            parts.push(Part::Flex(Text::new(&*field.value).color(color::TEXT)));
        }
        self.inline(inner, Align::Left, parts);
        if let Some(id) = id {
            self.targets.push((well, Target::Focus(id)));
        }
        y + WELL_H - rect.y
    }
}

/// The end of `text` that the estimate puts on one line of `width`, an
/// ellipsis before it when cut.
fn tail_clipped(text: &str, size: f32, width: f32) -> String {
    let head = clipped(text, size, width);
    if head == text {
        return head;
    }
    let keep = head.chars().count().saturating_sub(1);
    let skip = text.chars().count() - keep;
    let mut cut = String::from('\u{2026}');
    cut.extend(text.chars().skip(skip));
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_long_value_shows_its_end() {
        assert_eq!(tail_clipped("short", BODY, 400.0), "short");
        let long = format!("{}end", "x".repeat(80));
        let cut = tail_clipped(&long, BODY, 400.0);
        assert!(cut.starts_with('\u{2026}') && cut.ends_with("end"), "{cut}");
        assert_eq!(
            cut.chars().count(),
            clipped(&long, BODY, 400.0).chars().count()
        );
    }
}
