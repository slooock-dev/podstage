//! MO2's launch options: the direct start `moshortcut://<instance>:<title>`
//! read ([`start_of`], [`default_start`]) and swapped ([`with_start`],
//! [`desktop_start`]), all through one reading ([`shortcut`]).

use crate::sources;
use podstage_proto::api::Note;

use super::Mo2Info;
use super::shlex::{self, Word};

const SHORTCUT: &str = "moshortcut://";
const SCRIPT_EXTENDERS: [&str; 2] = ["se_loader.exe", "se64_loader.exe"];

/// The title to start: the direct start of `shortcut_args` ([`start_of`])
/// when the ini lists it, else the first row whose binary is a script
/// extender, else the first row, else "" (the MO2 window).
pub fn default_start(info: &Mo2Info, shortcut_args: &str) -> String {
    chosen(info, &start_of(shortcut_args))
}

/// `title` when the ini lists it, else the default of [`default_start`].
fn chosen(info: &Mo2Info, title: &str) -> String {
    if info.titles.iter().any(|t| t == title) {
        return title.to_owned();
    }
    let extender = info.titles.iter().find(|t| {
        let binary = info.binaries.get(*t).map(|b| b.to_lowercase());
        binary.is_some_and(|b| SCRIPT_EXTENDERS.iter().any(|x| b.ends_with(x)))
    });
    extender
        .or(info.titles.first())
        .cloned()
        .unwrap_or_default()
}

/// The arguments of a direct start of `title`, "" for the MO2 window.
/// `instance` names a global MO2 instance, "" the portable one. A word
/// with `"`, `\`, `$` or a backtick is quoted ([`shlex::quote`]) so the
/// split here and Steam's launch-option shell both read one word.
pub fn start_args(title: &str, instance: &str) -> String {
    if title.is_empty() {
        return String::new();
    }
    let arg = format!("{SHORTCUT}{instance}:{title}");
    if format!("{instance}{title}").contains(['"', '\\', '$', '`']) {
        shlex::quote(&arg)
    } else {
        format!("\"{arg}\"")
    }
}

/// The take-over of a desktop entry's MO2 arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopStart {
    /// The title the entry starts directly ([`default_start`]), "" for the
    /// MO2 window.
    pub start: String,
    /// The desktop's arguments (`-p <profile>` and `-i <instance>` keep the
    /// sandbox on the desktop's mod set) with the direct start swapped for
    /// `start`, appended when there was none.
    pub args: String,
    /// The kept `-p` value, "" without one.
    pub profile: String,
    pub notes: Vec<Mo2Note>,
}

/// What the take-over of MO2 arguments did not keep as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mo2Note {
    /// The desktop's launch options do not split into words.
    Unreadable { desktop: String },
    /// The desktop's direct start is not listed; `start` starts instead,
    /// "" the MO2 window.
    NotListed { old: String, start: String },
}

impl Mo2Note {
    /// The note as catalog key and parameters.
    pub fn note(&self) -> Note {
        match self {
            Mo2Note::Unreadable { desktop } => sources::note(
                crate::tr_key!("launch options {desktop} are unreadable, not taken over"),
                &[("desktop", desktop)],
            ),
            Mo2Note::NotListed { old, start } if start.is_empty() => sources::note(
                crate::tr_key!(
                    "desktop start \"{old}\" is not listed in ModOrganizer.ini, starts the MO2 window"
                ),
                &[("old", old)],
            ),
            Mo2Note::NotListed { old, start } => sources::note(
                crate::tr_key!(
                    "desktop start \"{old}\" is not listed in ModOrganizer.ini, starts \"{start}\""
                ),
                &[("old", old), ("start", start)],
            ),
        }
    }
}

/// `desktop`, a desktop entry's launch options for MO2, taken over: see
/// [`DesktopStart`]. Unreadable options are dropped with a note.
pub fn desktop_start(info: &Mo2Info, desktop: &str) -> DesktopStart {
    let mut notes = Vec::new();
    let words = shlex::split(desktop).unwrap_or_else(|| {
        notes.push(Mo2Note::Unreadable {
            desktop: desktop.to_owned(),
        });
        Vec::new()
    });
    let found = shortcut(desktop, &words);
    let start = chosen(info, &found.title);
    if !found.title.is_empty() && found.title != start {
        notes.push(Mo2Note::NotListed {
            old: found.title.clone(),
            start: start.clone(),
        });
    }
    DesktopStart {
        args: swap(&words, &found, &start_args(&start, found.instance)),
        profile: profile_arg(&words),
        start,
        notes,
    }
}

/// The direct-start title in MO2 arguments `args` ([`shortcut`]), "" for
/// the MO2 window or arguments that do not split.
pub fn start_of(args: &str) -> String {
    shlex::split(args)
        .map(|words| shortcut(args, &words).title)
        .unwrap_or_default()
}

/// `args` with the direct start `start` ("" the MO2 window) in place of
/// every word of their direct start ([`shortcut`]), appended when there
/// was none; the instance and every other word kept, quoted for a shell.
/// Arguments that do not split come back unchanged: a rewrite would drop
/// words.
pub fn with_start(args: &str, start: &str) -> String {
    let Some(words) = shlex::split(args) else {
        return args.to_owned();
    };
    let found = shortcut(args, &words);
    swap(&words, &found, &start_args(start, found.instance))
}

/// The direct start among the words of a line.
struct Shortcut<'a> {
    /// The index of its first word, the number of words when there is
    /// none.
    pos: usize,
    /// The words it takes, 0 when there is none.
    span: usize,
    instance: &'a str,
    title: String,
}

/// The one reading of the direct start in `words`, the words of `line`:
/// the first word that starts with `moshortcut://`, the instance up to its
/// first `:`, the title after it. A word written with a quote or a
/// backslash holds the whole title as the shell reads it. A plain word's
/// title runs on over the plain words after it, as the line writes them,
/// to the end, to the first word with a quote or a backslash, or to the
/// first option ([`is_option`]; a swap replaces the title's words, so an
/// option read as title is lost from the arguments):
/// `moshortcut://:Example Game -p Default` starts "Example Game". [`start_of`],
/// [`default_start`] and the swaps read it here, so the start the editor
/// shows is the one a swap replaces.
fn shortcut<'a>(line: &str, words: &'a [Word]) -> Shortcut<'a> {
    let first = words
        .iter()
        .enumerate()
        .find_map(|(i, w)| Some((i, w, w.text.strip_prefix(SHORTCUT)?)));
    let Some((pos, word, rest)) = first else {
        return Shortcut {
            pos: words.len(),
            span: 0,
            instance: "",
            title: String::new(),
        };
    };
    let (instance, title) = rest.split_once(':').unwrap_or((rest, ""));
    let mut found = Shortcut {
        pos,
        span: 1,
        instance,
        title: title.to_owned(),
    };
    if word.plain && rest.contains(':') {
        let title_word = |w: &&Word| w.plain && !is_option(&w.text);
        found.span += words[pos + 1..].iter().take_while(title_word).count();
        let from = word.span.end - title.len();
        let to = words[pos + found.span - 1].span.end;
        if let Some(text) = line.get(from..to) {
            found.title = text.to_owned();
        }
    }
    found
}

/// A word of the form `-x` or `--name`; a lone `-` is part of a title.
fn is_option(word: &str) -> bool {
    word.len() > 1 && word.starts_with('-')
}

/// `words` quoted for a launch option, the words of `found` replaced by
/// `swap` (dropped for "", appended without a direct start).
fn swap(words: &[Word], found: &Shortcut, swap: &str) -> String {
    let quoted = |w: &Word| shlex::quote(&w.text);
    let mut parts: Vec<String> = words.iter().take(found.pos).map(quoted).collect();
    if !swap.is_empty() {
        parts.push(swap.to_owned());
    }
    parts.extend(words.iter().skip(found.pos + found.span).map(quoted));
    parts.join(" ")
}

/// MO2's `-p` or `--profile` value among `words`, "" for none.
fn profile_arg(words: &[Word]) -> String {
    for (i, w) in words.iter().enumerate() {
        if (w.text == "-p" || w.text == "--profile") && i + 1 < words.len() {
            return words[i + 1].text.clone();
        }
        if let Some(value) = w.text.strip_prefix("--profile=") {
            return value.to_owned();
        }
    }
    String::new()
}
