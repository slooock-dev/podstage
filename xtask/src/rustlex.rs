//! A plain scanner of Rust source for the source checks: tokens with the
//! line they start on. Comments and whitespace are dropped; a string, raw
//! string, byte, char or number literal is one token, so text inside it is
//! never read as code. Not a full lexer: punctuation other than `::` comes
//! one char at a time, a number is its digits and identifier chars (`1.5`
//! is three tokens), and a raw identifier `r#name` is the ident `name`.

/// One token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    /// An identifier or keyword.
    Ident(String),
    /// `::`
    PathSep,
    /// Any other punctuation char, one at a time.
    Punct(char),
    /// A string literal of any kind (plain, raw, byte, C), as its value:
    /// escapes decoded, raw strings verbatim.
    Str(String),
    /// A char, byte or number literal.
    Lit,
    /// A lifetime or a loop label, without its quote.
    Lifetime(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub tok: Tok,
    /// 1-based line of the token's first char.
    pub line: usize,
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The tokens of `src`. Unterminated literals and comments run to the end
/// of the source.
pub fn lex(src: &str) -> Vec<Token> {
    let c: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < c.len() {
        let start = i;
        let tok = match c[i] {
            w if w.is_whitespace() => {
                i += 1;
                None
            }
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                None
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                i = block_comment_end(&c, i);
                None
            }
            '"' => {
                let (value, end) = string(&c, i);
                i = end;
                Some(Tok::Str(value))
            }
            '\'' => {
                let (tok, end) = quote(&c, i);
                i = end;
                Some(tok)
            }
            ':' if c.get(i + 1) == Some(&':') => {
                i += 2;
                Some(Tok::PathSep)
            }
            d if d.is_ascii_digit() => {
                while i < c.len() && is_ident(c[i]) {
                    i += 1;
                }
                Some(Tok::Lit)
            }
            a if is_ident(a) => {
                while i < c.len() && is_ident(c[i]) {
                    i += 1;
                }
                let (tok, end) = word(&c, start, i);
                i = end;
                Some(tok)
            }
            p => {
                i += 1;
                Some(Tok::Punct(p))
            }
        };
        if let Some(tok) = tok {
            toks.push(Token { tok, line });
        }
        line += c[start..i.min(c.len())]
            .iter()
            .filter(|x| **x == '\n')
            .count();
    }
    toks
}

/// Past a `/* */` comment at `i`; comments nest.
fn block_comment_end(c: &[char], mut i: usize) -> usize {
    let mut depth = 0;
    while i < c.len() {
        if c[i] == '/' && c.get(i + 1) == Some(&'*') {
            depth += 1;
            i += 2;
        } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                break;
            }
        } else {
            i += 1;
        }
    }
    i
}

/// The token at a `'` at `i` and the index after it: a char literal or a
/// lifetime.
fn quote(c: &[char], i: usize) -> (Tok, usize) {
    if c.get(i + 1) == Some(&'\\') {
        // An escaped char: the quote at i, the backslash at i + 1, the
        // escaped char at i + 2. The search for the closing quote starts
        // at i + 3, past the escaped char, which may be a quote itself
        // (`'\''`); a longer escape (`'\u{1F600}'`) runs on to it.
        let mut j = i + 3;
        while j < c.len() && c[j] != '\'' {
            j += 1;
        }
        (Tok::Lit, j + 1)
    } else if c.get(i + 2) == Some(&'\'') {
        // One plain char between quotes at i and i + 2, which may be a
        // double quote (`'"'`). Checked before the lifetime: `'a'` is a
        // char, `'a` a lifetime.
        (Tok::Lit, i + 3)
    } else {
        let mut j = i + 1;
        while j < c.len() && is_ident(c[j]) {
            j += 1;
        }
        (Tok::Lifetime(c[i + 1..j].iter().collect()), j)
    }
}

/// The token for the identifier chars `c[start..end]`, which may be the
/// prefix of a literal (`r"`, `r#"`, `b"`, `br"`, `c"`, `cr"`, `b'`) or of
/// a raw identifier (`r#name`); and the index after it.
fn word(c: &[char], start: usize, end: usize) -> (Tok, usize) {
    let w: String = c[start..end].iter().collect();
    let next = c.get(end).copied();
    if matches!(w.as_str(), "r" | "br" | "cr") && matches!(next, Some('"' | '#')) {
        let mut j = end;
        while c.get(j) == Some(&'#') {
            j += 1;
        }
        if c.get(j) == Some(&'"') {
            let (value, after) = raw_string(c, j, j - end);
            return (Tok::Str(value), after);
        }
        let mut k = j;
        while k < c.len() && is_ident(c[k]) {
            k += 1;
        }
        if w == "r" && j == end + 1 && k > j {
            return (Tok::Ident(c[j..k].iter().collect()), k);
        }
    } else if matches!(w.as_str(), "b" | "c") && next == Some('"') {
        let (value, after) = string(c, end);
        return (Tok::Str(value), after);
    } else if w == "b" && next == Some('\'') {
        return quote(c, end);
    }
    (Tok::Ident(w), end)
}

/// The value of a `"..."` literal at `i`, escapes decoded, and the index
/// after it. `\` + newline skips the newline and the whitespace after it.
fn string(c: &[char], i: usize) -> (String, usize) {
    let mut out = String::new();
    let mut j = i + 1;
    while j < c.len() {
        match c[j] {
            '"' => return (out, j + 1),
            '\\' => j = escape(c, j, &mut out),
            ch => {
                out.push(ch);
                j += 1;
            }
        }
    }
    (out, j)
}

/// Decodes the escape whose backslash is at `j` into `out`; the index
/// after it.
fn escape(c: &[char], j: usize, out: &mut String) -> usize {
    let hex = |from: usize, to: usize| {
        let digits: String = c[from.min(c.len())..to.min(c.len())].iter().collect();
        u32::from_str_radix(&digits, 16)
            .ok()
            .and_then(char::from_u32)
    };
    match c.get(j + 1) {
        None => j + 1,
        Some('n') => {
            out.push('\n');
            j + 2
        }
        Some('t') => {
            out.push('\t');
            j + 2
        }
        Some('r') => {
            out.push('\r');
            j + 2
        }
        Some('0') => {
            out.push('\0');
            j + 2
        }
        Some('x') => {
            out.extend(hex(j + 2, j + 4));
            j + 4
        }
        Some('u') if c.get(j + 2) == Some(&'{') => {
            let close = c[j..]
                .iter()
                .position(|x| *x == '}')
                .map_or(c.len(), |p| j + p);
            out.extend(hex(j + 3, close));
            close + 1
        }
        Some('\n') => {
            let mut k = j + 2;
            while k < c.len() && c[k].is_whitespace() {
                k += 1;
            }
            k
        }
        // `\\`, `\'`, `\"`.
        Some(other) => {
            out.push(*other);
            j + 2
        }
    }
}

/// The value of a raw string whose opening quote is at `quote`, closed by
/// `"` and `hashes` times `#`, and the index after it.
fn raw_string(c: &[char], quote: usize, hashes: usize) -> (String, usize) {
    let mut j = quote + 1;
    while j < c.len() {
        if c[j] == '"' && (1..=hashes).all(|n| c.get(j + n) == Some(&'#')) {
            return (c[quote + 1..j].iter().collect(), j + 1 + hashes);
        }
        j += 1;
    }
    (c[quote + 1..].iter().collect(), j)
}

/// The string literals that are a whole argument of every call `name!(..)`
/// (also `[..]` and `{..}`) in `tokens`, with their lines, in source order.
/// A literal inside a nested group, or part of a larger expression
/// (`"a" + x`), is not an argument of its own.
pub fn macro_string_args(tokens: &[Token], name: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for (i, w) in tokens.windows(3).enumerate() {
        let [Tok::Ident(n), Tok::Punct('!'), Tok::Punct('(' | '[' | '{')] =
            [&w[0].tok, &w[1].tok, &w[2].tok]
        else {
            continue;
        };
        if n != name {
            continue;
        }
        let mut depth = 0usize;
        for k in i + 3..tokens.len() {
            match &tokens[k].tok {
                Tok::Punct('(' | '[' | '{') => depth += 1,
                Tok::Punct(')' | ']' | '}') if depth == 0 => break,
                Tok::Punct(')' | ']' | '}') => depth -= 1,
                // At depth 0 a preceding comma or the group's opening
                // delimiter starts an argument, a following comma or the
                // closing delimiter ends it.
                Tok::Str(v) if depth == 0 => {
                    let starts = matches!(&tokens[k - 1].tok, Tok::Punct(',')) || k == i + 3;
                    let ends = matches!(
                        tokens.get(k + 1).map(|t| &t.tok),
                        Some(Tok::Punct(',' | ')' | ']' | '}'))
                    );
                    if starts && ends {
                        out.push((v.clone(), tokens[k].line));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        lex(src).into_iter().map(|t| t.tok).collect()
    }

    fn id(s: &str) -> Tok {
        Tok::Ident(s.into())
    }

    fn s(v: &str) -> Tok {
        Tok::Str(v.into())
    }

    #[test]
    fn test_rustlex_skips_comments_and_reads_literals_whole() {
        // Comments, nested ones included, leave no token.
        assert_eq!(kinds("a // b::c\n/* d /* e */ f */ g"), [id("a"), id("g")]);
        // Strings: escapes decoded, a continued line joined, raw verbatim.
        assert_eq!(
            kinds(
                r###""x\"y\n\x41\u{e9}" "a \
                     b" r"c\n" r##"d"#e"## b"f" br#"g"# c"h""###
            ),
            [
                s("x\"y\nA\u{e9}"),
                s("a b"),
                s("c\\n"),
                s("d\"#e"),
                s("f"),
                s("g"),
                s("h")
            ]
        );
        // Chars, escaped ones and quotes among them, and byte chars.
        assert_eq!(
            kinds(r#"'a' '"' '\'' '\\' '\u{1F600}' b'x' b'\'' x"#),
            [
                Tok::Lit,
                Tok::Lit,
                Tok::Lit,
                Tok::Lit,
                Tok::Lit,
                Tok::Lit,
                Tok::Lit,
                id("x")
            ]
        );
        // Lifetimes and labels; a char right after a lifetime.
        assert_eq!(
            kinds("<'a>(x: &'a str) 'outer: loop {} ('b', 'c')"),
            [
                Tok::Punct('<'),
                Tok::Lifetime("a".into()),
                Tok::Punct('>'),
                Tok::Punct('('),
                id("x"),
                Tok::Punct(':'),
                Tok::Punct('&'),
                Tok::Lifetime("a".into()),
                id("str"),
                Tok::Punct(')'),
                Tok::Lifetime("outer".into()),
                Tok::Punct(':'),
                id("loop"),
                Tok::Punct('{'),
                Tok::Punct('}'),
                Tok::Punct('('),
                Tok::Lit,
                Tok::Punct(','),
                Tok::Lit,
                Tok::Punct(')')
            ]
        );
        // Paths, raw identifiers, numbers.
        assert_eq!(
            kinds("crate::r#type 0x1F_u8 r"),
            [id("crate"), Tok::PathSep, id("type"), Tok::Lit, id("r")]
        );
    }

    #[test]
    fn test_rustlex_counts_lines_across_multiline_tokens() {
        let src = "a\n/* one\ntwo */ b \"x\ny\" c\nr#\"\n\"# d\n'\\n' e";
        let lines: Vec<(Tok, usize)> = lex(src).into_iter().map(|t| (t.tok, t.line)).collect();
        assert_eq!(
            lines,
            [
                (id("a"), 1),
                (id("b"), 3),
                (s("x\ny"), 3),
                (id("c"), 4),
                (s("\n"), 5),
                (id("d"), 6),
                (Tok::Lit, 7),
                (id("e"), 7)
            ]
        );
    }

    #[test]
    fn test_macro_string_args_takes_whole_literal_arguments() {
        let src = "covers!(\"F-1\", \"R-2\",\n \"R-3\");\n\
                   tr_key!(\"a\" + x); other!(\"o\"); covers![\"B\"]; covers!{ f(\"n\"), \"C\" }\n\
                   // covers!(\"c\")\nlet s = \"covers!(\\\"s\\\")\"; covers!(x, \"D\", y);";
        let got = macro_string_args(&lex(src), "covers");
        let want: Vec<(String, usize)> = [
            ("F-1", 1),
            ("R-2", 1),
            ("R-3", 2),
            ("B", 3),
            ("C", 3),
            ("D", 5),
        ]
        .iter()
        .map(|(v, l)| (v.to_string(), *l))
        .collect();
        assert_eq!(got, want);
        assert_eq!(macro_string_args(&lex(src), "tr_key"), []);
        assert_eq!(macro_string_args(&lex("tr_key!(\"k\")"), "tr_key").len(), 1);
    }

    #[test]
    fn test_macro_string_args_sees_a_path_qualified_call() {
        let src = "podstage_testkit::covers!(\"F-1\", \"R-2\");\n\
                   crate::covers![\"B\"]; ::podstage_testkit::covers!{ \"C\" }";
        let got: Vec<(String, usize)> = macro_string_args(&lex(src), "covers");
        let ids: Vec<&str> = got.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(ids, ["F-1", "R-2", "B", "C"]);
        assert_eq!(got[2].1, 2);
    }
}
