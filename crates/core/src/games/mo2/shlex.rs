//! Launch options as Steam's launch-option shell and Python's `shlex` read
//! them: [`split`] is `shlex.split` (POSIX mode, no comments), [`quote`] is
//! `shlex.quote`. A word quoted here is read back by both as one word.

use std::ops::Range;

/// One word of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// As the shell reads it.
    pub text: String,
    /// Written without a quote or a backslash: `text` is the line's text
    /// at `span`.
    pub plain: bool,
    /// Where the word is written in the line, in bytes.
    pub span: Range<usize>,
}

/// Why `shlex.split` raises on a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsplit {
    /// A quote that is not closed.
    Quote,
    /// A backslash at the end, outside quotes or inside double quotes.
    Escape,
}

impl Unsplit {
    /// The text of Python's `ValueError`, as the games list shows it.
    pub fn text(self) -> &'static str {
        match self {
            Unsplit::Quote => "No closing quotation",
            Unsplit::Escape => "No escaped character",
        }
    }
}

/// The words of `line`; None where `shlex.split` raises (an open quote, a
/// backslash at the end). Only space, tab, CR and LF separate words.
pub fn split(line: &str) -> Option<Vec<Word>> {
    words(line).ok()
}

/// [`split`] with the reason where `shlex.split` raises.
pub fn words(line: &str) -> Result<Vec<Word>, Unsplit> {
    let mut words = Vec::new();
    let mut chars = line.char_indices().peekable();
    loop {
        while chars.next_if(|(_, c)| SPACE.contains(*c)).is_some() {}
        let Some(&(start, _)) = chars.peek() else {
            return Ok(words);
        };
        let mut text = String::new();
        let mut plain = true;
        let mut end = line.len();
        while let Some((at, c)) = chars.next() {
            match c {
                _ if SPACE.contains(c) => {
                    end = at;
                    break;
                }
                '\\' => {
                    plain = false;
                    text.push(chars.next().ok_or(Unsplit::Escape)?.1);
                }
                '\'' => {
                    plain = false;
                    loop {
                        match chars.next().ok_or(Unsplit::Quote)?.1 {
                            '\'' => break,
                            c => text.push(c),
                        }
                    }
                }
                '"' => {
                    plain = false;
                    loop {
                        match chars.next().ok_or(Unsplit::Quote)?.1 {
                            '"' => break,
                            '\\' => match chars.next().ok_or(Unsplit::Escape)?.1 {
                                c @ ('"' | '\\') => text.push(c),
                                c => {
                                    text.push('\\');
                                    text.push(c);
                                }
                            },
                            c => text.push(c),
                        }
                    }
                }
                c => text.push(c),
            }
        }
        words.push(Word {
            text,
            plain,
            span: start..end,
        });
    }
}

const SPACE: &str = " \t\r\n";

/// `word` as one shell word: as it is when it holds only ASCII letters,
/// digits and `@%+=:,./-_`, else in single quotes (a quote inside as
/// `'"'"'`); `''` for the empty word.
pub fn quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}
