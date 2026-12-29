//! The INI dialect MO2's files are read in: Python's `configparser` without
//! interpolation, keys case-sensitive, a repeated key or section merged
//! (the last value wins). `#` and `;` start a comment line; `=` or `:`
//! ends the key, the first one on the line; a line indented deeper than
//! its key's continues the value. A line before the first section, a line
//! without `=` or `:` and one with an empty key make the whole file
//! unreadable, as there; so do more than [`SECTIONS_MAX`] sections or
//! [`KEYS_MAX`] keys, which a game can write and MO2 never does.

use std::collections::HashMap;

/// Sections a file may name, `DEFAULT` not counted; one more and the file
/// reads as one that does not parse. MO2 writes a handful.
pub const SECTIONS_MAX: usize = 4096;

/// Keys a file may hold in all its sections, `DEFAULT`'s included, each
/// key of a section once; one more and the file reads as one that does not
/// parse. MO2 writes a few per executable.
pub const KEYS_MAX: usize = 16384;

/// The keys of one section in file order, each with its lines, and where
/// each key is in that order. A repeated key keeps its first place and
/// takes the last value.
#[derive(Debug, Default)]
struct Keys {
    order: Vec<(String, Vec<String>)>,
    at: HashMap<String, usize>,
}

impl Keys {
    fn lines(&self, key: &str) -> Option<&[String]> {
        self.at.get(key).map(|&i| self.order[i].1.as_slice())
    }
}

/// One file's sections in file order; `DEFAULT` lends its keys to every
/// section. Every lookup goes through a map: a file of many sections or
/// keys costs its length, not its length squared.
#[derive(Debug, Default)]
pub struct Ini {
    sections: Vec<(String, Keys)>,
    at: HashMap<String, usize>,
    defaults: Keys,
    keys: usize,
}

impl Ini {
    /// `text` (a UTF-8 BOM dropped) parsed; None where `configparser`
    /// raises and past [`SECTIONS_MAX`] or [`KEYS_MAX`]: never a part of a
    /// file.
    pub fn parse(text: &str) -> Option<Ini> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut ini = Ini::default();
        // Where the lines go: None before the first section, Some(None) the
        // defaults, Some(Some(i)) section i.
        let mut cursect: Option<Option<usize>> = None;
        let mut optname: Option<String> = None;
        let mut indent_level = 0usize;
        let mut bad = false;
        for line in lines(text) {
            let comment = [Some('#'), Some(';')].contains(&py_strip(line).chars().next());
            let value = if comment { "" } else { py_strip(line) };
            if value.is_empty() {
                if !comment && let (Some(at), Some(name)) = (cursect, &optname) {
                    ini.values(at, name)?.push(String::new());
                }
                continue;
            }
            let indent = line.chars().take_while(|c| py_space(*c)).count();
            if let (Some(at), Some(name), true) = (cursect, &optname, indent > indent_level) {
                ini.values(at, name)?.push(value.to_owned());
                continue;
            }
            indent_level = indent;
            if let Some(header) = header(value) {
                cursect = Some(ini.section(header)?);
                optname = None;
                continue;
            }
            let at = cursect?;
            match value.find(['=', ':']) {
                Some(cut) if !py_strip(&value[..cut]).is_empty() => {
                    let name = value[..cut].trim_end_matches(py_space).to_owned();
                    let first = py_strip(&value[cut + 1..]).to_owned();
                    *ini.values(at, &name)? = vec![first];
                    optname = Some(name);
                }
                _ => {
                    // Raised at the end of the file, as configparser does.
                    bad = true;
                }
            }
        }
        (!bad).then_some(ini)
    }

    /// The value of `key` in `section`, the defaults' when the section does
    /// not have it; None for a missing section or key.
    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        let keys = &self.sections[*self.at.get(section)?].1;
        let lines = keys.lines(key).or_else(|| self.defaults.lines(key))?;
        Some(joined(lines))
    }

    /// The keys of `section` with their values, in their order, then the
    /// defaults' it does not have; empty for a missing section.
    pub fn items(&self, section: &str) -> Vec<(&str, String)> {
        let Some(&i) = self.at.get(section) else {
            return Vec::new();
        };
        let keys = &self.sections[i].1;
        let more = self
            .defaults
            .order
            .iter()
            .filter(|(k, _)| !keys.at.contains_key(k));
        keys.order
            .iter()
            .chain(more)
            .map(|(k, v)| (k.as_str(), joined(v)))
            .collect()
    }

    /// The index of section `name`, added when new, inner None for
    /// `DEFAULT`; None past [`SECTIONS_MAX`].
    fn section(&mut self, name: &str) -> Option<Option<usize>> {
        if name == "DEFAULT" {
            return Some(None);
        }
        if let Some(&i) = self.at.get(name) {
            return Some(Some(i));
        }
        if self.sections.len() == SECTIONS_MAX {
            return None;
        }
        self.sections.push((name.to_owned(), Keys::default()));
        self.at.insert(name.to_owned(), self.sections.len() - 1);
        Some(Some(self.sections.len() - 1))
    }

    /// The lines of key `name` in section `at`, added when new; None past
    /// [`KEYS_MAX`].
    fn values(&mut self, at: Option<usize>, name: &str) -> Option<&mut Vec<String>> {
        let keys = match at {
            Some(i) => &mut self.sections[i].1,
            None => &mut self.defaults,
        };
        let i = match keys.at.get(name) {
            Some(&i) => i,
            None => {
                if self.keys == KEYS_MAX {
                    return None;
                }
                self.keys += 1;
                keys.order.push((name.to_owned(), Vec::new()));
                keys.at.insert(name.to_owned(), keys.order.len() - 1);
                keys.order.len() - 1
            }
        };
        Some(&mut keys.order[i].1)
    }
}

/// A key's lines as one value: joined by `\n`, white space at the end
/// dropped.
fn joined(lines: &[String]) -> String {
    lines.join("\n").trim_end_matches(py_space).to_owned()
}

/// The lines of `text` split at CRLF, CR and LF (Python's universal
/// newlines).
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        match text.find(['\r', '\n']) {
            Some(i) => {
                let skip = if text[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = Some(&text[i + skip..]);
                Some(&text[..i])
            }
            None => {
                rest = None;
                (!text.is_empty()).then_some(text)
            }
        }
    })
}

/// `[name]` at the start of a stripped line: the text up to the last `]`,
/// at least one character.
fn header(value: &str) -> Option<&str> {
    let inner = value.strip_prefix('[')?;
    let end = inner.rfind(']')?;
    (end > 0).then(|| &inner[..end])
}

/// Python's `str.isspace`: Unicode white space and the separators
/// U+001C to U+001F.
pub fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()`.
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(py_space)
}
