//! What each surface offers, read from the tree. A surface is checked once
//! its marker path exists; until then it is skipped with one notice (one
//! failure under `--final`).
//!
//! - web: no marker, `web/` is always checked. An id is offered by an
//!   attribute `data-action="<id>"` in an `.html` file, or by the string
//!   literal `"data-action"` followed by `:` or `,` and a literal id in an
//!   `.mjs` or `.js` file (`el("button", {"data-action": "<id>"})`,
//!   `setAttribute("data-action", "<id>")`). Comments do not count, nor
//!   does a computed id. A file of these kinds that cannot be read is a
//!   failure; a symlinked folder is not entered.
//! - tray: `crates/service/src/tray.rs`, the tray's entry table. Every
//!   string literal in it is an id the tray offers, so the file holds the
//!   table and nothing else.
//! - cli: the folder `crates/cli/src/cmd`. `podstage __commands` (hidden
//!   from help) prints one line per node of the command tree, groups and
//!   leaves, words joined by one blank. It runs with `PODSTAGE_INSTANCE=dev`
//!   and the four XDG folders in a scratch folder, so it cannot touch an
//!   installed instance. A group is a printed path that another printed
//!   path extends by a word; groups and nodes with a word led by `__` need
//!   no action, every other path does.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::rustlex::{Tok, lex};

pub const WEB_DIR: &str = "web";
pub const TRAY_TABLE: &str = "crates/service/src/tray.rs";
pub const CLI_MARKER: &str = "crates/cli/src/cmd";
pub const CLI_LIST: &str = "podstage __commands";

/// The front ends an action may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Surface {
    Web,
    Cli,
    Tray,
}

impl Surface {
    pub const ALL: [Surface; 3] = [Surface::Web, Surface::Cli, Surface::Tray];

    pub fn name(self) -> &'static str {
        match self {
            Surface::Web => "web",
            Surface::Cli => "cli",
            Surface::Tray => "tray",
        }
    }

    pub fn parse(name: &str) -> Option<Surface> {
        Surface::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// What a surface that exists offers.
#[derive(Default)]
pub struct Found {
    /// Each id (web, tray) or command path (cli) and where it was
    /// found: a file under the root, or `podstage __commands`.
    pub keys: BTreeMap<String, String>,
    /// Keys no action has to name: cli groups and hidden helpers.
    pub exempt: BTreeSet<String>,
    /// Files and folders that could not be read, one failure each.
    pub unreadable: Vec<String>,
}

/// What one surface offers.
pub enum Offered {
    /// Not built yet: the marker path that turns the check on.
    Skipped(String),
    Found(Found),
    /// The list could not be read; one failure says why.
    Unreadable(String),
}

/// What `surface` offers in the tree at `root`. `cli` lists the command
/// paths and runs only when the cli marker exists.
pub fn offered(
    root: &Path,
    surface: Surface,
    cli: &dyn Fn(&Path) -> Result<Vec<String>, String>,
) -> Offered {
    match surface {
        Surface::Web => Offered::Found(web_ids(root)),
        Surface::Tray => rust_table(root, TRAY_TABLE),
        Surface::Cli if !root.join(CLI_MARKER).is_dir() => {
            Offered::Skipped(format!("{CLI_MARKER}/"))
        }
        Surface::Cli => match cli(root) {
            Ok(lines) => Offered::Found(command_tree(&lines)),
            Err(e) => Offered::Unreadable(format!("{CLI_LIST}: {e}")),
        },
    }
}

/// What a skipped surface waits for, for its notice.
pub fn waits_for(surface: Surface, marker: &str) -> String {
    let what = match surface {
        Surface::Tray => " (the tray's entry table)",
        Surface::Web | Surface::Cli => "",
    };
    format!("{marker}{what}")
}

/// Where a missing key of `surface` was looked for, for the failure line.
pub fn looked_in(surface: Surface, key: &str) -> String {
    match surface {
        Surface::Web => format!("no data-action=\"{key}\" under {WEB_DIR}/"),
        Surface::Tray => format!("not in the tray's entry table {TRAY_TABLE}"),
        Surface::Cli => format!("command \"{key}\" not in {CLI_LIST}"),
    }
}

/// The command paths with the groups and hidden helpers set apart.
fn command_tree(lines: &[String]) -> Found {
    let paths: BTreeSet<String> = lines
        .iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    let exempt = paths
        .iter()
        .filter(|p| {
            p.split(' ').any(|w| w.starts_with("__"))
                || paths.iter().any(|q| q.starts_with(&format!("{p} ")))
        })
        .cloned()
        .collect();
    Found {
        keys: paths
            .into_iter()
            .map(|p| (p, CLI_LIST.to_owned()))
            .collect(),
        exempt,
        unreadable: Vec::new(),
    }
}

/// The command paths `podstage __commands` prints, built and run by cargo
/// from `root` as the instance `dev` with scratch XDG folders.
pub fn cli_commands(root: &Path) -> Result<Vec<String>, String> {
    let scratch = Scratch::new()?;
    let mut cmd = Command::new("cargo");
    cmd.args(["run", "--quiet", "--package", "podstage-cli"])
        .args(["--bin", "podstage", "--", "__commands"])
        .current_dir(root)
        .env("PODSTAGE_INSTANCE", "dev");
    for (var, sub) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        let dir = scratch.0.join(sub);
        fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        cmd.env(var, dir);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("cannot start cargo: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("exited with {}: {}", out.status, err.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}

/// A scratch folder for one run, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, String> {
        let dir = std::env::temp_dir().join(format!("podstage-surface-xdg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rust_table(root: &Path, rel: &str) -> Offered {
    let path = root.join(rel);
    if !path.is_file() {
        return Offered::Skipped(rel.to_owned());
    }
    match fs::read_to_string(&path) {
        Ok(src) => Offered::Found(Found {
            keys: lex(&src)
                .into_iter()
                .filter_map(|t| match t.tok {
                    Tok::Str(s) => Some((s, rel.to_owned())),
                    _ => None,
                })
                .collect(),
            ..Found::default()
        }),
        Err(e) => Offered::Unreadable(format!("cannot read {rel}: {e}")),
    }
}

/// The ids every `.html`, `.mjs` and `.js` file under `web/` offers, each
/// with the first file that carries it.
fn web_ids(root: &Path) -> Found {
    let mut found = Found::default();
    for path in files_under(&root.join(WEB_DIR), &mut found.unreadable) {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let scan: fn(&str) -> Vec<String> = match path.extension().and_then(|e| e.to_str()) {
            Some("html") => html_ids,
            Some("mjs" | "js") => js_ids,
            _ => continue,
        };
        match fs::read_to_string(&path) {
            Ok(src) => {
                for id in scan(&src) {
                    found.keys.entry(id).or_insert_with(|| rel.clone());
                }
            }
            Err(e) => found.unreadable.push(format!("cannot read {rel}: {e}")),
        }
    }
    found
}

/// Files under `dir`, sorted; none for a missing folder. A folder that
/// cannot be listed lands in `unreadable`; a symlinked folder is skipped.
fn files_under(dir: &Path, unreadable: &mut Vec<String>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return out;
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = match fs::read_dir(&d) {
            Ok(entries) => entries,
            Err(e) => {
                unreadable.push(format!("cannot list {}: {e}", d.display()));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    unreadable.push(format!("cannot list {}: {e}", d.display()));
                    continue;
                }
            };
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(t) if t.is_symlink() && path.is_dir() => {}
                Ok(_) => out.push(path),
                Err(e) => unreadable.push(format!("cannot read {}: {e}", path.display())),
            }
        }
    }
    out.sort();
    out
}

const ATTR: &str = "data-action";

/// The quoted values of `data-action` attributes outside `<!-- -->`.
pub fn html_ids(src: &str) -> Vec<String> {
    let mut text = String::new();
    let mut rest = src;
    while let Some(start) = rest.find("<!--") {
        text.push_str(&rest[..start]);
        rest = rest[start..]
            .find("-->")
            .map_or("", |end| &rest[start + end + 3..]);
    }
    text.push_str(rest);

    let mut ids = Vec::new();
    let mut at = 0;
    while let Some(pos) = text[at..].find(ATTR).map(|p| at + p) {
        at = pos + ATTR.len();
        if !text[..pos].ends_with(char::is_whitespace) {
            continue;
        }
        let Some(value) = text[at..].trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let Some(quote) = value.chars().next().filter(|q| matches!(q, '"' | '\'')) else {
            continue;
        };
        if let Some(end) = value[1..].find(quote) {
            ids.push(value[1..1 + end].to_owned());
        }
    }
    ids
}

/// A token of JavaScript as far as the web scans need it.
#[derive(Debug, PartialEq)]
pub enum Js {
    /// A string or a template literal without `${`, as its text.
    Lit(String),
    /// A template literal with `${..}`, each placeholder as `{}`.
    Template(String),
    /// `:` or `,`.
    Sep,
    /// Any other char; whitespace and comments are dropped.
    Other(char),
    /// A string that ends without its quote.
    Broken,
    /// A regex literal that holds a quote or `//`. The scans read no regex
    /// as such, so the web check refuses it.
    Regex,
}

/// The ids of `"data-action": "<id>"` and `"data-action", "<id>"`.
pub fn js_ids(src: &str) -> Vec<String> {
    let toks = js_tokens(&src.chars().collect::<Vec<_>>());
    toks.windows(3)
        .filter_map(|w| match w {
            [Js::Lit(key), Js::Sep, Js::Lit(id)] if key == ATTR => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// The tokens of JavaScript source.
pub fn js_tokens(c: &[char]) -> Vec<Js> {
    let mut toks = Vec::new();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                i = (i + 2..c.len().saturating_sub(1))
                    .find(|&k| c[k] == '*' && c[k + 1] == '/')
                    .map_or(c.len(), |k| k + 2);
            }
            '/' if starts_regex(&toks) => {
                let (body, end) = regex_body(c, i);
                if body.contains(['"', '\'', '`']) || body.contains("//") {
                    toks.push(Js::Regex);
                } else {
                    toks.push(Js::Other('/'));
                }
                i = end;
            }
            q @ ('"' | '\'' | '`') => {
                let (tok, end) = js_literal(c, i, q);
                toks.push(tok);
                i = end;
            }
            ':' | ',' => {
                toks.push(Js::Sep);
                i += 1;
            }
            w if w.is_whitespace() => i += 1,
            w => {
                toks.push(Js::Other(w));
                i += 1;
            }
        }
    }
    toks
}

/// A `/` here opens a regex literal: it follows no value. A postfix `++`
/// or `--` and a `}` end a value (an object literal), so a `/` after them
/// divides. Either misreading can hide code from the scans, silently: a
/// division read as a regex swallows the rest of its line, and a regex
/// read as a division lets a quote in it open a string. Not seen: a regex
/// after `)` (`if (x) /a/.test(s)`) or after a keyword other than
/// `return`; no such line is in `web/js`.
fn starts_regex(toks: &[Js]) -> bool {
    let n = toks.len();
    let step = n >= 2
        && matches!(
            (&toks[n - 2], &toks[n - 1]),
            (Js::Other('+'), Js::Other('+')) | (Js::Other('-'), Js::Other('-'))
        );
    if step {
        return false;
    }
    match toks.last() {
        None | Some(Js::Sep) => true,
        Some(Js::Other(c)) if "(=!&|?{;[+-*<>%~^".contains(*c) => true,
        // `return /x/`.
        Some(Js::Other('n')) => {
            let tail: String = toks
                .iter()
                .rev()
                .take(6)
                .filter_map(|t| match t {
                    Js::Other(c) => Some(*c),
                    _ => None,
                })
                .collect();
            tail == "nruter"
        }
        _ => false,
    }
}

/// The text between the slashes of the regex at `i` and the index past it;
/// a `/` inside a class does not close it.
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

/// The literal opened by `quote` at `i` and the index past it. A plain
/// string ends at a newline.
fn js_literal(c: &[char], i: usize, quote: char) -> (Js, usize) {
    let mut text = String::new();
    let mut computed = false;
    let mut j = i + 1;
    while j < c.len() {
        match c[j] {
            q if q == quote => {
                let tok = if computed {
                    Js::Template(text)
                } else {
                    Js::Lit(text)
                };
                return (tok, j + 1);
            }
            '\n' if quote != '`' => return (Js::Broken, j),
            '\\' => {
                if let Some(next) = c.get(j + 1) {
                    text.push(*next);
                }
                j += 2;
                continue;
            }
            '$' if quote == '`' && c.get(j + 1) == Some(&'{') => {
                computed = true;
                text.push_str("{}");
                let mut depth = 1;
                j += 2;
                while j < c.len() && depth > 0 {
                    match c[j] {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                continue;
            }
            ch => text.push(ch),
        }
        j += 1;
    }
    (Js::Broken, c.len())
}
