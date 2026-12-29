//! Root steps as shell text, and the marker protocol of a root line.
//!
//! A root step is an argv list built here from fixed words and paths of
//! staged files; nothing of a caller's text goes in. [`line`] quotes every
//! argument for `sh`, so a path stays one word whatever it holds.
//!
//! One root line runs every root item in a subshell and prints a marker
//! after it: `( step && step ) 2>&1; printf '\n@@podstage-fix-<nonce> <i>
//! %d\n' "$?"`, items joined by `; `. `2>&1` keeps an item's error text in
//! front of its own marker (stderr would land after the last marker and
//! lose its item); the marker starts on a line of its own, so output
//! without a final break does not glue to it. [`outcomes`] reads the
//! markers back: an item without its marker failed with the whole output.

use regex::Regex;

/// `arg` as one `sh` word: bare when it holds only characters `sh` does
/// not interpret, else in single quotes, each `'` as `'"'"'`.
pub fn quote(arg: &str) -> String {
    let bare = !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@%+=:,./_-".contains(&b));
    if bare {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r#"'"'"'"#))
    }
}

/// One step as a shell command.
pub fn line(step: &[String]) -> String {
    step.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

/// The steps of one item as the commands a person runs by hand.
pub fn sudo(steps: &[Vec<String>]) -> Vec<String> {
    steps.iter().map(|s| format!("sudo {}", line(s))).collect()
}

/// The steps of one item as one `&&` chain: a failed step stops the item.
pub fn chain(steps: &[Vec<String>]) -> String {
    steps
        .iter()
        .map(|s| line(s))
        .collect::<Vec<_>>()
        .join(" && ")
}

/// What every marker word starts with; the nonce follows.
pub(crate) const MARKER_PREFIX: &str = "@@podstage-fix-";

/// The marker word of `nonce`.
fn marker(nonce: &str) -> String {
    format!("{MARKER_PREFIX}{nonce}")
}

/// One line for all `items` (each an `&&` chain), each followed by its
/// marker. No line break in it: a local session hands it to `sh -c` as it is.
pub fn script(items: &[String], nonce: &str) -> String {
    let marker = marker(nonce);
    items
        .iter()
        .enumerate()
        .map(|(i, item)| format!("( {item} ) 2>&1; printf '\\n{marker} {i} %d\\n' \"$?\""))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What became of each of `count` items in `output`: `Ok` with the item's
/// output when its marker says exit 0, `Err` with it when another status,
/// `Err` with the whole output when its marker is missing (a dismissed or
/// refused `pkexec` prints none). Only markers of `nonce` count: a line
/// that only looks like one, of another nonce or printed by a step, is
/// output. An item's output is what came since the marker before it, the
/// break the marker adds removed.
pub fn outcomes(output: &str, nonce: &str, count: usize) -> Vec<Result<String, String>> {
    let mut found: Vec<Option<Result<String, String>>> = vec![None; count];
    let pattern = format!(r"^{} (\d+) (\d+)$", regex::escape(&marker(nonce)));
    let Ok(own) = Regex::new(&pattern) else {
        return vec![Err(output.to_owned()); count];
    };
    let mut text = String::new();
    for raw in output.split_inclusive('\n') {
        let bare = raw.trim_end_matches(['\n', '\r']);
        let hit = own.captures(bare).and_then(|c| {
            let index: usize = c.get(1)?.as_str().parse().ok()?;
            let status: i64 = c.get(2)?.as_str().parse().ok()?;
            Some((index, status))
        });
        match hit {
            Some((index, status)) if index < count && found[index].is_none() => {
                let said = text.strip_suffix('\n').unwrap_or(&text).to_owned();
                found[index] = Some(if status == 0 { Ok(said) } else { Err(said) });
                text.clear();
            }
            _ => text.push_str(raw),
        }
    }
    found
        .into_iter()
        .map(|f| f.unwrap_or_else(|| Err(output.to_owned())))
        .collect()
}

/// Whether `output` holds a marker line of `nonce`, its break and a CR
/// aside: the line ran at least to its first item's end.
pub(crate) fn marked_by(output: &str, nonce: &str) -> bool {
    let own = format!("{} ", marker(nonce));
    output
        .lines()
        .any(|line| line.trim_end_matches('\r').starts_with(&own))
}

/// A new nonce: 8 hex digits from the system's random source. A step
/// cannot know it in advance, so it cannot print a marker that counts.
pub(crate) fn nonce() -> crate::error::Result<String> {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(|e| {
        crate::error::Error::new(
            podstage_proto::Code::Internal,
            format!("no random bytes for the root line: {e}"),
        )
    })?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
