//! What each surface offers, read from the tree. Every surface is read on
//! each run; a list that cannot be read is a failure.
//!
//! - web: an id is offered by an attribute `data-action="<id>"` in an
//!   `.html` file, or by the string literal `"data-action"` followed by `:`
//!   or `,` and a literal id in an `.mjs` or `.js` file
//!   (`el("button", {"data-action": "<id>"})`,
//!   `setAttribute("data-action", "<id>")`), in a template placeholder
//!   too. Comments do not count, nor does a computed id. A file of these
//!   kinds that cannot be read is a failure; a symlinked folder is not
//!   entered.
//! - tray: `crates/service/src/tray.rs`, the tray's entry table. Every
//!   string literal in it is an id the tray offers, so the file holds the
//!   table and nothing else.
//! - cli: `podstage __commands` (hidden from help) prints one line per node
//!   of the command tree, groups and leaves, words joined by one blank. It
//!   runs with `PODSTAGE_INSTANCE=dev` and the four XDG folders in a
//!   scratch folder, so it cannot touch an installed instance. A group is a
//!   printed path that another printed path extends by a word; groups and
//!   nodes with a word led by `__` need no action, every other path does.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cmd::walk::{self, Skip};
use crate::jslex::{self, Tok as JsTok};
use crate::rustlex::{Tok, lex};

pub const WEB_DIR: &str = "web";
pub const TRAY_TABLE: &str = "crates/service/src/tray.rs";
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

/// What a surface offers.
#[derive(Default)]
pub struct Found {
    /// Each id (web, tray) or command path (cli) and where it was
    /// found: a file under the root, or `podstage __commands`.
    pub keys: BTreeMap<String, String>,
    /// Keys no action has to name: cli groups and hidden helpers.
    pub exempt: BTreeSet<String>,
    /// Files that could not be read, one failure each.
    pub unreadable: Vec<String>,
}

/// What one surface offers.
pub enum Offered {
    Found(Found),
    /// The list could not be read; one failure says why.
    Unreadable(String),
}

/// What `surface` offers in the tree at `root`. `cli` lists the command
/// paths.
pub fn offered(
    root: &Path,
    surface: Surface,
    cli: &dyn Fn(&Path) -> Result<Vec<String>, String>,
) -> Offered {
    match surface {
        Surface::Web => web_ids(root),
        Surface::Tray => rust_table(root, TRAY_TABLE),
        Surface::Cli => match cli(root) {
            Ok(lines) => Offered::Found(command_tree(&lines)),
            Err(e) => Offered::Unreadable(format!("{CLI_LIST}: {e}")),
        },
    }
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
    match fs::read_to_string(root.join(rel)) {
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
fn web_ids(root: &Path) -> Offered {
    let linked = Skip {
        linked_folders: true,
        ..Skip::NOTHING
    };
    let files = match walk::files(&root.join(WEB_DIR), &["html", "mjs", "js"], linked) {
        Ok(files) => files,
        Err(e) => return Offered::Unreadable(e),
    };
    let mut found = Found::default();
    for path in files {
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
    Offered::Found(found)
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

/// The ids of `"data-action": "<id>"` and `"data-action", "<id>"`, in
/// template placeholders too.
pub fn js_ids(src: &str) -> Vec<String> {
    let mut ids = Vec::new();
    ids_in(&jslex::lex(&src.chars().collect::<Vec<_>>()), &mut ids);
    ids
}

fn ids_in(toks: &[jslex::Token], ids: &mut Vec<String>) {
    for w in toks.windows(3) {
        if let [JsTok::Str(key), JsTok::Punct(':' | ','), JsTok::Str(id)] =
            [&w[0].tok, &w[1].tok, &w[2].tok]
            && key == ATTR
        {
            ids.push(id.clone());
        }
    }
    for t in toks {
        if let JsTok::Template(_, parts) | JsTok::Broken(parts) = &t.tok {
            for part in parts {
                ids_in(part, ids);
            }
        }
    }
}
