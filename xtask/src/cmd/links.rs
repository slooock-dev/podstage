//! `cargo xtask links`: the relative links of the docs resolve.
//!
//! README.md, CONTRIBUTING.md, CHANGELOG.md and docs/*.md link each other by
//! path and heading. A moved file or a renamed heading breaks a link
//! silently, so every relative target must exist, and the `#anchor` of a
//! Markdown target must name a heading of it by GitHub's rules (lowercase,
//! spaces to `-`, punctuation dropped, `-1`, `-2` for repeats) or an explicit
//! `id`. URLs with a scheme are not fetched. Code blocks and code spans hold
//! no links.

use super::embedded::normalize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// The pages outside `docs/`.
const ROOT_PAGES: &[&str] = &["README.md", "CONTRIBUTING.md", "CHANGELOG.md"];

/// Pages that GitHub also shows on the front page of the repository. It looks
/// in `docs/` for them too, but resolves their relative links from the root
/// there, where every one of them is dead.
const FRONT_PAGES: &[&str] = &["security.md", "contributing.md", "code_of_conduct.md"];

/// `cargo xtask links [--root PATH]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let root = super::root_arg(args)?;
    let findings = check(&root)?;
    for finding in &findings {
        eprintln!("{finding}");
    }
    match findings.len() {
        0 => Ok(()),
        n => Err(format!("links: {n} broken link(s)")),
    }
}

/// One `file:line: target: reason` per link that does not resolve.
fn check(root: &Path) -> Result<Vec<String>, String> {
    let mut pages: Vec<String> = ROOT_PAGES.iter().map(|p| (*p).to_owned()).collect();
    pages.extend(docs_pages(root)?);
    let mut anchors = BTreeMap::new();
    let mut findings = Vec::new();
    for page in &pages {
        let name = page.strip_prefix("docs/").unwrap_or("");
        if FRONT_PAGES.contains(&name.to_lowercase().as_str()) {
            findings.push(format!(
                "{page}:1: {name}: GitHub also shows a page of this name on the front page, where its \
                 links start at the root"
            ));
        }
        let text = mask_code_spans(&without_fences(&read(root, page)?));
        for (target, line) in targets(&text) {
            if let Some(reason) = broken(root, page, &target, &mut anchors)? {
                findings.push(format!("{page}:{line}: {target}: {reason}"));
            }
        }
    }
    Ok(findings)
}

fn read(root: &Path, page: &str) -> Result<String, String> {
    fs::read_to_string(root.join(page)).map_err(|e| format!("{page}: {e}"))
}

fn docs_pages(root: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(root.join("docs")).map_err(|e| format!("docs: {e}"))? {
        let name = entry.map_err(|e| format!("docs: {e}"))?.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".md") {
            out.push(format!("docs/{name}"));
        }
    }
    out.sort();
    Ok(out)
}

/// Why `target`, written in `page`, does not resolve. `anchors` keeps the
/// anchors of the pages read so far.
fn broken(
    root: &Path,
    page: &str,
    target: &str,
    anchors: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<Option<&'static str>, String> {
    // A scheme: a `:` before any path or anchor character.
    let head = target.split(['/', '#']).next().unwrap_or("");
    if head.contains(':') || target.starts_with("//") {
        return Ok(None);
    }
    let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
    let file = if path.is_empty() {
        page.to_owned()
    } else {
        // A leading `/` is the repository root.
        let joined = match path.strip_prefix('/') {
            Some(rest) => PathBuf::from(rest),
            None => Path::new(page).parent().unwrap_or(Path::new("")).join(path),
        };
        match normalize(&joined) {
            Some(file) => file,
            None => return Ok(Some("leaves the tree")),
        }
    };
    if !root.join(&file).exists() {
        return Ok(Some("no such file"));
    }
    if anchor.is_empty() || !file.ends_with(".md") {
        return Ok(None);
    }
    if !anchors.contains_key(&file) {
        let found = anchors_of(&read(root, &file)?);
        anchors.insert(file.clone(), found);
    }
    Ok((!anchors[&file].contains(anchor)).then_some("no such heading"))
}

/// The text with the lines of fenced code blocks left empty.
fn without_fences(text: &str) -> String {
    let mut fence: Option<(char, usize)> = None;
    let mut out = String::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |m| trimmed.chars().take_while(|c| *c == m).count());
        match fence {
            Some((open, length)) => {
                let closes = mark == Some(open)
                    && run >= length
                    && trimmed.trim_start_matches(open).trim().is_empty();
                if closes {
                    fence = None;
                }
            }
            None if run >= 3 => fence = mark.map(|m| (m, run)),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// The text with every code span blanked, its line breaks kept. A span ends
/// at the next backtick run of the same length in its paragraph.
fn mask_code_spans(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let run_at = |b: &[u8], at: usize| b[at..].iter().take_while(|c| **c == b'`').count();
    let mut at = 0;
    while at < bytes.len() {
        let open = run_at(&bytes, at);
        if open == 0 {
            at += 1;
            continue;
        }
        let mut close = at + open;
        let mut end = None;
        while close < bytes.len() && !bytes[close..].starts_with(b"\n\n") {
            match run_at(&bytes, close) {
                0 => close += 1,
                n if n == open => {
                    end = Some(close + n);
                    break;
                }
                n => close += n,
            }
        }
        match end {
            Some(end) => {
                for byte in &mut bytes[at..end] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                at = end;
            }
            None => at += open,
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Every link target of the masked text with its line: inline links and
/// images, reference definitions, `href` and `src`.
fn targets(text: &str) -> Vec<(String, usize)> {
    let line_of = |at: usize| text[..at].matches('\n').count() + 1;
    let mut out = Vec::new();
    for (at, open) in text.match_indices("](") {
        let rest = text[at + open.len()..].trim_start();
        let target = match rest.strip_prefix('<') {
            Some(inner) => inner.split('>').next().unwrap_or(""),
            None => bare_target(rest),
        };
        out.push((target.to_owned(), line_of(at)));
    }
    for attribute in ["href=\"", "src=\""] {
        for (at, found) in text.match_indices(attribute) {
            let value = text[at + found.len()..].split('"').next().unwrap_or("");
            out.push((value.to_owned(), line_of(at)));
        }
    }
    for (i, line) in text.lines().enumerate() {
        let definition = line.trim_start().strip_prefix('[');
        let Some((label, rest)) = definition.and_then(|l| l.split_once("]:")) else {
            continue;
        };
        if let Some(target) = rest.split_whitespace().next()
            && !label.starts_with('^')
        {
            out.push((target.to_owned(), i + 1));
        }
    }
    out.retain(|(target, _)| !target.is_empty());
    out.sort_by_key(|(_, line)| *line);
    out
}

/// The target at the start of `text`: up to a space or the `)` that closes
/// the link.
fn bare_target(text: &str) -> &str {
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' => return &text[..at],
            c if c.is_whitespace() => return &text[..at],
            _ => {}
        }
    }
    text
}

/// The anchors of a Markdown page: one per `#` heading and per explicit `id`.
fn anchors_of(text: &str) -> BTreeSet<String> {
    let text = without_fences(text);
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let level = line.chars().take_while(|c| *c == '#').count();
        let Some(heading) = line[level..].strip_prefix(' ') else {
            continue;
        };
        if level == 0 || level > 6 {
            continue;
        }
        let slug = slug(heading.trim());
        let mut anchor = slug.clone();
        let mut n = 0;
        while !out.insert(anchor.clone()) {
            n += 1;
            anchor = format!("{slug}-{n}");
        }
    }
    let masked = mask_code_spans(&text);
    for (at, found) in masked.match_indices("id=\"") {
        let value = masked[at + found.len()..].split('"').next().unwrap_or("");
        out.insert(value.to_owned());
    }
    out
}

/// GitHub's anchor of a heading: its rendered text, lowercase, punctuation
/// dropped, spaces to `-`.
fn slug(heading: &str) -> String {
    let mut shown = String::new();
    // Odd pieces are code spans: shown as written.
    for (i, piece) in heading.split('`').enumerate() {
        if i % 2 == 1 {
            shown.push_str(piece);
            continue;
        }
        // Outside them, a link's target and HTML tags are not shown.
        let mut rest = piece;
        while let Some(at) = rest.find(['<', ']']) {
            let (keep, tail) = rest.split_at(at);
            shown.push_str(keep);
            let end = if tail.starts_with('<') {
                tail.find('>')
            } else if tail.starts_with("](") {
                tail.find(')')
            } else {
                None
            };
            rest = &tail[end.unwrap_or(0) + 1..];
        }
        shown.push_str(rest);
    }
    shown
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::check;

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A tree with the three root pages and one docs page.
    fn scratch(readme: &str, page: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "README.md", readme);
        write(root, "CONTRIBUTING.md", "# Contributing\n");
        write(root, "CHANGELOG.md", "# Changelog\n");
        write(root, "docs/page.md", page);
        write(root, "docs/images/shot.png", "png");
        dir
    }

    #[test]
    fn test_broken_file_link_fails_with_file_and_line() {
        let dir = scratch(
            "# Top\n\n[ok](docs/page.md) [gone](docs/gone.md)\n",
            "# Page\n\n![shot](images/shot.png)\n<img src=\"images/none.png\">\n[up](../README.md)\n\
             [out](../../x.md)\n\n[ref]: missing.md\n",
        );
        assert_eq!(
            check(dir.path()).unwrap(),
            [
                "README.md:3: docs/gone.md: no such file",
                "docs/page.md:4: images/none.png: no such file",
                "docs/page.md:6: ../../x.md: leaves the tree",
                "docs/page.md:8: missing.md: no such file",
            ]
        );
    }

    /// Every link of such a page works under docs/ and is dead on the front page.
    #[test]
    fn test_a_docs_page_github_lifts_to_the_front_page_fails() {
        let dir = scratch("# Top\n", "# Page\n");
        write(
            dir.path(),
            "docs/Security.md",
            "# Security\n\n[ok](page.md)\n",
        );
        write(dir.path(), "docs/security-guide.md", "# Security\n");
        assert_eq!(
            check(dir.path()).unwrap(),
            [
                "docs/Security.md:1: Security.md: GitHub also shows a page of this name on the front \
                 page, where its links start at the root"
            ]
        );
    }

    #[test]
    fn test_broken_anchor_fails_with_file_and_line() {
        let dir = scratch(
            "# Top\n\n[a](docs/page.md#gone)\n[b](#top) [c](#nowhere)\n",
            "# Page\n",
        );
        assert_eq!(
            check(dir.path()).unwrap(),
            [
                "README.md:3: docs/page.md#gone: no such heading",
                "README.md:4: #nowhere: no such heading",
            ]
        );
    }

    #[test]
    fn test_anchors_follow_githubs_rules() {
        let dir = scratch(
            "<a id=\"start\"></a>\n\n\
             [1](docs/page.md#set-up-a-host-twice) [2](docs/page.md#host-and-web)\n\
             [3](docs/page.md#session-stop-sandbox) [4](docs/page.md#twice)\n\
             [5](docs/page.md#twice-1) [6](docs/page.md#0110---2026) [7](#start)\n\
             [8](docs/page.md#a-linked_name)\n",
            "## Set up a host, twice?\n## `[host]` and `[web]`\n## `session stop <sandbox>`\n\
             ## Twice\n## Twice\n## [0.11.0] - 2026\n## A [linked_name](../README.md)\n",
        );
        assert_eq!(check(dir.path()).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn test_code_and_urls_hold_no_links_to_check() {
        let dir = scratch(
            "# Top\n\n`[a](none.md)` and ``code ` [b](none.md)``\n\
             ```sh\n[c](none.md)\n# not a heading\n```\n\
             [d](https://example.org/x) [e](mailto:a@example.org)\n\
             a `span over\ntwo lines [f](none.md)` [g](docs)\n\
             [h](\ndocs/none.md) [i](#not-a-heading)\n",
            "# Page\n",
        );
        assert_eq!(
            check(dir.path()).unwrap(),
            [
                "README.md:11: docs/none.md: no such file",
                "README.md:12: #not-a-heading: no such heading",
            ]
        );
    }
}
