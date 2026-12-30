//! A plain scanner of JavaScript source for the web checks: the catalog's
//! `t(`/`K(` keys, the surface's `data-action` ids and the web check's API
//! paths and forbidden calls. Comments and whitespace are dropped; a string,
//! template or regex literal is one token, so text inside it is never read
//! as code. Not a full lexer: punctuation comes one char at a time and a
//! number is its digits and identifier chars (`1.5` is three tokens).
//!
//! A `/` opens a regex literal where it follows no value (`starts_regex`).
//! Either misreading hides code from the checks, silently: a division read
//! as a regex swallows the rest of its line, and a regex read as a division
//! lets a quote in it open a string.

/// One token and its place: char indices into the source.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// A string, or a template literal without `${`: its text, escapes
    /// decoded.
    Str(String),
    /// A template literal with `${..}`: its text with each placeholder as
    /// `{}`, and the tokens of each placeholder.
    Template(String, Vec<Vec<Token>>),
    /// A regex literal: the text between its slashes.
    Regex(String),
    /// A run of letters, digits, `_` and `$`: a name, keyword or number.
    Ident(String),
    /// Any other char.
    Punct(char),
    /// A string or template that ends without its quote, or holds an
    /// escape that does not decode; a template keeps the tokens of its
    /// placeholders, so a call in them stays visible to the checks.
    Broken(Vec<Vec<Token>>),
}

/// The tokens of `src`. An unterminated comment runs to the end of the
/// source, a plain string to the end of its line.
pub fn lex(src: &[char]) -> Vec<Token> {
    Lexer { c: src, i: 0 }.run(false)
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

struct Lexer<'a> {
    c: &'a [char],
    i: usize,
}

impl Lexer<'_> {
    /// Tokens up to the end of the source, or up to the `}` that closes the
    /// placeholder when `placeholder` (the `}` is consumed, not returned).
    fn run(&mut self, placeholder: bool) -> Vec<Token> {
        let c = self.c;
        let mut toks: Vec<Token> = Vec::new();
        let mut depth = 0usize;
        while self.i < c.len() {
            let start = self.i;
            let tok = match c[start] {
                w if w.is_whitespace() => {
                    self.i += 1;
                    continue;
                }
                '/' if c.get(start + 1) == Some(&'/') => {
                    self.i = c[start..]
                        .iter()
                        .position(|x| *x == '\n')
                        .map_or(c.len(), |p| start + p);
                    continue;
                }
                '/' if c.get(start + 1) == Some(&'*') => {
                    self.i = (start + 2..c.len().saturating_sub(1))
                        .find(|&k| c[k] == '*' && c[k + 1] == '/')
                        .map_or(c.len(), |k| k + 2);
                    continue;
                }
                '/' if starts_regex(&toks) => {
                    let (body, end) = regex_body(c, start);
                    self.i = end;
                    Tok::Regex(body)
                }
                q @ ('"' | '\'') => self.string(q),
                '`' => self.template(),
                w if is_ident(w) => {
                    let end = (start..c.len())
                        .find(|&k| !is_ident(c[k]))
                        .unwrap_or(c.len());
                    self.i = end;
                    Tok::Ident(c[start..end].iter().collect())
                }
                '}' if placeholder && depth == 0 => {
                    self.i += 1;
                    return toks;
                }
                w => {
                    match w {
                        '{' => depth += 1,
                        '}' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    self.i += 1;
                    Tok::Punct(w)
                }
            };
            toks.push(Token {
                tok,
                start,
                end: self.i,
            });
        }
        toks
    }

    /// The string opened by `quote` at `self.i`. It ends at a newline.
    fn string(&mut self, quote: char) -> Tok {
        let c = self.c;
        let mut text = String::new();
        let mut decoded = true;
        let mut j = self.i + 1;
        while j < c.len() {
            match c[j] {
                q if q == quote => {
                    self.i = j + 1;
                    return if decoded {
                        Tok::Str(text)
                    } else {
                        Tok::Broken(Vec::new())
                    };
                }
                '\n' => {
                    self.i = j;
                    return Tok::Broken(Vec::new());
                }
                '\\' => {
                    j = escape(c, j, &mut text).unwrap_or_else(|| {
                        decoded = false;
                        j + 2
                    });
                }
                ch => {
                    text.push(ch);
                    j += 1;
                }
            }
        }
        self.i = c.len();
        Tok::Broken(Vec::new())
    }

    /// The template literal at `self.i`, its placeholders lexed.
    fn template(&mut self) -> Tok {
        let c = self.c;
        let mut text = String::new();
        let mut parts = Vec::new();
        let mut decoded = true;
        self.i += 1;
        while self.i < c.len() {
            match c[self.i] {
                '`' => {
                    self.i += 1;
                    return match (decoded, parts.is_empty()) {
                        (false, _) => Tok::Broken(parts),
                        (true, true) => Tok::Str(text),
                        (true, false) => Tok::Template(text, parts),
                    };
                }
                '\\' => {
                    self.i = escape(c, self.i, &mut text).unwrap_or_else(|| {
                        decoded = false;
                        self.i + 2
                    });
                }
                '$' if c.get(self.i + 1) == Some(&'{') => {
                    self.i += 2;
                    text.push_str("{}");
                    parts.push(self.run(true));
                }
                ch => {
                    text.push(ch);
                    self.i += 1;
                }
            }
        }
        Tok::Broken(parts)
    }
}

/// Decodes the escape whose backslash is `c[j]` into `out`: `\n`, `\t`,
/// `\r`, `\0`, `\u{..}`, a line continuation (the next line's indent
/// dropped), else the char itself. The index past it, or None when it does
/// not decode.
fn escape(c: &[char], j: usize, out: &mut String) -> Option<usize> {
    match *c.get(j + 1)? {
        'n' => out.push('\n'),
        't' => out.push('\t'),
        'r' => out.push('\r'),
        '0' => out.push('\0'),
        '\n' => {
            return Some(
                (j + 2..c.len())
                    .find(|&k| !c[k].is_whitespace())
                    .unwrap_or(c.len()),
            );
        }
        'u' if c.get(j + 2) == Some(&'{') => {
            let end = c[j + 2..].iter().position(|x| *x == '}')? + j + 2;
            let hex: String = c[j + 3..end].iter().collect();
            out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            return Some(end + 1);
        }
        other => out.push(other),
    }
    Some(j + 2)
}

/// A `/` here opens a regex literal: it follows no value. A postfix `++`
/// or `--` and a `}` end a value (an object literal), so a `/` after them
/// divides. Not seen: a regex after `)` (`if (x) /a/.test(s)`) or after a
/// keyword other than `return`; no such line is in the folders the checks
/// lex, `web/` and the Android stream page
/// (`clients/android/app/src/main/assets/play`).
fn starts_regex(toks: &[Token]) -> bool {
    let n = toks.len();
    let step = n >= 2
        && matches!(
            (&toks[n - 2].tok, &toks[n - 1].tok),
            (Tok::Punct('+'), Tok::Punct('+')) | (Tok::Punct('-'), Tok::Punct('-'))
        );
    if step {
        return false;
    }
    match toks.last().map(|t| &t.tok) {
        None => true,
        Some(Tok::Punct(c)) => "(=!&|?{;[+-*<>%~^:,".contains(*c),
        Some(Tok::Ident(word)) => word == "return",
        _ => false,
    }
}

/// The text between the slashes of the regex at `i` and the index past it;
/// a `/` inside a class does not close it, a newline ends it.
fn regex_body(c: &[char], i: usize) -> (String, usize) {
    let mut j = i + 1;
    let mut class = false;
    while j < c.len() && c[j] != '\n' {
        match c[j] {
            '\\' => j += 1,
            '[' => class = true,
            ']' => class = false,
            '/' if !class => break,
            _ => {}
        }
        j += 1;
    }
    let end = j.min(c.len());
    (c[i + 1..end].iter().collect(), (end + 1).min(c.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        lex(&src.chars().collect::<Vec<_>>())
            .into_iter()
            .map(|t| t.tok)
            .collect()
    }

    fn s(text: &str) -> Tok {
        Tok::Str(text.to_owned())
    }

    fn id(text: &str) -> Tok {
        Tok::Ident(text.to_owned())
    }

    #[test]
    fn test_jslex_reads_literals_whole_and_decodes_escapes() {
        assert_eq!(
            kinds("t(\"a\\nb\", 'c\\'d', `e\\`f`) // t(\"x\")\n/* t(\"y\") */"),
            [
                id("t"),
                Tok::Punct('('),
                s("a\nb"),
                Tok::Punct(','),
                s("c'd"),
                Tok::Punct(','),
                s("e`f"),
                Tok::Punct(')'),
            ]
        );
        assert_eq!(kinds("\"\\u{41}b\""), [s("Ab")]);
        assert_eq!(kinds("\"a\\\n    b\""), [s("ab")]);
        assert_eq!(kinds("\"\\u{zz}\""), [Tok::Broken(Vec::new())]);
        assert_eq!(kinds("\"open\nx"), [Tok::Broken(Vec::new()), id("x")]);
    }

    #[test]
    fn test_jslex_lexes_template_placeholders() {
        let toks = kinds("`a/${f(\"}\", `x${y}`)}/b`");
        let [Tok::Template(text, parts)] = &toks[..] else {
            panic!("{toks:?}");
        };
        assert_eq!(text, "a/{}/b");
        let inner: Vec<Tok> = parts[0].iter().map(|t| t.tok.clone()).collect();
        assert_eq!(
            inner[..4],
            [id("f"), Tok::Punct('('), s("}"), Tok::Punct(',')]
        );
        assert!(
            matches!(&inner[4], Tok::Template(t, p) if t == "x{}" && p.len() == 1),
            "{inner:?}"
        );
        assert_eq!(inner[5], Tok::Punct(')'));
        // A broken template keeps its placeholders' tokens.
        for src in ["`a${f}b", "`\\u{zz}${f}`"] {
            let toks = kinds(src);
            let [Tok::Broken(parts)] = &toks[..] else {
                panic!("{src}: {toks:?}");
            };
            let inner: Vec<Tok> = parts[0].iter().map(|t| t.tok.clone()).collect();
            assert_eq!(inner, [id("f")], "{src}");
        }
    }

    #[test]
    fn test_jslex_tells_a_regex_from_a_division() {
        assert_eq!(
            kinds("x.replace(/\"/g, \"\")")[3..6],
            [Tok::Punct('('), Tok::Regex("\"".to_owned()), id("g")]
        );
        assert_eq!(kinds("return /a[/]b/")[1], Tok::Regex("a[/]b".to_owned()));
        for src in ["w / 2", "f(a) / 2", "i++ / n", "i-- / n", "{a: 1}\n/ n"] {
            assert!(
                !kinds(src).iter().any(|t| matches!(t, Tok::Regex(_))),
                "{src}"
            );
        }
    }

    #[test]
    fn test_jslex_tokens_know_their_source_place() {
        let src: Vec<char> = "t( key(a, b) )".chars().collect();
        let toks = lex(&src);
        let text = |t: &Token| src[t.start..t.end].iter().collect::<String>();
        assert_eq!(text(&toks[2]), "key");
        assert_eq!(toks.last().map(text).as_deref(), Some(")"));
    }
}
