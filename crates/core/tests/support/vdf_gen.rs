//! Generated text and binary VDF documents for the properties, with the
//! byte span of every text pair the generator wrote, the oracles the
//! properties compare against, and their configuration.

use podstage_core::steam::binvdf::{Field, Value};
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::RngSeed;

/// Seed of the committed runs.
const SEED: u64 = 1;

/// 48 cases from a fixed seed, so a failure in the gate replays from the
/// run itself. A stress run sets proptest's own variables, the seed drawn
/// at random:
/// `seed=$(od -An -N8 -tu8 /dev/urandom | tr -d ' '); echo "$seed";
/// PROPTEST_CASES=100000 PROPTEST_RNG_SEED=$seed ...`. `od` pads its number
/// with blanks, which proptest does not parse as a seed: the run would
/// silently use the fixed one.
pub fn config() -> ProptestConfig {
    let env = ProptestConfig::default();
    let cases = match std::env::var_os("PROPTEST_CASES") {
        Some(_) => env.cases,
        None => 48,
    };
    let rng_seed = match env.rng_seed {
        RngSeed::Random => RngSeed::Fixed(SEED),
        seed => seed,
    };
    ProptestConfig {
        cases,
        rng_seed,
        failure_persistence: None,
        ..env
    }
}

/// A generated tree; a value holds its raw token bytes, escapes as written.
#[derive(Debug, Clone)]
pub enum Tree {
    Value(Vec<u8>),
    Block(Vec<Tree>),
}

/// Pieces of a value token between its quotes: escapes, an unknown escape,
/// UTF-8, a byte that is no UTF-8, and comment and brace characters.
const RAW: &[&[u8]] = &[
    b"a",
    b"Z9",
    b" ",
    b"\\\\",
    b"\\\"",
    b"\\n",
    b"\\t",
    b"\\q",
    b"\xc3\xa9",
    b"\xff",
    b"//",
    b"{}",
];

/// Pieces of a value to set: everything that needs an escape, and more.
const NEW: &[&str] = &["a", "B", " ", "\\", "\"", "\n", "\t", "\u{e9}", "{", "//"];

const UNITS: &[&str] = &["\t", "  ", "    "];
const SEPS: &[&str] = &["\t\t", " ", "\t"];

/// One to three top-level pairs, blocks up to three deep.
pub fn trees() -> impl Strategy<Value = Vec<Tree>> {
    let value = prop::collection::vec(select(RAW), 0..4).prop_map(|p| Tree::Value(p.concat()));
    let tree = value.prop_recursive(3, 24, 4, |inner| {
        prop::collection::vec(inner, 0..4).prop_map(Tree::Block)
    });
    prop::collection::vec(tree, 1..4)
}

/// Up to 40 bytes drawn from `alphabet`.
pub fn soup(alphabet: &'static [u8]) -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(select(alphabet), 0..40)
}

pub fn new_values() -> impl Strategy<Value = String> {
    prop::collection::vec(select(NEW), 0..4).prop_map(|p| p.concat())
}

/// How a document is laid out. The flag lists are read in turn, per line
/// (`crlf`, `comments`) or per pair (`names`, `next_line`), so one
/// document mixes line endings, comments, key spellings and layouts.
#[derive(Debug, Clone)]
pub struct Style {
    pub unit: &'static str,
    sep: &'static str,
    crlf: Vec<bool>,
    comments: Vec<bool>,
    /// 0 and 1: a new key; 2: the previous sibling's key again; 3: that
    /// key in another case.
    names: Vec<u8>,
    /// A value on the line after its key.
    next_line: Vec<bool>,
    inline_brace: bool,
    /// An empty block as `{}` on one line.
    empty_inline: bool,
    final_eol: bool,
}

pub fn styles() -> impl Strategy<Value = Style> {
    let flags = || prop::collection::vec(any::<bool>(), 1..6);
    (
        (select(UNITS), select(SEPS)),
        (
            flags(),
            flags(),
            prop::collection::vec(0..4u8, 1..6),
            flags(),
        ),
        (any::<bool>(), any::<bool>(), any::<bool>()),
    )
        .prop_map(
            |(
                (unit, sep),
                (crlf, comments, names, next_line),
                (inline_brace, empty_inline, final_eol),
            )| {
                Style {
                    unit,
                    sep,
                    crlf,
                    comments,
                    names,
                    next_line,
                    inline_brace,
                    empty_inline,
                    final_eol,
                }
            },
        )
}

/// A pair as written: `start` is the key's opening quote, `end` one past
/// its last byte. A value has its quotes at `open` and `close` and its raw
/// bytes in `raw`; a block has its braces there and `raw` None. `parent`
/// is the index of the enclosing block's pair. A pair is `shadowed` when
/// an earlier sibling, or one of an enclosing block, has the same key in
/// any case: a lookup never reaches it.
#[derive(Debug, Clone)]
pub struct Pair {
    pub path: Vec<String>,
    pub parent: Option<usize>,
    pub shadowed: bool,
    pub start: usize,
    pub end: usize,
    pub open: usize,
    pub close: usize,
    pub raw: Option<Vec<u8>>,
}

impl Pair {
    pub fn key(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }
}

fn turn<T: Copy>(list: &[T], n: usize) -> T {
    list[n % list.len()]
}

struct Writer<'a> {
    out: Vec<u8>,
    pairs: Vec<Pair>,
    style: &'a Style,
    lines: usize,
}

impl Writer<'_> {
    fn eol(&mut self) {
        let crlf = turn(&self.style.crlf, self.lines);
        self.lines += 1;
        self.out
            .extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
    }

    fn comment(&self) -> bool {
        turn(&self.style.comments, self.lines)
    }

    fn put(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    /// The key of the `i`th pair of a level after `prev`.
    fn key(&self, i: usize, prev: Option<&String>) -> String {
        match (turn(&self.style.names, self.pairs.len()), prev) {
            (2, Some(prev)) => prev.clone(),
            (3, Some(prev)) if prev.bytes().any(|c| c.is_ascii_lowercase()) => {
                prev.to_ascii_uppercase()
            }
            (3, Some(prev)) => prev.to_ascii_lowercase(),
            _ => format!("{}{i}", if i.is_multiple_of(2) { "key" } else { "Key" }),
        }
    }

    fn level(&mut self, trees: &[Tree], path: &[String], parent: Option<usize>, shadowed: bool) {
        let indent = self.style.unit.repeat(path.len());
        let mut keys: Vec<String> = Vec::new();
        for tree in trees {
            if self.comment() {
                self.put(format!("{indent}// note {{\"{}\"", keys.len()).as_bytes());
                self.eol();
            }
            let key = self.key(keys.len(), keys.last());
            let hidden = shadowed || keys.iter().any(|k| k.eq_ignore_ascii_case(&key));
            keys.push(key.clone());
            let path: Vec<String> = path.iter().cloned().chain([key.clone()]).collect();
            let index = self.pairs.len();
            let next_line = turn(&self.style.next_line, index);
            self.put(indent.as_bytes());
            let start = self.out.len();
            self.put(format!("\"{key}\"").as_bytes());
            let (open, close, raw) = match tree {
                Tree::Value(raw) => {
                    if next_line {
                        self.eol();
                        self.put(format!("{indent}{}", self.style.unit).as_bytes());
                    } else {
                        let sep = self.style.sep;
                        self.put(sep.as_bytes());
                    }
                    let open = self.out.len();
                    self.put(&[&b"\""[..], raw, b"\""].concat());
                    (open, self.out.len() - 1, Some(raw.clone()))
                }
                Tree::Block(_) if self.style.inline_brace => {
                    self.put(b" ");
                    (self.out.len(), 0, None)
                }
                Tree::Block(_) => {
                    self.eol();
                    self.put(indent.as_bytes());
                    (self.out.len(), 0, None)
                }
            };
            self.pairs.push(Pair {
                path: path.clone(),
                parent,
                shadowed: hidden,
                start,
                end: close + 1,
                open,
                close,
                raw,
            });
            match tree {
                Tree::Value(_) => {
                    if self.comment() {
                        self.put(b" // trailing \"x\" }");
                    }
                }
                Tree::Block(children) if children.is_empty() && self.style.empty_inline => {
                    self.put(b"{}");
                    self.close(index, open + 1);
                }
                Tree::Block(children) => {
                    self.put(b"{");
                    self.eol();
                    self.level(children, &path, Some(index), hidden);
                    self.put(indent.as_bytes());
                    let close = self.out.len();
                    self.put(b"}");
                    self.close(index, close);
                }
            }
            self.eol();
        }
    }

    fn close(&mut self, index: usize, close: usize) {
        if let Some(pair) = self.pairs.get_mut(index) {
            pair.close = close;
            pair.end = close + 1;
        }
    }
}

/// The document's bytes and every pair in it, in file order.
pub fn render(trees: &[Tree], style: &Style) -> (Vec<u8>, Vec<Pair>) {
    let mut w = Writer {
        out: Vec::new(),
        pairs: Vec::new(),
        style,
        lines: 0,
    };
    w.level(trees, &[], None, false);
    if !style.final_eol {
        let cut = if w.out.ends_with(b"\r\n") { 2 } else { 1 };
        w.out.truncate(w.out.len() - cut);
    }
    (w.out, w.pairs)
}

/// Pieces of binary keys and strings: a NUL, type and end bytes, UTF-8 and
/// a byte that is no UTF-8.
const BIN: &[&[u8]] = &[
    b"a",
    b"Z",
    b"0",
    b" ",
    b"name",
    b"\xc3\xa9",
    b"\xff",
    b"\x01",
    b"\x08",
    b"\x00",
];

fn bin_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(select(BIN), 0..3).prop_map(|p| p.concat())
}

fn bin_map(value: impl Strategy<Value = Value>) -> impl Strategy<Value = Vec<Field>> {
    let field = (bin_bytes(), value).prop_map(|(key, value)| Field { key, value });
    prop::collection::vec(field, 0..4)
}

/// The top-level fields of a binary document, maps up to four deep, every
/// type, keys and strings that sometimes hold a NUL.
pub fn bin_fields() -> impl Strategy<Value = Vec<Field>> {
    let leaf = prop_oneof![
        bin_bytes().prop_map(Value::Str),
        any::<u32>().prop_map(Value::Int32),
        any::<u32>().prop_map(Value::Float32),
        any::<u64>().prop_map(Value::UInt64),
        any::<i64>().prop_map(Value::Int64),
    ];
    let value = leaf.prop_recursive(3, 24, 4, |inner| bin_map(inner).prop_map(Value::Map));
    bin_map(value)
}

/// A raw value token as Steam reads it: `\\`, `\"`, `\n`, `\t` decode,
/// other escapes stay. None when the result is no UTF-8.
pub fn decode(raw: &[u8]) -> Option<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = raw.get(i) {
        match (c, raw.get(i + 1)) {
            (b'\\', Some(&n)) => {
                match n {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'\\' | b'"' => out.push(n),
                    _ => out.extend_from_slice(&[c, n]),
                }
                i += 2;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub fn escape(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for c in value.bytes() {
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

/// When `after` is `before` with one span inserted: the range of offsets
/// in `before` the span can have been inserted at (more than one where the
/// span repeats its neighbours). None for any other change.
pub fn inserted(before: &[u8], after: &[u8]) -> Option<(usize, usize)> {
    if after.len() <= before.len() {
        return None;
    }
    let pre = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let suf = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let lo = before.len() - suf;
    (lo <= pre).then_some((lo, pre))
}

/// Offset of the start of the line holding `pos`.
pub fn line_start(bytes: &[u8], pos: usize) -> usize {
    bytes[..pos]
        .iter()
        .rposition(|&c| c == b'\n')
        .map_or(0, |i| i + 1)
}

/// Offset one past the line break of the line holding `pos`, or the end.
pub fn line_end(bytes: &[u8], pos: usize) -> usize {
    bytes[pos..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(bytes.len(), |i| pos + i + 1)
}

/// The line break that ends the line holding `pos`, else the last one
/// before it, else LF.
pub fn eol_near(bytes: &[u8], pos: usize) -> &'static str {
    let after = bytes[pos..].iter().position(|&c| c == b'\n');
    let at = after
        .map(|i| pos + i)
        .or_else(|| bytes[..pos].iter().rposition(|&c| c == b'\n'));
    match at {
        Some(i) if i > 0 && bytes[i - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}
