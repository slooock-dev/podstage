//! Typed text and text that does not fit.

/// The value of a typed field, fed with [`Action::Text`](crate::Action) or
/// the keys of a [`Picker`](crate::Picker).
#[derive(Debug, Clone)]
pub struct Entry {
    value: String,
    max: usize,
}

impl Entry {
    /// An empty field of at most `max` characters.
    pub fn new(max: usize) -> Entry {
        Entry {
            value: String::new(),
            max,
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    /// Appends the characters, `"\u{8}"` erases one, other control characters
    /// are dropped. True when the text holds a Return.
    pub fn apply(&mut self, text: &str) -> bool {
        let mut submit = false;
        for c in text.chars() {
            match c {
                '\n' => submit = true,
                '\u{8}' => {
                    self.value.pop();
                }
                c if !c.is_control() && self.value.chars().count() < self.max => {
                    self.value.push(c);
                }
                _ => {}
            }
        }
        submit
    }
}

/// `text`, cut with an ellipsis until `fits` accepts it.
pub(crate) fn elide(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_owned();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |chars: usize| format!("{}\u{2026}", &text[..ends[chars]]);
    // The longest prefix that fits with the ellipsis.
    let (mut low, mut high) = (0, ends.len());
    while low + 1 < high {
        let mid = (low + high) / 2;
        if fits(&cut(mid)) {
            low = mid;
        } else {
            high = mid;
        }
    }
    cut(low)
}

#[cfg(test)]
mod tests {
    use super::elide;

    #[test]
    fn test_elide_keeps_what_fits() {
        let fits = |s: &str| s.chars().count() <= 5;
        assert_eq!(elide("abcde", fits), "abcde");
        assert_eq!(elide("abcdefgh", fits), "abcd\u{2026}");
        assert_eq!(elide("äöüäöüä", fits), "äöüä\u{2026}");
        assert_eq!(elide("abc", |_| false), "\u{2026}");
    }
}
