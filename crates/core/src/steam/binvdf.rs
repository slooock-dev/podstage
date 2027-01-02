//! Steam's binary KeyValues, the format of `shortcuts.vdf` and of the maps
//! in Steam's caches ([`map_at`]).
//!
//! A map is a sequence of fields `<type byte><key>\0<value>` closed by
//! 0x08; the file is the top-level map. Keys and strings are bytes, not
//! UTF-8. [`BinDoc`] keeps every field's type, key spelling and order, so
//! a document written back unchanged is the input byte for byte: Steam
//! reads a 32-bit field written as 64-bit as garbage without an error,
//! and foreign entries must come back as they were.

use podstage_proto::Code;

use crate::error::{Error, Result};

const MAP: u8 = 0x00;
const STR: u8 = 0x01;
const INT32: u8 = 0x02;
const FLOAT32: u8 = 0x03;
const UINT64: u8 = 0x07;
const END: u8 = 0x08;
const INT64: u8 = 0x0A;

/// Deepest map nesting [`parse`] accepts and [`BinDoc::to_bytes`] writes.
/// Steam's `shortcuts.vdf` nests three deep; the bound keeps a crafted
/// file off the end of the stack.
const MAX_DEPTH: usize = 32;
/// The most fields [`map_at`] reads, those of inner maps among them. The
/// caches are files a game in the container can write; a field takes some
/// 50 bytes of memory for as few as 3 in the file. The largest app of a
/// small account has 1,300.
const MAX_FIELDS: usize = 200_000;

/// A parsed binary KeyValues file: the fields of its top-level map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinDoc {
    pub root: Vec<Field>,
}

/// One field of a map, in file order. Keys may repeat; all are kept. `B`
/// holds keys and strings: their own bytes, or a slice of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field<B = Vec<u8>> {
    pub key: B,
    pub value: Value<B>,
}

/// A field's value by its wire type. `Int32` is unsigned: a shortcut's
/// `appid` has its top bit set and is compared as an unsigned number.
/// `Float32` holds the IEEE 754 bits, so any value, a NaN included, writes
/// back as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value<B = Vec<u8>> {
    Map(Vec<Field<B>>),
    Str(B),
    Int32(u32),
    Float32(u32),
    UInt64(u64),
    Int64(i64),
}

/// Parses `bytes` completely. A truncated field, an unterminated string
/// or map, an unknown type byte, maps nested deeper than 32 and bytes
/// after the top-level map are `Code::Invalid` with the offset in the
/// detail and as the extra `offset`; no type is skipped.
pub fn parse(bytes: &[u8]) -> Result<BinDoc> {
    let mut r = Reader {
        b: bytes,
        pos: 0,
        keys: None,
        left: usize::MAX,
    };
    let root = r.map(0)?;
    if r.pos != bytes.len() {
        return Err(invalid(r.pos, "trailing data"));
    }
    Ok(BinDoc { root })
}

/// The map that begins at offset `at` of a larger file, and the offset
/// behind it. With `keys` a field's key is a 32 bit number into them
/// instead of the text itself. Nothing is copied: one long key may be that
/// of every field. Refused like [`parse`], without its look at what
/// follows, and beyond 200,000 fields.
pub(crate) fn map_at<'a>(
    bytes: &'a [u8],
    at: usize,
    keys: Option<&'a [&'a [u8]]>,
) -> Result<(Vec<Field<&'a [u8]>>, usize)> {
    let mut r = Reader {
        b: bytes,
        pos: at,
        keys,
        left: MAX_FIELDS,
    };
    let map = r.map(0)?;
    Ok((map, r.pos))
}

impl BinDoc {
    /// The file as Steam writes it.
    ///
    /// `Code::Invalid`, naming the key but not the value, for a key or
    /// string that holds a NUL byte and for maps nested deeper than 32.
    /// Neither [`parse`] nor Steam reads such a file: a NUL ends the field
    /// on the wire, and Steam then loads no shortcut and rewrites the file
    /// on exit without the entries of other tools. Nothing [`parse`]
    /// returns is refused.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        write_map(&self.root, &mut Vec::new(), &mut out)?;
        Ok(out)
    }
}

/// The value of the last field `key` of `fields`: the one a dict read
/// from the file keeps.
pub fn last<'a, B: AsRef<[u8]>>(fields: &'a [Field<B>], key: &str) -> Option<&'a Value<B>> {
    fields
        .iter()
        .rev()
        .find(|f| f.key.as_ref() == key.as_bytes())
        .map(|f| &f.value)
}

/// Sets the first field `key` of `fields` in place, or appends it.
pub fn set(fields: &mut Vec<Field>, key: &str, value: Value) {
    match fields.iter_mut().find(|f| f.key == key.as_bytes()) {
        Some(f) => f.value = value,
        None => fields.push(Field {
            key: key.as_bytes().to_vec(),
            value,
        }),
    }
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
    keys: Option<&'a [&'a [u8]]>,
    /// So many more fields are read.
    left: usize,
}

impl<'a> Reader<'a> {
    fn map<B: From<&'a [u8]>>(&mut self, depth: usize) -> Result<Vec<Field<B>>> {
        if depth > MAX_DEPTH {
            return Err(invalid(self.pos, "maps nested deeper than 32"));
        }
        let mut fields = Vec::new();
        loop {
            let at = self.pos;
            let Some(&kind) = self.b.get(at) else {
                return Err(invalid(at, "unexpected end of file"));
            };
            if kind == END {
                self.pos += 1;
                return Ok(fields);
            }
            if ![MAP, STR, INT32, FLOAT32, UINT64, INT64].contains(&kind) {
                return Err(invalid(at, &format!("unknown type 0x{kind:02x}")));
            }
            let Some(left) = self.left.checked_sub(1) else {
                return Err(invalid(at, "too many fields"));
            };
            self.left = left;
            self.pos += 1;
            let key = self.key()?.into();
            let value = match kind {
                MAP => Value::Map(self.map(depth + 1)?),
                STR => Value::Str(self.cstr()?.into()),
                INT32 => Value::Int32(u32::from_le_bytes(self.take()?)),
                FLOAT32 => Value::Float32(u32::from_le_bytes(self.take()?)),
                UINT64 => Value::UInt64(u64::from_le_bytes(self.take()?)),
                _ => Value::Int64(i64::from_le_bytes(self.take()?)),
            };
            fields.push(Field { key, value });
        }
    }

    fn key(&mut self) -> Result<&'a [u8]> {
        let Some(keys) = self.keys else {
            return self.cstr();
        };
        let at = self.pos;
        let number = u32::from_le_bytes(self.take()?);
        usize::try_from(number)
            .ok()
            .and_then(|n| keys.get(n))
            .copied()
            .ok_or_else(|| invalid(at, "a key without a name"))
    }

    /// The bytes up to the next NUL, which is consumed.
    fn cstr(&mut self) -> Result<&'a [u8]> {
        let bytes: &'a [u8] = self.b;
        let rest = bytes.get(self.pos..).unwrap_or_default();
        let Some(len) = rest.iter().position(|&c| c == 0) else {
            return Err(invalid(self.pos, "unterminated string"));
        };
        let s = rest.get(..len).unwrap_or_default();
        self.pos += len + 1;
        Ok(s)
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let field = self.b.get(self.pos..).and_then(|rest| rest.get(..N));
        let Some(Ok(bytes)) = field.map(<[u8; N]>::try_from) else {
            return Err(invalid(self.pos, "truncated field"));
        };
        self.pos += N;
        Ok(bytes)
    }
}

/// Writes `fields`, a map at the depth of `path`, the keys from the top
/// level to it.
fn write_map<'a>(fields: &'a [Field], path: &mut Vec<&'a [u8]>, out: &mut Vec<u8>) -> Result<()> {
    for field in fields {
        path.push(&field.key);
        if field.key.contains(&0) {
            return Err(refusal(path, "the key holds a NUL byte"));
        }
        let kind = match field.value {
            Value::Map(_) => MAP,
            Value::Str(_) => STR,
            Value::Int32(_) => INT32,
            Value::Float32(_) => FLOAT32,
            Value::UInt64(_) => UINT64,
            Value::Int64(_) => INT64,
        };
        out.push(kind);
        out.extend_from_slice(&field.key);
        out.push(0);
        match &field.value {
            Value::Map(_) if path.len() > MAX_DEPTH => {
                return Err(refusal(path, "maps nested deeper than 32"));
            }
            Value::Map(inner) => write_map(inner, path, out)?,
            Value::Str(s) if s.contains(&0) => {
                return Err(refusal(path, "the string holds a NUL byte"));
            }
            Value::Str(s) => {
                out.extend_from_slice(s);
                out.push(0);
            }
            Value::Int32(v) | Value::Float32(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::UInt64(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::Int64(v) => out.extend_from_slice(&v.to_le_bytes()),
        }
        path.pop();
    }
    out.push(END);
    Ok(())
}

/// `Code::Invalid` for the field at `path`: its keys joined by `/`, bytes
/// that are no UTF-8 as U+FFFD, control bytes escaped.
fn refusal(path: &[&[u8]], why: &str) -> Error {
    let keys: Vec<String> = path
        .iter()
        .map(|key| String::from_utf8_lossy(key).into_owned())
        .collect();
    let name = keys.join("/").escape_debug().to_string();
    Error::new(Code::Invalid, format!("cannot write {name}: {why}"))
}

fn invalid(offset: usize, what: &str) -> Error {
    Error::new(Code::Invalid, format!("{what} at offset {offset}")).with("offset", offset)
}
