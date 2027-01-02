//! Steam's text KeyValues: `config.vdf`, `loginusers.vdf`,
//! `libraryfolders.vdf`, `appmanifest_*.acf`.
//!
//! These files are Steam's and hold the user's login and library state.
//! [`Doc::set`] changes one span of the input, [`Doc::remove`] the spans
//! of the key it drops; every other byte (comments, indentation, line
//! endings, keys podstage does not know, values that are no UTF-8) stays
//! as it was. A tree written out anew would reformat Steam's file. Input
//! that does not parse completely is an error with its byte offset and
//! yields no document, so nothing is ever written from a partial read.
//! The reader is in `vdf/read.rs`.
//!
//! Grammar: a document is a sequence of pairs; a pair is a quoted key and
//! either a quoted value or a block `{ pairs }`. Whitespace and `//`
//! comments separate tokens. Inside quotes a backslash escapes the next
//! byte: `\\`, `\"`, `\n` and `\t` decode, any other escape reads as
//! written. Keys match without regard to ASCII case, as Steam's own
//! lookup does; of two matching keys in one block the first counts, and
//! a removal takes all of them. [`Doc::pairs`] lists every pair of a
//! block, duplicates included, with the byte span of its value.

mod read;

use std::ops::Range;

use podstage_proto::Code;

use crate::error::{Error, Result};

/// Deepest block nesting [`Doc::parse`] accepts. Steam's files nest under
/// ten deep; the bound keeps every walk over a hostile file, and the drop
/// of its tree, off the end of the stack.
const MAX_DEPTH: usize = 64;

/// A parsed text VDF file that keeps the byte span of every token.
#[derive(Debug, Clone)]
pub struct Doc {
    bytes: Vec<u8>,
    root: Vec<Node>,
}

#[derive(Debug, Clone)]
struct Node {
    /// Unescaped; bytes that are no UTF-8 read as U+FFFD.
    key: String,
    /// Offset of the key's opening quote.
    start: usize,
    /// Offset one past the key's closing quote.
    key_end: usize,
    value: Value,
}

#[derive(Debug, Clone)]
enum Value {
    /// Quotes at `open` and `close`. `text` is unescaped; `exact` is false
    /// when it holds U+FFFD for bytes that are no UTF-8.
    Leaf {
        open: usize,
        close: usize,
        text: String,
        exact: bool,
    },
    /// Braces at `open` and `close`.
    Block {
        open: usize,
        close: usize,
        children: Vec<Node>,
    },
}

impl Node {
    /// Offset of the value's opening quote or brace.
    fn open(&self) -> usize {
        match self.value {
            Value::Leaf { open, .. } | Value::Block { open, .. } => open,
        }
    }

    /// Offset one past the node's last byte.
    fn end(&self) -> usize {
        match self.value {
            Value::Leaf { close, .. } | Value::Block { close, .. } => close + 1,
        }
    }

    fn children(&self) -> Option<&[Node]> {
        match &self.value {
            Value::Block { children, .. } => Some(children),
            Value::Leaf { .. } => None,
        }
    }
}

/// One pair of a [`Doc`] as read: duplicate keys are separate pairs.
#[derive(Debug, Clone, Copy)]
pub struct Pair<'a>(&'a Node);

impl<'a> Pair<'a> {
    /// The key, unescaped.
    pub fn key(&self) -> &'a str {
        &self.0.key
    }

    /// The value, unescaped; None for a block. Bytes that are no UTF-8
    /// read as U+FFFD.
    pub fn text(&self) -> Option<&'a str> {
        match &self.0.value {
            Value::Leaf { text, .. } => Some(text),
            Value::Block { .. } => None,
        }
    }

    /// The pairs of the block in file order; None for a value.
    pub fn pairs(&self) -> Option<Vec<Pair<'a>>> {
        Some(self.0.children()?.iter().map(Pair).collect())
    }

    /// The value's bytes in the document: the quoted string, or the block
    /// from `{` to `}`, both ends included.
    pub fn span(&self) -> Range<usize> {
        self.0.open()..self.0.end()
    }
}

/// What follows an offset on its line, past blanks and a comment.
enum Rest<'a> {
    /// The line break at `at`; `eol` is empty at the end of the file.
    LineEnd { at: usize, eol: &'a [u8] },
    /// Another token at this offset, on the same line.
    Token(usize),
}

impl Doc {
    /// Parses `bytes` completely. Unbalanced braces, an unterminated
    /// string, a key without value, a byte outside quotes that starts no
    /// token, and blocks nested deeper than 64 are `Code::Invalid` with
    /// the offset in the detail and as the extra `offset`.
    pub fn parse(bytes: &[u8]) -> Result<Doc> {
        Ok(Doc {
            bytes: bytes.to_vec(),
            root: read::parse_pairs(bytes)?,
        })
    }

    /// The bytes it was parsed from.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The value at `path` (keys from the top level), unescaped. None when
    /// a key is missing or the path ends at a block. Bytes that are no
    /// UTF-8 read as U+FFFD, so one stray byte does not hide a value.
    pub fn get(&self, path: &[&str]) -> Option<&str> {
        match &self.lookup(path)?.value {
            Value::Leaf { text, .. } => Some(text),
            Value::Block { .. } => None,
        }
    }

    /// The keys of the block at `path` (of the top level for an empty
    /// path) in file order, unescaped. None when `path` names no block.
    pub fn keys(&self, path: &[&str]) -> Option<Vec<&str>> {
        Some(self.block(path)?.iter().map(|n| n.key.as_str()).collect())
    }

    /// The pairs of the block at `path` (of the top level for an empty
    /// path) in file order, every key that repeats included. None when
    /// `path` names no block.
    pub fn pairs(&self, path: &[&str]) -> Option<Vec<Pair<'_>>> {
        Some(self.block(path)?.iter().map(Pair).collect())
    }

    /// The document with `text` inserted right before the closing brace
    /// of the block at `path`. None when `path` is empty or names no
    /// block. `text` goes in as given: whole pairs and their line breaks,
    /// else the result does not parse.
    pub fn insert_before_close(&self, path: &[&str], text: &[u8]) -> Option<Vec<u8>> {
        let close = match self.lookup(path)?.value {
            Value::Block { close, .. } => close,
            Value::Leaf { .. } => return None,
        };
        Some(splice(&self.bytes, close, close, text))
    }

    /// The document with the value at `path` set to `value`, escaped.
    ///
    /// An existing value: only the bytes between its quotes change; the
    /// input comes back as it was only when it reads as `value` already.
    /// Of keys that match in one block the first is set, the others stay.
    /// A missing key: one new line in its block, with every missing block
    /// on the way, in the indentation, key-value separator and line ending
    /// of the lines around it. It goes after the last sibling of its kind
    /// (value or block), first in the block when there is none: in
    /// `config.vdf` a new `CompatToolMapping` block goes first in the
    /// `Steam` block, which holds values only, and a new entry last.
    ///
    /// `Code::Invalid`, naming the path but not the value, when `path` is
    /// empty, ends at a block, runs through a value, would nest blocks
    /// deeper than 64, or when a key or `value` holds a NUL byte: Steam's
    /// reader ends the token there and rewrites the file from what it read.
    pub fn set(&self, path: &[&str], value: &str) -> Result<Vec<u8>> {
        let refuse =
            |why: &str| Error::new(Code::Invalid, format!("cannot set {}: {why}", name(path)));
        let Some((last, parents)) = path.split_last() else {
            return Err(Error::new(Code::Invalid, "cannot set an empty path"));
        };
        if value.contains('\0') {
            return Err(refuse("the value holds a NUL byte"));
        }
        if path.iter().any(|key| key.contains('\0')) {
            return Err(refuse("a key holds a NUL byte"));
        }
        if parents.len() > MAX_DEPTH {
            return Err(refuse("blocks would nest deeper than 64"));
        }
        let mut chain: Vec<&Node> = Vec::new();
        let mut level = &self.root[..];
        for (i, key) in parents.iter().enumerate() {
            let Some(node) = find(level, key) else {
                return Ok(self.insert(&chain, level, path.get(i..).unwrap_or_default(), value));
            };
            let Value::Block { children, .. } = &node.value else {
                let stop = path.get(..=i).unwrap_or_default();
                return Err(refuse(&format!("{} is a value", name(stop))));
            };
            chain.push(node);
            level = children;
        }
        let Some(node) = find(level, last) else {
            return Ok(self.insert(&chain, level, &[last], value));
        };
        match &node.value {
            Value::Leaf { text, exact, .. } if *exact && text == value => Ok(self.bytes.clone()),
            Value::Leaf { open, close, .. } => {
                Ok(splice(&self.bytes, open + 1, *close, &escape(value)))
            }
            Value::Block { .. } => Err(refuse("it names a block")),
        }
    }

    /// The document without the key at `path`, a value or a whole block,
    /// and without every other key of that block that matches it: a lookup
    /// reads the first match, so a duplicate left behind would take the
    /// removed key's place. A key on lines of its own goes with those
    /// lines, line break and trailing comment included; one sharing a line
    /// with other tokens goes with the blanks that separate it; a pair that
    /// shares its line with other content and is followed only by a comment
    /// takes that comment with it. A path that
    /// names nothing returns the input as it was: removing a missing key is
    /// a no-op, so a second removal changes nothing.
    pub fn remove(&self, path: &[&str]) -> Vec<u8> {
        let Some((last, parents)) = path.split_last() else {
            return self.bytes.clone();
        };
        let mut level = &self.root[..];
        for key in parents {
            let Some(children) = find(level, key).and_then(Node::children) else {
                return self.bytes.clone();
            };
            level = children;
        }
        // The last match first: a removal changes bytes past the end of
        // every match before it, so their offsets still hold in `out`.
        let mut out = self.bytes.clone();
        for node in level.iter().rev().filter(|n| matches(n, last)) {
            let (from, to) = removal(&out, node);
            out = splice(&out, from, to, &[]);
        }
        out
    }

    /// The children of the block at `path`, the top level for an empty
    /// path.
    fn block(&self, path: &[&str]) -> Option<&[Node]> {
        match path {
            [] => Some(&self.root),
            _ => self.lookup(path)?.children(),
        }
    }

    fn lookup(&self, path: &[&str]) -> Option<&Node> {
        let (last, parents) = path.split_last()?;
        let mut level = &self.root[..];
        for key in parents {
            level = find(level, key)?.children()?;
        }
        find(level, last)
    }

    /// The document with the new pair `keys` = `value` in `level`, the
    /// children of the innermost block of `chain` (the top level when
    /// empty). Its lines end like the line they join: the last sibling of
    /// their kind, else the block's opening brace, else on top the first
    /// pair.
    fn insert(&self, chain: &[&Node], level: &[Node], keys: &[&str], value: &str) -> Vec<u8> {
        let b = &self.bytes;
        let block = keys.len() > 1;
        let anchor = level.iter().rev().find(|n| n.children().is_some() == block);
        let unit = self.unit(chain);
        let indent = match anchor.or(level.first()).and_then(|n| self.indent(n.start)) {
            Some(indent) => indent.to_vec(),
            None => self.child_indent(chain, &unit),
        };
        let style = Style {
            unit,
            sep: self.sep(anchor, level),
        };
        let line = |eol: &[u8]| {
            let text = style.render(keys, value, &indent, eol);
            [eol, &indent[..], &text[..]].concat()
        };
        let (at, text) = match (anchor, chain.last()) {
            (Some(sibling), _) => {
                let eol = eol_near(b, sibling.end());
                match rest(b, sibling.end()) {
                    Rest::LineEnd { at, .. } => (at, line(eol)),
                    Rest::Token(_) => (sibling.end(), line(eol)),
                }
            }
            (None, Some(parent)) => {
                let open = parent.open();
                let eol = eol_near(b, open);
                match rest(b, open + 1) {
                    Rest::LineEnd { at, .. } => (at, line(eol)),
                    // `{}` on one line: the brace moves to a line of its own.
                    Rest::Token(next) if b.get(next) == Some(&b'}') => {
                        let close = self.indent(open).or(self.indent(parent.start));
                        let tail = [eol, close.unwrap_or_default()].concat();
                        (open + 1, [line(eol), tail].concat())
                    }
                    Rest::Token(_) => (open + 1, line(eol)),
                }
            }
            (None, None) => match self.root.first() {
                Some(first) => {
                    let eol = eol_near(b, first.start);
                    let text = style.render(keys, value, &indent, eol);
                    let at = first.start - blanks_before(b, first.start);
                    (at, [&indent[..], &text[..], eol].concat())
                }
                None => {
                    let eol = eol_near(b, b.len());
                    let text = style.render(keys, value, &indent, eol);
                    let lead = match b.last() {
                        Some(b'\n') | None => &[][..],
                        Some(_) => eol,
                    };
                    (b.len(), [lead, &text[..], eol].concat())
                }
            },
        };
        splice(b, at, at, &text)
    }

    /// The blanks before `pos` when only blanks precede it on its line.
    fn indent(&self, pos: usize) -> Option<&[u8]> {
        let from = pos - blanks_before(&self.bytes, pos);
        match from.checked_sub(1).map(|i| self.bytes.get(i)) {
            None | Some(Some(b'\n')) => self.bytes.get(from..pos),
            Some(_) => None,
        }
    }

    /// Indentation for a new child of the innermost block of `chain`: one
    /// `unit` deeper than the block's own line.
    fn child_indent(&self, chain: &[&Node], unit: &[u8]) -> Vec<u8> {
        let Some((parent, outer)) = chain.split_last() else {
            return Vec::new();
        };
        let base = match self.indent(parent.start) {
            Some(indent) => indent.to_vec(),
            None => self.child_indent(outer, unit),
        };
        [&base[..], unit].concat()
    }

    /// One indentation step: what the first child of the nearest block on
    /// `chain` adds to the block's own line, else of the first block in
    /// the file where that can be read, else a tab.
    fn unit(&self, chain: &[&Node]) -> Vec<u8> {
        let step = |block: &Node| {
            let first = block.children()?.first()?;
            let inner = self.indent(first.start)?;
            let unit = inner.strip_prefix(self.indent(block.start)?)?;
            (!unit.is_empty()).then_some(unit)
        };
        let near = chain.iter().rev().copied();
        let found = near.chain(self.nodes()).find_map(step);
        found.unwrap_or(b"\t").to_vec()
    }

    /// The blanks between key and value of the nearest value: `anchor`,
    /// then the values of `level`, then the first in the file; else two
    /// tabs, as Steam writes.
    fn sep(&self, anchor: Option<&Node>, level: &[Node]) -> Vec<u8> {
        let leaf_sep = |n: &Node| {
            let Value::Leaf { open, .. } = n.value else {
                return None;
            };
            let sep = self.bytes.get(n.key_end..open)?;
            let blank = !sep.is_empty() && sep.iter().all(|&c| c == b' ' || c == b'\t');
            blank.then_some(sep)
        };
        let near = anchor.into_iter().chain(level);
        let found = near.chain(self.nodes()).find_map(leaf_sep);
        found.unwrap_or(b"\t\t").to_vec()
    }

    /// Every node in file order.
    fn nodes(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        let mut todo: Vec<&Node> = self.root.iter().rev().collect();
        while let Some(node) = todo.pop() {
            out.push(node);
            todo.extend(node.children().unwrap_or_default().iter().rev());
        }
        out
    }
}

/// Indentation step and key-value separator of the lines `set` writes.
struct Style {
    unit: Vec<u8>,
    sep: Vec<u8>,
}

impl Style {
    /// `"k" sep "v"` for one key; for more, Steam's block layout (key and
    /// braces on lines of their own), each level one `unit` deeper.
    fn render(&self, keys: &[&str], value: &str, indent: &[u8], eol: &[u8]) -> Vec<u8> {
        let Some((key, rest)) = keys.split_first() else {
            return Vec::new();
        };
        if rest.is_empty() {
            return [&quote(key)[..], &self.sep, &quote(value)].concat();
        }
        let inner = [indent, &self.unit].concat();
        let body = self.render(rest, value, &inner, eol);
        let open = [eol, indent, b"{", eol, &inner];
        let close = [eol, indent, b"}"];
        [&quote(key)[..], &open.concat(), &body, &close.concat()].concat()
    }
}

/// `path` for an error detail: the keys joined by `/`, control bytes
/// escaped.
fn name(path: &[&str]) -> String {
    path.join("/").escape_debug().to_string()
}

fn matches(node: &Node, key: &str) -> bool {
    node.key.eq_ignore_ascii_case(key)
}

fn find<'a>(level: &'a [Node], key: &str) -> Option<&'a Node> {
    level.iter().find(|n| matches(n, key))
}

/// The span [`Doc::remove`] cuts from `b` for `node`.
fn removal(b: &[u8], node: &Node) -> (usize, usize) {
    let blank_from = node.start - blanks_before(b, node.start);
    let own_line = blank_from == 0 || b.get(blank_from - 1) == Some(&b'\n');
    match rest(b, node.end()) {
        Rest::LineEnd { at, eol } if own_line => (blank_from, at + eol.len()),
        Rest::LineEnd { at, .. } => (blank_from, at),
        Rest::Token(next) if own_line => (node.start, next),
        Rest::Token(_) => (blank_from, node.end()),
    }
}

/// What follows `pos` on its line.
fn rest(b: &[u8], pos: usize) -> Rest<'_> {
    let mut i = pos;
    while matches!(b.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    let line_end = |at: usize, len: usize| Rest::LineEnd {
        at,
        eol: b.get(at..at + len).unwrap_or_default(),
    };
    if b.get(i..i + 2) == Some(&b"//"[..]) {
        let tail = b.get(i..).unwrap_or_default();
        return match tail.iter().position(|&c| c == b'\n') {
            None => line_end(b.len(), 0),
            // A CR right before the LF is the line break's. `n` >= 2: the
            // comment starts with `//`, so `i + n - 1` never precedes `i`.
            Some(n) if b.get(i + n - 1) == Some(&b'\r') => line_end(i + n - 1, 2),
            Some(n) => line_end(i + n, 1),
        };
    }
    match (b.get(i), b.get(i + 1)) {
        (None, _) => line_end(i, 0),
        (Some(b'\n'), _) => line_end(i, 1),
        (Some(b'\r'), Some(b'\n')) => line_end(i, 2),
        (Some(_), _) => Rest::Token(i),
    }
}

/// The line break that ends the line holding `pos`, else the last one
/// before it, else LF. A new line takes the line ending of the line it
/// joins, so a file that mixes CRLF and LF keeps each line as it was.
fn eol_near(b: &[u8], pos: usize) -> &'static [u8] {
    let after = b.get(pos..).unwrap_or_default();
    let before = b.get(..pos).unwrap_or_default();
    let at = match after.iter().position(|&c| c == b'\n') {
        Some(i) => Some(pos + i),
        None => before.iter().rposition(|&c| c == b'\n'),
    };
    match at {
        Some(i) if i > 0 && b.get(i - 1) == Some(&b'\r') => b"\r\n",
        _ => b"\n",
    }
}

/// The run of spaces and tabs right before `pos`.
fn blanks_before(b: &[u8], pos: usize) -> usize {
    let line = b.get(..pos).unwrap_or_default();
    line.iter()
        .rev()
        .take_while(|&&c| c == b' ' || c == b'\t')
        .count()
}

/// `bytes` with `from..to` replaced by `with`.
fn splice(bytes: &[u8], from: usize, to: usize, with: &[u8]) -> Vec<u8> {
    match (bytes.get(..from), bytes.get(to..)) {
        (Some(head), Some(tail)) if from <= to => [head, with, tail].concat(),
        // Not reached: every offset comes from the parse of `bytes`.
        _ => bytes.to_vec(),
    }
}

fn quote(s: &str) -> Vec<u8> {
    [&b"\""[..], &escape(s), b"\""].concat()
}

fn escape(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.bytes() {
        match c {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\t' => out.extend_from_slice(b"\\t"),
            c => out.push(c),
        }
    }
    out
}
