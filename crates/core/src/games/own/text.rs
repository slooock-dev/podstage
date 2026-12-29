//! The text rules of an own file: size, UTF-8, control characters and line
//! breaks.

use podstage_proto::Code;
use podstage_proto::api::limits::OWN_TEXT_BYTES_MAX;

use crate::error::Error;

/// The text of an own file is read and written at most this large.
pub const TEXT_MAX: u64 = OWN_TEXT_BYTES_MAX;

/// The line breaks a file may use in the order the file's own is looked
/// for: CRLF, then LF, then a lone CR. The first one a text holds is the
/// file's.
pub const NEWLINES: [&str; 3] = ["\r\n", "\n", "\r"];

/// True for a character a text file of the editor must not hold: the ASCII
/// controls except tab, line feed and carriage return (the reference's
/// `[\x00-\x08\x0b\x0c\x0e-\x1f]`). Delete and the C1 controls pass, as in
/// the reference.
pub fn not_text(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\x00'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f'))
}

/// `data` as editor text: UTF-8 without a character [`not_text`] names.
pub fn decode(data: Vec<u8>) -> Option<String> {
    String::from_utf8(data).ok().filter(|t| !not_text(t))
}

/// The file's line break: CRLF when the text has one, else LF, else a lone
/// CR; LF when it has none.
pub fn newline_of(text: &str) -> &'static str {
    NEWLINES
        .iter()
        .find(|n| text.contains(**n))
        .copied()
        .unwrap_or("\n")
}

/// `text` with every line break (CRLF, CR, LF) replaced by `newline`.
pub fn with_newline(text: &str, newline: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(newline);
            }
            '\n' => out.push_str(newline),
            c => out.push(c),
        }
    }
    out
}

pub fn too_large(what: &str) -> Error {
    Error::new(
        Code::TooLarge,
        format!("{what} is larger than {TEXT_MAX} bytes; edit it on the host"),
    )
}

pub fn not_text_error() -> Error {
    Error::new(
        Code::NotText,
        "the file is no UTF-8 text without control characters; edit it on the host",
    )
}
