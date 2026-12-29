//! The subset of YAML that Lutris's game files use.
//!
//! Read: block mappings of scalars, at most three levels; plain scalars
//! (continued over deeper-indented lines, folded with spaces); single and
//! double quoted scalars (folded over lines, `\"`, `\\`, `\n`, `\xNN`,
//! `\uNNNN`, `\UNNNNNNNN` and the single-character escapes of YAML 1.2);
//! `#` comments; `{}` for an empty mapping. Every scalar comes back as
//! text; `null`, `Null`, `NULL`, `~` and a value left out are the empty
//! text.
//!
//! Not read, each a `Err`: sequences (`- x`), flow collections other than
//! `{}`, anchors, aliases and tags (`&`, `*`, `!`), block scalars (`|`,
//! `>`), directives and document markers (`---`, `...`), merge keys
//! (`<<`), complex keys (`? `), tabs in indentation, a mapping deeper than
//! three levels, a plain scalar that holds `: ` or ends in `:`, text after
//! a closing quote, a hex escape without its full digits, a line separator
//! other than LF, CR LF and CR (U+000B, U+000C, U+001C to U+001E, U+0085,
//! U+2028, U+2029). A file with such a form is unreadable and its row
//! blocked: a misread file would start the wrong program, silently.

use std::collections::BTreeMap;

/// A value: text, or a mapping (a game file has no other shapes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Yaml {
    Text(String),
    Map(BTreeMap<String, Yaml>),
}

impl Yaml {
    /// The mapping at `key`, empty when absent or text.
    pub(super) fn section(&self, key: &str) -> &BTreeMap<String, Yaml> {
        static EMPTY: BTreeMap<String, Yaml> = BTreeMap::new();
        match self {
            Yaml::Map(m) => match m.get(key) {
                Some(Yaml::Map(inner)) => inner,
                _ => &EMPTY,
            },
            Yaml::Text(_) => &EMPTY,
        }
    }
}

const MAX_DEPTH: usize = 3;
const INDICATORS: &str = "&*!|>[]{}%@`,?#";
const SEPARATORS: [char; 7] = [
    '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
];

type Res<T> = Result<T, String>;

fn escape(c: char) -> Option<char> {
    Some(match c {
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        't' | '\t' => '\t',
        'n' => '\n',
        'v' => '\u{b}',
        'f' => '\u{c}',
        'r' => '\r',
        'e' => '\u{1b}',
        ' ' => ' ',
        '"' => '"',
        '/' => '/',
        '\\' => '\\',
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        _ => return None,
    })
}

fn split_lines(text: &str) -> Res<Vec<&str>> {
    if text.contains(|c| SEPARATORS.contains(&c) || c == '\u{2029}') {
        return Err("unsupported line separator".into());
    }
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find(['\n', '\r']) {
            Some(i) => {
                out.push(&rest[..i]);
                let skip = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[i + skip..];
            }
            None => {
                out.push(rest);
                break;
            }
        }
    }
    Ok(out)
}

fn indent(line: &str) -> Res<usize> {
    let n = line.len() - line.trim_start_matches(' ').len();
    if line[n..].starts_with('\t') {
        return Err("tab in indentation".into());
    }
    Ok(n)
}

fn skip(line: &str) -> bool {
    let s = line.trim();
    s.is_empty() || s.starts_with('#')
}

/// The quoted scalar at the start of `text` (line `i - 1`), folded over
/// the following lines as YAML does. Returns the value, the rest of its
/// last line and the index of the next line.
fn quoted(text: &str, lines: &[&str], mut i: usize) -> Res<(String, String, usize)> {
    let mut cur: Vec<char> = text.chars().collect();
    let q = cur[0];
    let mut out: Vec<char> = Vec::new();
    let mut pos = 1;
    loop {
        let mut joined = false;
        while pos < cur.len() {
            let ch = cur[pos];
            if q == '\'' && ch == '\'' {
                if cur.get(pos + 1) == Some(&'\'') {
                    out.push('\'');
                    pos += 2;
                    continue;
                }
                return Ok((
                    out.into_iter().collect(),
                    cur[pos + 1..].iter().collect(),
                    i,
                ));
            }
            if q == '"' && ch == '"' {
                return Ok((
                    out.into_iter().collect(),
                    cur[pos + 1..].iter().collect(),
                    i,
                ));
            }
            if q == '"' && ch == '\\' {
                let Some(&next) = cur.get(pos + 1) else {
                    // An escaped line break: joined without a space.
                    joined = true;
                    break;
                };
                let width = match next {
                    'x' => 2,
                    'u' => 4,
                    'U' => 8,
                    _ => 0,
                };
                if width > 0 {
                    let digits: String = cur.iter().skip(pos + 2).take(width).collect();
                    if digits.chars().count() != width
                        || !digits.chars().all(|d| d.is_ascii_hexdigit())
                    {
                        return Err(format!("bad escape \\{next}{digits}"));
                    }
                    let c = u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or_else(|| format!("bad escape \\{next}{digits}"))?;
                    out.push(c);
                    pos += 2 + width;
                    continue;
                }
                out.push(escape(next).ok_or_else(|| format!("unknown escape \\{next}"))?);
                pos += 2;
                continue;
            }
            out.push(ch);
            pos += 1;
        }
        // End of line inside the quotes: fold. Trailing blanks go, a line
        // break becomes a space, each empty line a newline.
        if !joined {
            while matches!(out.last(), Some(' ' | '\t')) {
                out.pop();
            }
        }
        let mut breaks = 0;
        while i < lines.len() && lines[i].trim().is_empty() {
            breaks += 1;
            i += 1;
        }
        if i >= lines.len() {
            return Err("unclosed quoted scalar".into());
        }
        if !joined {
            if breaks > 0 {
                out.extend(std::iter::repeat_n('\n', breaks));
            } else {
                out.push(' ');
            }
        }
        cur = lines[i].trim_start_matches([' ', '\t']).chars().collect();
        pos = 0;
        i += 1;
    }
}

/// A plain scalar up to its comment; an error where YAML would read
/// something other than text.
fn plain(text: &str) -> Res<String> {
    let bytes = text.as_bytes();
    let cut = (1..bytes.len())
        .find(|&k| bytes[k] == b'#' && matches!(bytes[k - 1], b' ' | b'\t'))
        .map_or(text.len(), |k| k - 1);
    let value = text[..cut].trim();
    if value.contains(": ") || value.contains(":\t") || value.ends_with(':') {
        return Err(format!("not a scalar: {value:?}"));
    }
    Ok(value.to_owned())
}

fn rest_is_comment(rest: &str) -> Res<()> {
    let rest = rest.trim();
    if rest.is_empty() || rest.starts_with('#') {
        Ok(())
    } else {
        Err(format!("text after a quoted scalar: {rest:?}"))
    }
}

/// `(key, text after the colon)` of a mapping line.
fn key(content: &str) -> Res<(String, String)> {
    let first = content.chars().next().unwrap_or(' ');
    if first == '\'' || first == '"' {
        let (key, rest, _) = quoted(content, &[], 0)?;
        let rest = rest.trim_start_matches(' ');
        let after = rest.strip_prefix(':');
        return match after {
            Some(a) if a.is_empty() || a.starts_with(' ') => Ok((key, a.to_owned())),
            _ => Err(format!("not a mapping line: {content:?}")),
        };
    }
    if INDICATORS.contains(first)
        || content.starts_with("- ")
        || content.starts_with("<<")
        || content == "-"
    {
        return Err(format!("not a block mapping: {content:?}"));
    }
    let chars: Vec<(usize, char)> = content.char_indices().collect();
    for (n, &(idx, ch)) in chars.iter().enumerate() {
        let next = chars.get(n + 1).map(|&(_, c)| c);
        if ch == ':' && matches!(next, None | Some(' ')) {
            return Ok((
                content[..idx].trim_end().to_owned(),
                content[idx + 1..].to_owned(),
            ));
        }
        if ch == '#' && n > 0 && matches!(chars[n - 1].1, ' ' | '\t') {
            break;
        }
    }
    Err(format!("not a mapping line: {content:?}"))
}

fn map_at<'a>(
    root: &'a mut BTreeMap<String, Yaml>,
    path: &[String],
) -> Res<&'a mut BTreeMap<String, Yaml>> {
    let mut cur = root;
    for part in path {
        cur = match cur.get_mut(part) {
            Some(Yaml::Map(m)) => m,
            _ => return Err("bad indentation".into()),
        };
    }
    Ok(cur)
}

/// The mapping in `text`. `Err` carries a short reason (no path, no
/// content of the file beyond the offending token).
pub(super) fn read(text: &str) -> Res<Yaml> {
    let lines = split_lines(text)?;
    let mut root: BTreeMap<String, Yaml> = BTreeMap::new();
    let mut stack: Vec<(usize, Vec<String>)> = Vec::new();
    let mut pending: Option<(usize, Vec<String>, String)> = None;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if skip(line) {
            continue;
        }
        if (line.starts_with("---") || line.starts_with("..."))
            && matches!(line[3..].chars().next(), None | Some(' ' | '\t'))
        {
            return Err(format!("line {i}: document markers are not supported"));
        }
        let ind = indent(line)?;
        if let Some((p_ind, p_path, p_key)) = pending.take() {
            if ind > p_ind {
                if stack.len() >= MAX_DEPTH {
                    return Err("more than three levels".into());
                }
                let mut child_path = p_path.clone();
                child_path.push(p_key.clone());
                map_at(&mut root, &p_path)?.insert(p_key, Yaml::Map(BTreeMap::new()));
                stack.push((ind, child_path));
            } else {
                map_at(&mut root, &p_path)?.insert(p_key, Yaml::Text(String::new()));
            }
        }
        if stack.is_empty() {
            stack.push((ind, Vec::new()));
        }
        while stack.last().is_some_and(|(top, _)| *top > ind) {
            stack.pop();
        }
        let Some((top, path)) = stack.last() else {
            return Err(format!("line {i}: bad indentation"));
        };
        if *top != ind {
            return Err(format!("line {i}: bad indentation"));
        }
        let path = path.clone();
        let (k, after) = key(&line[ind..])?;
        let value = after.trim();
        if value.is_empty() || value.starts_with('#') {
            pending = Some((ind, path, k));
            continue;
        }
        let first = value.chars().next().unwrap_or(' ');
        if first == '\'' || first == '"' {
            let (v, rest, next) = quoted(value, &lines, i)?;
            i = next;
            rest_is_comment(&rest)?;
            map_at(&mut root, &path)?.insert(k, Yaml::Text(v));
            continue;
        }
        if let Some(tail) = value.strip_prefix("{}") {
            let tail = tail.trim();
            if tail.is_empty() || tail.starts_with('#') {
                map_at(&mut root, &path)?.insert(k, Yaml::Map(BTreeMap::new()));
                continue;
            }
        }
        if INDICATORS.contains(first) || value.starts_with("- ") || value == "-" {
            return Err(format!("line {i}: not a scalar: {value:?}"));
        }
        let mut parts = vec![plain(value)?];
        // Continuation lines of a long plain scalar, folded with spaces.
        while i < lines.len() && !skip(lines[i]) && indent(lines[i])? > ind {
            parts.push(plain(lines[i])?);
            i += 1;
        }
        let v = parts.join(" ");
        let v = if matches!(v.as_str(), "null" | "Null" | "NULL" | "~") {
            String::new()
        } else {
            v
        };
        map_at(&mut root, &path)?.insert(k, Yaml::Text(v));
    }
    if let Some((_, path, k)) = pending {
        map_at(&mut root, &path)?.insert(k, Yaml::Text(String::new()));
    }
    Ok(Yaml::Map(root))
}
