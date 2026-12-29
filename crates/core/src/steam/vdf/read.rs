//! The reader of [`super::Doc`]: every pair of a file with the byte span
//! of its tokens, or the offset where the file stops parsing.

use podstage_proto::Code;

use super::{MAX_DEPTH, Node, Value};
use crate::error::{Error, Result};

fn invalid(offset: usize, what: &str) -> Error {
    Error::new(Code::Invalid, format!("{what} at offset {offset}")).with("offset", offset)
}

/// A block whose `}` is not read yet, and the pairs before it.
struct Open {
    key: String,
    start: usize,
    key_end: usize,
    open: usize,
    siblings: Vec<Node>,
}

/// Every pair of `b`, without recursion: one frame per open block.
pub(super) fn parse_pairs(b: &[u8]) -> Result<Vec<Node>> {
    let mut stack: Vec<Open> = Vec::new();
    let mut level: Vec<Node> = Vec::new();
    let mut pos = 0;
    loop {
        pos = skip_blank(b, pos);
        match b.get(pos) {
            None if stack.is_empty() => return Ok(level),
            None => return Err(invalid(pos, "end of file in an open block")),
            Some(b'"') => {
                let (key, _, key_end) = string(b, pos)?;
                let open = skip_blank(b, key_end);
                match b.get(open) {
                    Some(b'"') => {
                        let (text, exact, end) = string(b, open)?;
                        let close = end - 1;
                        let value = Value::Leaf {
                            open,
                            close,
                            text,
                            exact,
                        };
                        let start = pos;
                        level.push(Node {
                            key,
                            start,
                            key_end,
                            value,
                        });
                        pos = end;
                    }
                    Some(b'{') if stack.len() >= MAX_DEPTH => {
                        return Err(invalid(open, "blocks nested deeper than 64"));
                    }
                    Some(b'{') => {
                        let siblings = std::mem::take(&mut level);
                        let start = pos;
                        stack.push(Open {
                            key,
                            start,
                            key_end,
                            open,
                            siblings,
                        });
                        pos = open + 1;
                    }
                    _ => return Err(invalid(open, "expected a value or '{'")),
                }
            }
            Some(b'}') => {
                let Some(frame) = stack.pop() else {
                    return Err(invalid(pos, "unbalanced '}'"));
                };
                let children = std::mem::replace(&mut level, frame.siblings);
                let value = Value::Block {
                    open: frame.open,
                    close: pos,
                    children,
                };
                level.push(Node {
                    key: frame.key,
                    start: frame.start,
                    key_end: frame.key_end,
                    value,
                });
                pos += 1;
            }
            Some(b'{') => return Err(invalid(pos, "'{' without a key")),
            Some(&c) => return Err(invalid(pos, &format!("unexpected byte 0x{c:02x}"))),
        }
    }
}

/// Past whitespace and `//` comments.
fn skip_blank(b: &[u8], mut pos: usize) -> usize {
    loop {
        match b.get(pos) {
            Some(c) if c.is_ascii_whitespace() => pos += 1,
            Some(b'/') if b.get(pos + 1) == Some(&b'/') => {
                let rest = b.get(pos..).unwrap_or_default();
                pos += rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len());
            }
            _ => return pos,
        }
    }
}

/// The quoted string whose opening quote is at `pos`: its unescaped text,
/// whether that text is exact (was UTF-8), and the offset past the
/// closing quote.
fn string(b: &[u8], pos: usize) -> Result<(String, bool, usize)> {
    let mut raw = Vec::new();
    let mut i = pos + 1;
    loop {
        match (b.get(i), b.get(i + 1)) {
            (Some(b'"'), _) => break,
            (Some(b'\\'), Some(&n)) => {
                match n {
                    b'n' => raw.push(b'\n'),
                    b't' => raw.push(b'\t'),
                    b'\\' | b'"' => raw.push(n),
                    _ => raw.extend_from_slice(&[b'\\', n]),
                }
                i += 2;
            }
            (Some(&c), _) if c != b'\\' => {
                raw.push(c);
                i += 1;
            }
            _ => return Err(invalid(pos, "unterminated string")),
        }
    }
    let (text, exact) = match String::from_utf8(raw) {
        Ok(text) => (text, true),
        Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), false),
    };
    Ok((text, exact, i + 1))
}
