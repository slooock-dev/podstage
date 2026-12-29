#!/usr/bin/env python3
"""Reads the config of podstage 0.9.5 or 0.10 and writes a podstage.toml.

    podstage_migrate.py OLD_CONFIG [--out PATH] [--dry-run]

Python 3.11 standard library only; nothing is imported from podstage. The
old config is opened once, read-only. Nothing is changed, moved or deleted
on disk: the output is a new file (default `./podstage.toml`, created with
O_EXCL, so an existing file is never overwritten, with or without
--dry-run). The one removal: if writing that new file fails half way, the
script deletes its own partial output. A person copies the result to the
config folder.

The output must load. Every rule the new program checks at load is applied
here: an entry that would fail it is left out and listed, never written.
Sandbox folders, prefixes and save vaults are not touched; what the new
program finds by its own rules is said in the list at the end, which is
also the last text on standard output.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import sys
import tomllib
import unicodedata
import warnings
import zlib
from typing import NamedTuple

SCHEMA = 1

# Reserved words of the API's id types (`Sid::RESERVED`, `GameId::RESERVED`).
RESERVED_SANDBOX = ("adopt-check", "adoptable")
RESERVED_GAME = ("batch", "leftover", "own-add")

SANDBOX_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]*", re.ASCII)
GAME_ID = re.compile(r"[a-z0-9][a-z0-9-]{0,62}", re.ASCII)
ENV_KEY = re.compile(r"[A-Za-z_][A-Za-z0-9_]*", re.ASCII)

PRESETS = ("deck", "1080p60", "1080p120", "1440p60", "4k60")
RESOLUTION = re.compile(r"([0-9]+)x([0-9]+)(?:@([0-9]+))?", re.ASCII)
LANGUAGES = ("auto", "en", "de")
TRAY_LOADS = ("always", "window", "off")
SURFACES = ("bigpicture", "podstage")
GAME_KINDS = ("proton", "native", "umu")
GAME_SOURCES = ("desktop-steam", "scan", "manual", "heroic", "lutris")
ART_SLOTS = ("grid", "wide", "hero", "logo", "icon")

SANDBOX_HOME = "/home/player"
HOST_HOME_VAR = "${HOST_HOME}"
SANDBOX_HOME_VAR = "${SANDBOX_HOME}"
PREFIX_VAR = "${PREFIX}"

SYSTEM_TREES = ("/usr", "/etc", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/proc",
                "/sys", "/dev", "/run", "/var/run", "/var/lock", "/boot", SANDBOX_HOME)
# The desktop mounts the user's drives below it: a path below is user data,
# the folder itself is a system path.
REMOVABLE = "/run/media"
SYSTEM_ROOTS = ("/", "/home", "/var", "/opt", "/mnt", "/media", "/srv", "/tmp", REMOVABLE)

# A sandbox's stream ports as offsets from its base.
PORT_BLOCK = (-5, 0, 9, 10, 11, 21, 111, 211)
PORT_MIN, PORT_MAX = 1024, 64000

GAME_NAME_MAX = 128

SANDBOX_KEYS = ("name", "home", "resolution", "dynamic_resolution", "port_base", "apps",
                "preview_interval_s", "extra_mounts", "library_rw", "steam", "surface",
                "autostart_game", "hidden_games", "fec_percent", "keyboard_layout",
                "keyboard_variant", "disconnect_grace_min")

# The commands the list prints use $D; `Notes.render` sets it to the data
# folder the script judged every folder by.

# Order of the printed commands: a sandbox folder is renamed before any folder
# below it (saves/<sandbox>/<id>) is named by the new sandbox name.
PHASE_SANDBOX, PHASE_GAME = 0, 1


# ------------------------------------------------------ printed commands ---

class Raw(str):
    """A shell word that is written as it is (already quoted)."""


def word(x: str) -> str:
    return str(x) if isinstance(x, Raw) else shlex.quote(x)


def data(rel: str) -> Raw:
    """A path below the data folder: `"$D"/<rel>`, `rel` quoted."""
    return Raw('"$D"/' + shlex.quote(rel))


def below(base: Raw, rel: str) -> Raw:
    return Raw(f"{base}/{shlex.quote(rel)}")


def folder_name_ok(name: str) -> bool:
    """`name` is one folder name a command may build a path from."""
    return name.isprintable() and name not in ("", ".", "..") and "/" not in name


def move(src: Raw, dst: Raw, label_src: str, label_dst: str,
         holds_games: bool = False) -> str:
    """Move a folder to its new name. A missing source is silent: every
    folder moved here is made on first use. An empty target folder is
    removed first (`rmdir` takes only an empty one); a target that is still
    there is named on stderr and the next command runs. A move that fails
    (`mv` refused) stops the block, a subshell that starts with `set -e`.
    `holds_games`: the folder of a sandbox, whose game folders the later
    commands move below the new name; when it is skipped those commands
    find nothing and print nothing, so its skipped line says the game
    folders stay too."""
    text = f"skipped: {label_dst} exists, {label_src} not moved"
    if holds_games:
        text += ("; the game folders in it are not moved either (their commands look "
                 f"below {label_dst})")
    msg = shlex.quote(text)
    return (f"if [ -e {src} ] ; then rmdir {dst} 2>/dev/null || : ; "
            f"if [ -e {dst} ] || [ -L {dst} ] ; then echo {msg} >&2 ; "
            f"else mv -T {src} {dst} ; fi ; fi")


def copy_new(src: str, dst: Raw) -> str:
    return f"cp -n -- {word(src)} {dst}"


# ---------------------------------------------------------------- notes ----

class Notes:
    """What was not carried or changed, by owner, in the order found, and
    the commands that carry data folders, in the order they must run, with
    `data_dir` as `$D`."""

    def __init__(self, data_dir: str) -> None:
        self.data_dir = data_dir
        self.items: list[tuple[str, str]] = []
        self.commands: list[tuple[int, str]] = []

    def add(self, owner: str, text: str, commands: list[str] | None = None,
            phase: int = PHASE_GAME) -> None:
        if commands:
            text += " (commands below)"
        self.items.append((owner, text))
        self.commands += [(phase, c) for c in commands or []]

    def render(self) -> str:
        lines: list[str] = []
        owners: list[str] = []
        for owner, _ in self.items:
            if owner not in owners:
                owners.append(owner)
        for owner in owners:
            lines.append(f"{owner}:")
            lines += [f"  - {text}" for o, text in self.items if o == owner]
        if self.commands:
            lines += ["", "Commands for the data folders. The script runs none of them. Run "
                      "them as one block in this order, before the new program's service "
                      "is started and before any session runs (the first check of the new "
                      "file only reads the config). The block is a subshell that starts with "
                      "`set -e`, so it "
                      "stops at the first command that fails. They need GNU coreutils "
                      "(`mv -T`). A missing source is skipped silently: every folder named "
                      "here exists only after its game or sandbox was used. An empty "
                      "target folder is removed first; a target with content is named on "
                      "stderr and its move is skipped:",
                      "  (", "  set -e", f"  D={shlex.quote(self.data_dir)}"]
            lines += [f"  {c}" for _, c in sorted(self.commands, key=lambda x: x[0])]
            lines.append("  )")
        return "\n".join(lines)


# ------------------------------------------------------- shared rules ------

def trim(value: str) -> str:
    """The strip the new program applies to entry text: Python's own."""
    return value.strip()


def has_category_c(value: str) -> bool:
    return any(unicodedata.category(c).startswith("C") for c in value)


def has_control(value: str) -> bool:
    return any(unicodedata.category(c) == "Cc" for c in value)


def folder_problem(folder: str) -> str | None:
    """A folder key: absolute, `~`, or `~/...` without `..` after `~`."""
    if has_control(folder):
        return "contains control characters"
    if folder.startswith("/"):
        return None
    if folder.startswith("~"):
        rest = folder[1:]
        if rest == "" or rest.startswith("/"):
            if ".." in rest.split("/"):
                return "has .. after ~/"
            return None
    return "is not an absolute path, ~ or ~/..."


def home_problem(home: str) -> str | None:
    plain = "/" not in home and not home.startswith("~") and home not in (".", "..")
    if home == "" or (plain and not has_control(home)):
        return None
    return folder_problem(home)


def normalise(path: str) -> str | None:
    """`path` absolute with `.` and `..` folded by text; None if relative."""
    if not path.startswith("/"):
        return None
    out: list[str] = []
    for part in path.split("/"):
        if part in ("", "."):
            continue
        if part == "..":
            if out:
                out.pop()
        else:
            out.append(part)
    return "/" + "/".join(out)


def is_system_path(path: str) -> bool:
    norm = normalise(path)
    if norm is None:
        return False
    if norm in SYSTEM_ROOTS:
        return True
    return (any(norm == t or norm.startswith(t + "/") for t in SYSTEM_TREES)
            and not norm.startswith(REMOVABLE + "/"))


def form(value: str) -> str:
    if value.startswith("/"):
        return "abs"
    if value == "~" or value.startswith("~/") or value.startswith(HOST_HOME_VAR):
        return "host"
    if value.startswith(SANDBOX_HOME_VAR):
        return "sandbox"
    return "rel"


def system_in_file(value: str) -> bool:
    host = form(value) == "host" or HOST_HOME_VAR in value
    return not host and is_system_path(value.replace(SANDBOX_HOME_VAR, SANDBOX_HOME))


def clean_folder(value: str) -> bool:
    kind = form(value)
    if kind == "abs":
        rest = value
    elif kind == "host":
        rest = value[1:] if value.startswith("~") else value[len(HOST_HOME_VAR):]
    elif kind == "sandbox":
        rest = value[len(SANDBOX_HOME_VAR):]
    else:
        return False
    if rest in ("", "/"):
        return True
    return rest.startswith("/") and all(
        p not in ("", ".", "..") for p in rest[1:].split("/"))


def in_wine_user_folder(host: str) -> bool:
    names: list[str] = []
    for part in host.split("/"):
        if part in ("", "."):
            continue
        if part == "..":
            if names:
                names.pop()
        else:
            names.append(part)
    return any(names[i] == "drive_c" and names[i + 1] == "users"
               for i in range(len(names) - 2))


def slug(name: str, taken: set[str]) -> str:
    """A free game id from a name. The old program's rule (config.game_slug):

        base = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")[:56] or "game"
        slug, n = base, 2
        while slug in taken:
            slug, n = f"{base}-{n}", n + 1

    The new program's own rule (the one used here) differs in two places:
    a candidate the id type refuses (a reserved word) is skipped like a
    taken one, and a cut at 56 characters keeps what it cuts at.
    """
    stem = ""
    gap = False
    for c in name.lower():
        if ("a" <= c <= "z") or ("0" <= c <= "9"):
            if gap and stem:
                stem += "-"
            stem += c
            gap = False
        else:
            gap = True
    stem = stem[:56] or "game"
    candidate, n = stem, 2
    while candidate in taken or not valid_game_id(candidate):
        suffix = f"-{n}"
        candidate = stem[:max(0, 63 - len(suffix))] + suffix
        n += 1
    return candidate


def valid_game_id(gid: str) -> bool:
    return GAME_ID.fullmatch(gid) is not None and gid not in RESERVED_GAME


# ---------------------------------------------------- host_lock patterns ----

class Construct(NamedTuple):
    """One construct `translate_pattern` carries.

    `place` says how edges.py builds patterns around a sample: `atom` (an
    item a repeat applies to), `anchor` (zero width, repeated inside a
    group), `wrap` (`{}` marks the inner pattern), `repeat` (written after
    an item), `prefix` (flags of the whole pattern, at its start only).
    `samples` are the construct as Python writes it, one per spelling or
    price the branch tells apart. `rewrite` says what the written pattern
    has instead, for the entry's note; empty when it is written as read.
    `difference` names the characters the construct matches differently
    in Python and in the new program, for the entry's note; empty when it
    matches the same.
    """
    place: str
    samples: tuple[str, ...]
    rewrite: str = ""
    difference: str = ""


# ASCII punctuation and the space: an escape of one is the character in both
# engines. `\<` and `\>` are word boundaries in the new syntax.
_PUNCTUATION = "".join(c for c in map(chr, range(0x20, 0x7F))
                       if not c.isalnum() and c not in "<>")
_CLASS_LITERALS = "".join(c for c in _PUNCTUATION if c not in "\\[]^")

# What a construct matches differently in Python and in the new program,
# one sentence per class of construct (`Construct.difference`). Each engine
# takes `\d`, `\w` and case folding from its own Unicode version.
_UNICODE_VERSION = ("; a character only one engine's Unicode version knows matches on that "
                    "side only")
DIFFERENCE_DIGIT = "`\\d` and `\\D`: decimal digits in both" + _UNICODE_VERSION
DIFFERENCE_WORD = ("`\\w`, `\\W`, `\\b` and `\\B`: combining marks, connector punctuation "
                   "other than `_`, U+200C, U+200D and circled and squared Latin letters "
                   "such as `Ⓐ` are word characters only in the new program, number "
                   "characters that are no decimal digits, such as `²` and `½`, only in "
                   "Python" + _UNICODE_VERSION)
DIFFERENCE_SPACE = "`\\s` and `\\S`: U+001C to U+001F are white space only in Python"
DIFFERENCE_FOLD = ("The `i` flag: `i`, `I`, `İ` (U+0130) and `ı` (U+0131) match each other "
                   "only in Python, in the new program `i` and `I` match only each other"
                   + _UNICODE_VERSION)
DIFFERS = "`host_lock` matches some characters differently in the new program"

# Every construct the tokenizer accepts, and only these: each accepting
# branch of `_translate` names its row through `take`, and a name missing
# here refuses the pattern. edges.py builds its cases from the samples
# (alone, nested in a counted repeat, under (?i), each at the model's
# limit) and crates/core/tests/migrate_output.rs loads them in the core.
# A row without such cases is a construct nobody tested: tools/migrate/
# test_migrate_patterns.py fails for it, and for a branch without a row.
CONSTRUCTS: dict[str, Construct] = {
    "literal": Construct("atom", ("a", "k", "s", "é", "日", "😀", "]", "}", "#", "&", "~",
                                  "-", " ", "/", "'", '"', "\t")),
    "literal-brace": Construct("atom", ("{",), "a `{` that starts no count is written `\\{`"),
    "dot": Construct("atom", (".",)),
    "perl-class-digit": Construct("atom", (r"\d", r"\D"), difference=DIFFERENCE_DIGIT),
    "perl-class-word": Construct("atom", (r"\w", r"\W"), difference=DIFFERENCE_WORD),
    "perl-class-space": Construct("atom", (r"\s", r"\S"), difference=DIFFERENCE_SPACE),
    "escape-control": Construct("atom", (r"\n", r"\r", r"\t", r"\f", r"\v", r"\a")),
    "escape-code-point": Construct("atom", (r"\x41", r"\xe9", r"\u00e9", r"\u65e5",
                                            r"\U00000041", r"\U0001F600")),
    "escape-punctuation": Construct("atom", tuple("\\" + c for c in _PUNCTUATION)),
    "escape-angle": Construct("atom", (r"\<", r"\>"), "`\\<` and `\\>` are written `<` and `>`"),
    "escape-non-ascii": Construct("atom", ("\\é", "\\日", "\\😀"),
                                  "an escaped non-ASCII character is written without the "
                                  "backslash"),
    "anchor": Construct("anchor", ("^", "$")),
    "escape-anchor": Construct("anchor", (r"\A",)),
    "escape-word-boundary": Construct("anchor", (r"\b", r"\B"), difference=DIFFERENCE_WORD),
    "escape-end": Construct("anchor", (r"\Z",), "`\\Z` is written `\\z`"),
    "class": Construct("atom", ("[ab]", "[a-z]", "[A-Za-z]", "[a-zA-Z0-9_]", "[é日]",
                                "[一-龥]", r"[\x00-\U0010FFFF]", r"[\u0100-\u017f]",
                                r"[\u0370-\u03ff]", r"[\u0400-\u04ff]")),
    "class-negated": Construct("atom", ("[^a]", "[^a-z]", "[^é日]", r"[^\x00-\x7f]",
                                        r"[^\u0100-\u017f]")),
    "item-literal": Construct("atom", ("[a]", "[é]", "[日]", "[😀]", "[k]", "[s]", "[-a]", "[a-]",
                                       "[a^]", "[<>]")
                              + tuple(f"[{c}]" for c in _CLASS_LITERALS)),
    "item-perl-class-digit": Construct("atom", (r"[\d]", r"[\D]", r"[^\d]", r"[^\D]",
                                                r"[\d\s]", r"[^\d\s]"),
                                       difference=DIFFERENCE_DIGIT),
    "item-perl-class-word": Construct("atom", (r"[\w]", r"[\W]", r"[^\w]", r"[^\W]",
                                               r"[^\W\d]", r"[\w-]"),
                                      difference=DIFFERENCE_WORD),
    "item-perl-class-space": Construct("atom", (r"[\s]", r"[\S]", r"[^\s]", r"[^\S]"),
                                       difference=DIFFERENCE_SPACE),
    "item-escape-control": Construct("atom", (r"[\n]", r"[\r]", r"[\t]", r"[\f]", r"[\v]",
                                              r"[\a]")),
    "item-escape-code-point": Construct("atom", (r"[\x41]", r"[\xe9]", r"[\u65e5]",
                                                 r"[\U0001F600]", r"[\x41\xe9]",
                                                 r"[\U00000041]")),
    "item-escape-punctuation": Construct("atom", tuple(f"[\\{c}]" for c in _PUNCTUATION)),
    "item-escape-angle": Construct("atom", (r"[\<]", r"[\>]"),
                                   "`\\<` and `\\>` in a class are written `<` and `>`"),
    "item-escape-non-ascii": Construct("atom", ("[\\é]", "[\\日]", "[\\😀]"),
                                       "an escaped non-ASCII character in a class is written "
                                       "without the backslash"),
    "item-bracket": Construct("atom", ("[[]", "[a[b]"), "a `[` in a class is written `\\[`"),
    "item-close-first": Construct("atom", ("[]]", "[]a]", "[^]]"),
                                  "a `]` first in a class is written `\\]`"),
    "item-doubled": Construct("atom", ("[a&&b]", "[a~~b]", "[&&]", "[~~]"),
                              "`&&` and `~~` in a class are written `&\\&` and `~\\~`"),
    "group": Construct("wrap", ("(?:{})",)),
    "group-capture": Construct("wrap", ("({})",),
                               "capturing groups are written as non-capturing groups"),
    "group-named": Construct("wrap", ("(?P<name>{})",),
                             "named groups are written as non-capturing groups"),
    "group-flags": Construct("wrap", ("(?s:{})", "(?m:{})", "(?u:{})", "(?-i:{})", "(?m-s:{})")),
    "group-flags-fold": Construct("wrap", ("(?i:{})", "(?is:{})", "(?i-s:{})"),
                                  difference=DIFFERENCE_FOLD),
    "flags": Construct("prefix", ("(?s)", "(?m)", "(?u)", "(?ms)")),
    "flags-fold": Construct("prefix", ("(?i)", "(?is)", "(?ims)"), difference=DIFFERENCE_FOLD),
    "alternation": Construct("wrap", ("(?:{}|x)", "(?:x|{})", "(?:x|{}|y)")),
    "alternation-empty": Construct("wrap", ("(?:{}|)", "(?:|{})", "(?:x||{})")),
    "repeat-optional": Construct("repeat", ("?",)),
    "repeat-star": Construct("repeat", ("*",)),
    "repeat-plus": Construct("repeat", ("+",)),
    "repeat-exact": Construct("repeat", ("{3}", "{0}", "{1}", "{03}")),
    "repeat-at-least": Construct("repeat", ("{2,}", "{0,}", "{02,}")),
    "repeat-range": Construct("repeat", ("{0,3}", "{2,5}", "{3,3}", "{02,005}")),
    "repeat-open-min": Construct("repeat", ("{,3}", "{,}", "{,03}"), "`{,n}` is written `{0,n}`"),
    "lazy": Construct("repeat", ("??", "*?", "+?", "{3}?", "{2,}?", "{2,5}?", "{,3}?")),
}

_QUANT = re.compile(r"\{([0-9]*)(?:(,)([0-9]*))?\}", re.ASCII)
_FOLD = re.compile(r"\(\?[a-zA-Z-]*i")
_HEX = {"x": 2, "u": 4, "U": 8}

# What the new engine pays per atom, in bytes of compiled program, measured
# on the engine and rounded up: a literal costs 32 per UTF-8 byte (96 with
# case folding), `.` and a negated class 1144, `\w` 50044, `\W` 46692, `\d`
# 5324, `\D` 12864, `\s` 824, `\S` 2068, a class of ranges about 300 (1000
# with folding). Every construct the script carries has cases at the
# model's limit that crates/core/tests/migrate_output.rs loads in the core
# (built by edges.py from `CONSTRUCTS`).
COST_LITERAL_BYTE = (32, 96)
COST_ZERO_WIDTH = 300
COST_DOT = 1144
COST_ESCAPE = {"w": 50100, "W": 47000, "d": 5400, "D": 13000, "s": 900, "S": 2100}
COST_CLASS = (300, 1000)
COST_CLASS_ITEM = (64, 256)
# Each skippable copy (`?`, `*`, the open end of `{n,}`, `{0,n}` beyond its
# minimum) and each empty alternative adds states of its own.
COST_OPTIONAL = 400
COST_BUDGET = 256 * 1024
# The engine counts every nested node (group, repetition, alternation and
# concatenation of two or more, a bracketed class and its union) against
# its nesting limit; the depth carried is the one `edges.py` generates at
# the limit of this count and the core loads.
DEPTH_BUDGET = 16
COUNT_MAX = 1000


class _Refused(Exception):
    """The pattern is not carried; the text says why."""


class _Frame:
    """One group (or the whole pattern) being read: the compiled size of
    its finished branches and the current one, of the last atom (a repeat
    multiplies it), and the node depth the engine counts for them. `items`
    counts what the engine's parser counts (flags too), `atoms` what
    matches: a branch without atoms is empty."""

    def __init__(self) -> None:
        self.done = 0
        self.cur = 0
        self.last = 0
        self.items = 0
        self.atoms = 0
        self.child = 0
        self.last_depth = 0
        self.branches: list[int] = []

    def atom(self, cost: int, depth: int = 0) -> None:
        self.items += 1
        self.atoms += 1
        self.cur += cost
        self.last = cost
        self.last_depth = depth
        self.child = max(self.child, depth)

    def repeat(self, factor: int, optional: int = 0) -> None:
        """The last atom `factor` times, `optional` of the copies skippable."""
        grown = self.last * factor + COST_OPTIONAL * optional
        self.cur += grown - self.last
        self.last = grown
        self.last_depth += 1
        self.child = max(self.child, self.last_depth)

    def next_branch(self) -> None:
        self.branches.append(self.branch_depth())
        if self.atoms == 0:
            self.done += COST_OPTIONAL
        self.done += self.cur
        self.cur = self.last = self.items = self.atoms = self.child = self.last_depth = 0

    def branch_depth(self) -> int:
        return (1 if self.items >= 2 else 0) + self.child

    def depth(self) -> int:
        branches = self.branches + [self.branch_depth()]
        return (1 if len(branches) > 1 else 0) + max(branches)

    def empty_last(self) -> bool:
        """An alternation whose last branch has nothing that matches."""
        return self.atoms == 0 and bool(self.branches)

    def total(self) -> int:
        return self.done + self.cur + (COST_OPTIONAL if self.empty_last() else 0)


def _code_point(pattern: str, at: int, e: str) -> tuple[str, str]:
    """The digits and the character of the \\x, \\u or \\U escape whose
    digits start at `at`. Refused when malformed or a surrogate (Python
    reads it, the new engine refuses it and with it the whole file)."""
    digits = pattern[at:at + _HEX[e]]
    if len(digits) != _HEX[e] or not all(d in "0123456789abcdefABCDEF" for d in digits):
        raise _Refused(f"has a malformed \\{e} escape")
    value = int(digits, 16)
    if 0xD800 <= value <= 0xDFFF or value > 0x10FFFF:
        raise _Refused(f"has a surrogate or out-of-range \\{e} escape")
    return digits, chr(value)


def _literal_cost(ch: str, fold: bool) -> int:
    return len(ch.encode()) * COST_LITERAL_BYTE[fold]


def translate_pattern(pattern: str) -> tuple[str | None, str]:
    """A Python `re` pattern as a Rust `regex` pattern that matches the
    same, except the characters the `difference` of a row it went through
    names, or (None, why): `read_pattern` without the constructs."""
    text, why, _ = read_pattern(pattern)
    return text, why


def read_pattern(pattern: str) -> tuple[str | None, str, list[str]]:
    """The pattern as written for the new engine, or None and why, and
    the names of the `CONSTRUCTS` rows it went through. Python reads the
    pattern first; then every construct is taken through its row, priced
    and nested by the model, and written (some rewritten, as the row
    says). Anything without a row is refused, and so is a pattern whose
    size or nesting the model puts past its budget.

    The written pattern exists only in `out`, and only `take` and `close`
    write there: a construct is written through its row or not at all."""
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            re.compile(pattern)
    except (re.error, OverflowError, RecursionError, ValueError) as e:
        return None, f"is not a pattern Python reads ({e})", []
    out: list[str] = []
    used: list[str] = []

    def take(name: str, text: str) -> None:
        """Writes `text` for a construct of the row `name`."""
        if name not in CONSTRUCTS:
            raise _Refused(f"has a construct the script carries no tested case for ({name})")
        used.append(name)
        out.append(text)

    def close(text: str) -> None:
        """Writes the end of a group or class its row opened."""
        if text not in (")", "]"):
            raise _Refused(f"closes with {text!r}")
        out.append(text)

    try:
        _translate(pattern, take, close)
    except _Refused as e:
        return None, str(e), used
    return "".join(out), "", used


def _escape(pattern: str, i: int, fold: bool, take) -> tuple[int, int]:
    """Writes the escape at `pattern[i]` outside a class; its cost and its
    width in `pattern`."""
    if i + 1 >= len(pattern):
        raise _Refused("ends in a backslash")
    e = pattern[i + 1]
    if e == "Z":
        take("escape-end", "\\z")
        return COST_ZERO_WIDTH, 2
    if e == "A":
        take("escape-anchor", "\\A")
        return COST_ZERO_WIDTH, 2
    if e in "bB":
        take("escape-word-boundary", "\\" + e)
        return COST_ZERO_WIDTH, 2
    if e in "<>":
        take("escape-angle", e)
        return _literal_cost(e, fold), 2
    if not e.isascii():
        take("escape-non-ascii", e)
        return _literal_cost(e, fold), 2
    if e in "dD":
        take("perl-class-digit", "\\" + e)
        return COST_ESCAPE[e], 2
    if e in "wW":
        take("perl-class-word", "\\" + e)
        return COST_ESCAPE[e], 2
    if e in "sS":
        take("perl-class-space", "\\" + e)
        return COST_ESCAPE[e], 2
    if e in "nrtfva":
        take("escape-control", "\\" + e)
        return _literal_cost("a", fold), 2
    if e in _HEX:
        digits, char = _code_point(pattern, i + 2, e)
        take("escape-code-point", "\\" + e + digits)
        return _literal_cost(char, fold), 2 + len(digits)
    if e in _PUNCTUATION:
        take("escape-punctuation", "\\" + e)
        return _literal_cost("a", fold), 2
    raise _Refused(f"has the escape \\{e}, which the new syntax reads differently or refuses")


def _class_escape(pattern: str, j: int, fold: bool, negated: bool, take) -> tuple[int, int]:
    """Writes the escape at `pattern[j]` inside a class; its cost and its
    width in `pattern`."""
    if j + 1 >= len(pattern):
        raise _Refused("ends in a backslash")
    e = pattern[j + 1]
    item = COST_CLASS_ITEM[fold]
    if e in "<>":
        take("item-escape-angle", e)
        return item, 2
    if not e.isascii():
        take("item-escape-non-ascii", e)
        return item * len(e.encode()), 2
    if e in COST_ESCAPE:
        if e in "dD":
            take("item-perl-class-digit", "\\" + e)
        elif e in "wW":
            take("item-perl-class-word", "\\" + e)
        else:
            take("item-perl-class-space", "\\" + e)
        cost = COST_ESCAPE[e]
        if negated:
            cost = max(cost, COST_ESCAPE[e.swapcase()])
        return cost, 2
    if e in "nrtfva":
        take("item-escape-control", "\\" + e)
        return item, 2
    if e in _HEX:
        digits, char = _code_point(pattern, j + 2, e)
        take("item-escape-code-point", "\\" + e + digits)
        return item * len(char.encode()), 2 + len(digits)
    if e in _PUNCTUATION:
        take("item-escape-punctuation", "\\" + e)
        return item, 2
    raise _Refused(f"has the escape \\{e} in a class, which the new syntax reads "
                   "differently or refuses")


def _class(pattern: str, i: int, fold: bool, take, close) -> tuple[int, int, int]:
    """Writes the class that starts at `pattern[i]`; its cost, its number
    of items and the index after it."""
    take("class", "[")
    n = len(pattern)
    j = i + 1
    cost = COST_CLASS[fold]
    item = COST_CLASS_ITEM[fold]
    items = 0
    negated = j < n and pattern[j] == "^"
    if negated:
        take("class-negated", "^")
        cost += COST_DOT
        j += 1
    first = True
    while j < n:
        d = pattern[j]
        if d == "]" and not first:
            close("]")
            return cost, items, j + 1
        first = False
        items += 1
        if d == "\\":
            add, width = _class_escape(pattern, j, fold, negated, take)
            cost += add
            j += width
            continue
        pair = pattern[j:j + 2]
        if pair == "--":
            raise _Refused("has `--` in a class, which the new engine reads as a set "
                           "difference and Python as a range")
        if pair in ("&&", "~~"):
            take("item-doubled", d + "\\" + d)
            cost += 2 * item
            items += 1
            j += 2
            continue
        if d == "[":
            take("item-bracket", "\\[")
        elif d == "]":
            take("item-close-first", "\\]")
        else:
            take("item-literal", d)
        cost += item * len(d.encode())
        j += 1
    raise _Refused("has an unclosed class")


def _group(pattern: str, i: int, take) -> tuple[int, bool]:
    """Writes the group header at `pattern[i]`; its width in `pattern`,
    and whether it is a flags item without a group."""
    if not pattern.startswith("(?", i):
        take("group-capture", "(?:")
        return 1, False
    rest = pattern[i + 2:]
    if rest.startswith(("=", "!", "<=", "<!")):
        raise _Refused("has lookaround")
    if rest.startswith(">"):
        raise _Refused("has an atomic group")
    if rest.startswith("#"):
        raise _Refused("has a comment group")
    if rest.startswith("("):
        raise _Refused("has a conditional group")
    if rest.startswith("P="):
        raise _Refused("has a named backreference")
    if rest.startswith(":"):
        take("group", "(?:")
        return 3, False
    named = re.match(r"P<[^>]*>", rest)
    if named:
        take("group-named", "(?:")
        return 2 + len(named.group(0)), False
    flags = re.match(r"([a-zA-Z]*(?:-[a-zA-Z]*)?)([:)])", rest)
    if flags is None or not flags.group(1).replace("-", ""):
        raise _Refused("has a group construct that reads differently")
    if set(flags.group(1)) & set("aLx"):
        raise _Refused("has an inline flag (a, L or x) that is refused or reads differently")
    header = "(?" + flags.group(0)
    fold = "i" in flags.group(1).split("-")[0]
    if flags.group(2) == ")":
        if fold:
            take("flags-fold", header)
        else:
            take("flags", header)
        return len(header), True
    if fold:
        take("group-flags-fold", header)
    else:
        take("group-flags", header)
    return len(header), False


def _translate(pattern: str, take, close) -> None:
    """The tokenizer of `read_pattern`: every branch that accepts a
    construct writes it with `take` and the construct's row."""
    stack: list[_Frame] = []   # the parents of `frame`
    frame = _Frame()
    atom = False   # the last item is one a repeat may apply to
    fold = bool(_FOLD.search(pattern))
    i, n = 0, len(pattern)

    def end_branches(f: _Frame) -> None:
        if f.empty_last():
            take("alternation-empty", "")

    def suffix(i: int) -> int:
        if pattern.startswith("?", i):
            take("lazy", "?")
            return i + 1
        if pattern.startswith("+", i):
            raise _Refused("has a possessive quantifier")
        return i

    while i < n:
        c = pattern[i]
        if c == "\\":
            cost, width = _escape(pattern, i, fold, take)
            frame.atom(cost)
            atom = True
            i += width
        elif c == "[":
            cost, items, i = _class(pattern, i, fold, take, close)
            frame.atom(cost, 1 + (1 if items >= 2 else 0))
            atom = True
        elif c == "(":
            width, flags_only = _group(pattern, i, take)
            i += width
            if flags_only:
                frame.items += 1
                continue
            if len(stack) >= DEPTH_BUDGET:
                raise _Refused("nests groups too deeply for the new engine's limit")
            stack.append(frame)
            frame = _Frame()
            atom = False
        elif c == ")":
            if not stack:
                raise _Refused("has an unbalanced parenthesis")
            if frame.items == 0 and not frame.branches:
                raise _Refused("has an empty group")
            end_branches(frame)
            inner_cost, inner_depth = frame.total(), 1 + frame.depth()
            frame = stack.pop()
            frame.atom(inner_cost, inner_depth)
            close(")")
            atom = True
            i += 1
        elif c == "|":
            if frame.atoms == 0:
                take("alternation-empty", "|")
            else:
                take("alternation", "|")
            frame.next_branch()
            atom = False
            i += 1
        elif c in "*+?":
            if not atom:
                raise _Refused("repeats nothing")
            if c == "*":
                take("repeat-star", c)
            elif c == "+":
                take("repeat-plus", c)
            else:
                take("repeat-optional", c)
            frame.repeat(2 if c == "+" else 1, 1)
            i = suffix(i + 1)
        elif c == "{":
            m = _QUANT.match(pattern, i)
            if m is None or m.group(0) == "{}" or not atom:
                take("literal-brace", "\\{")
                frame.atom(_literal_cost("a", fold))
                atom = True
                i += 1
                continue
            lo, comma, hi = m.groups()
            lo_n = int(lo) if lo else 0
            top = int(hi) if hi else lo_n + 1 if comma else lo_n
            if top > COUNT_MAX:
                raise _Refused("repeats more than 1000 times, beyond the new engine's size "
                               "limit")
            if not comma:
                take("repeat-exact", f"{{{lo}}}")
            elif not lo:
                take("repeat-open-min", f"{{0,{hi}}}")
            elif hi:
                take("repeat-range", f"{{{lo},{hi}}}")
            else:
                take("repeat-at-least", f"{{{lo},}}")
            frame.repeat(max(top, 1), top - lo_n if comma else 0)
            i = suffix(m.end())
        elif c in "^$":
            take("anchor", c)
            frame.atom(COST_ZERO_WIDTH)
            atom = False
            i += 1
        elif c == ".":
            take("dot", c)
            frame.atom(COST_DOT)
            atom = True
            i += 1
        else:
            take("literal", c)
            frame.atom(_literal_cost(c, fold))
            atom = True
            i += 1
    if stack:
        raise _Refused("has an unclosed group")
    end_branches(frame)
    if frame.depth() > DEPTH_BUDGET:
        raise _Refused("nests deeper than the depth model allows (see edges.py)")
    if frame.total() > COST_BUDGET:
        raise _Refused("compiles to more than the size model allows (see edges.py)")


# ------------------------------------------------------------ game rules ---

def game_problems(g: dict) -> list[str]:
    """The rules of one new-form entry the new program checks at load."""
    out: list[str] = []
    kind, mode = g["kind"], g["prefix_mode"]
    proton = kind == "proton"
    name, target = g["name"], g["target"]
    if not trim(name):
        out.append("name is blank")
    elif len(name) > GAME_NAME_MAX:
        out.append("name is longer than 128 characters")
    elif has_category_c(name):
        out.append("name has control, format, private-use or unassigned characters")
    if not trim(target):
        out.append("target is blank")
    elif has_category_c(target):
        out.append("target has control, format, private-use or unassigned characters")
    workdir = trim(g.get("workdir", ""))
    if workdir and form(workdir) == "rel":
        out.append("workdir is not an absolute path, ~ or a placeholder form")
    env = g.get("env", {})
    if not all(ENV_KEY.fullmatch(k) for k in env):
        out.append("env has a key that is not letters, digits and _")
    key = {"proton": "STEAM_COMPAT_DATA_PATH", "umu": "WINEPREFIX"}.get(kind)
    if key and key in env:
        if proton and mode == "desktop":
            out.append(f"env.{key} contradicts the desktop prefix")
        elif trim(env[key]) and mode != "parallel":
            out.append(f"env.{key} names the prefix and needs prefix mode parallel")
    tool = trim(g.get("compat_tool", ""))
    if form(tool) != "rel" and (not clean_folder(tool) or ":" in tool):
        out.append("compat_tool is a folder written with ., .., // or a trailing / or :")
    elif proton and mode == "shared" and not tool and not g.get("proton_drift_ok"):
        out.append("a shared prefix needs a pinned compat_tool (or proton_drift_ok)")
    if kind == "native" and mode != "none":
        out.append("a native game has no prefix")
    elif kind != "native" and mode == "none":
        out.append("a Windows game needs a prefix")
    path = trim(g.get("prefix_path", ""))
    if mode == "desktop":
        if not path:
            out.append("the desktop prefix has no path")
        elif form(path) == "rel":
            out.append("the desktop prefix path is not an absolute path, ~ or a "
                       "placeholder form")
        elif ":" in path:
            out.append("the desktop prefix path contains a colon")
        elif system_in_file(path):
            out.append("the desktop prefix path is a system path (also /var/run and "
                       "/var/lock)")
    elif path:
        out.append("a prefix path is only for the desktop prefix")
    for entry in g.get("mounts", []):
        mount = entry[:-3] if entry.endswith(":rw") else entry
        if form(mount) == "rel":
            out.append("a mount is not an absolute path, ~ or a placeholder form")
        elif system_in_file(mount):
            out.append("a mount would hide the session's own system (also below "
                       "/var/run and /var/lock)")
    saves = g.get("saves", [])
    if proton and mode == "desktop" and saves:
        out.append("saves are the desktop's with a desktop prefix, no sync")
    if mode == "shared":
        for pair in saves:
            side = trim(pair.get("sandbox", ""))
            if not side:
                inside = kind != "native" and in_wine_user_folder(trim(pair["host"]))
            else:
                inside = side == PREFIX_VAR or side.startswith(PREFIX_VAR + "/")
            if not inside:
                out.append("a save folder of a shared prefix must lie under ${PREFIX}")
    for file in g.get("own_files", []):
        file = trim(file)
        if not file:
            continue
        if form(file) == "rel":
            out.append("an own file is not an absolute path, ~ or a placeholder form")
        elif ":" in file:
            out.append("an own file path contains a colon")
    if g.get("source", "") and g["source"] not in GAME_SOURCES:
        out.append("source is not one of " + ", ".join(GAME_SOURCES))
    return out


# --------------------------------------------------------------- reading ---

def typed(d: dict, key: str, types: tuple, default, owner: str, notes: Notes):
    """`d[key]` when it has one of `types` (a bool is no int), else the
    default, with a note."""
    if key not in d:
        return default
    v = d[key]
    ok = isinstance(v, types) and not (isinstance(v, bool) and bool not in types)
    if not ok:
        notes.add(owner, f"`{key}` has the wrong type; the default is used")
        return default
    return v


U32 = 2 ** 32 - 1


def bounded(d: dict, key: str, default: int, lo: int, hi: int, owner: str,
            notes: Notes) -> int:
    """An integer key within lo..hi, else the default, said."""
    v = typed(d, key, (int,), default, owner, notes)
    if not lo <= v <= hi:
        notes.add(owner, f"`{key}` is outside {lo} to {hi}; the default {default} is used")
        return default
    return v


# Every key the old program wrote, per table. Another one is not read and is
# listed, else it would vanish silently.
TOP_KEYS = frozenset((
    "config_version", "language", "sessions_home_root", "close_desktop_steam",
    "close_desktop_steam_remote", "preview_keep_last", "mouse_keyboard", "perf_metrics",
    "guide_hold_ms", "tray_load", "login_start_offered", "experimental", "game_dirs", "web",
    "retired_port_bases", "games", "sessions"))
WEB_KEYS = frozenset(("enabled", "bind", "port", "access_requests"))
SESSION_KEYS = frozenset((
    "name", "resolution", "dynamic_resolution", "app_ids", "backend", "sunshine_port_base",
    "home", "sunshine_extra", "moonshine_fec_percent", "moonshine_keyboard_layout",
    "moonshine_keyboard_variant", "moonshine_disconnect_grace_min", "preview_interval_s",
    "extra_mounts", "library_rw", "stream_name", "games", "autostart_game", "hidden_games",
    "steam", "surface"))
GAME_KEYS = frozenset((
    "id", "name", "kind", "target", "args", "workdir", "compat_tool", "prefix", "host_lock",
    "shared_prefix", "source", "source_ref", "mounts", "own_files", "env", "art", "saves",
    "desktop_appid", "prefix_per_sandbox", "umu_legacy_prefix", "proton_drift_ok",
    "save_sync", "autostart"))


def unread(table: dict, known: frozenset, owner: str, notes: Notes, prefix: str = "") -> None:
    """One note naming the keys of `table` that are not read."""
    keys = [f"`{prefix}{k}`" for k in sorted(table) if k not in known]
    if keys:
        notes.add(owner, "keys the script does not read, not carried: " + ", ".join(keys))


def old_game(raw: object, owner: str, notes: Notes) -> dict | None:
    """One old game entry with every field typed, or None (listed)."""
    if not isinstance(raw, dict):
        notes.add(owner, "an entry of the game list is not a table; it was left out")
        return None
    strings = ("id", "name", "kind", "target", "args", "workdir", "compat_tool", "prefix",
               "host_lock", "shared_prefix", "source", "source_ref")
    g: dict = {}
    bad: list[str] = []
    for k in strings:
        v = raw.get(k, "proton" if k == "kind" else "")
        if not isinstance(v, str):
            bad.append(k)
        g[k] = v if isinstance(v, str) else ""
    for k in ("mounts", "own_files"):
        v = raw.get(k, [])
        if not (isinstance(v, list) and all(isinstance(x, str) for x in v)):
            bad.append(k)
            v = []
        g[k] = list(v)
    for k in ("env", "art"):
        v = raw.get(k, {})
        if not (isinstance(v, dict) and all(isinstance(x, str) for x in v.values())):
            bad.append(k)
            v = {}
        g[k] = dict(v)
    saves = raw.get("saves", [])
    if not isinstance(saves, list):
        bad.append("saves")
        saves = []
    g["saves"] = []
    label = raw.get("name") if isinstance(raw.get("name"), str) else "?"
    for p in saves:
        if not isinstance(p, dict):
            continue
        pair = {k: str(p.get(k, "")) for k in ("host", "sandbox")}
        if not trim(pair["host"]):
            # The old program refused such a pair at sync ("the host folder must be an
            # absolute path"); the new file needs a host folder to load.
            notes.add(f"game {label!r} ({g['id']})", "a save folder has no host folder; "
                      "that pair was not carried (the old program could not sync it either)")
            continue
        g["saves"].append(pair)
    appid = raw.get("desktop_appid", 0)
    if isinstance(appid, bool) or not isinstance(appid, int) or not 0 <= appid < 2 ** 32:
        bad.append("desktop_appid")
        appid = 0
    g["desktop_appid"] = appid
    for k, default in (("prefix_per_sandbox", False), ("umu_legacy_prefix", False),
                       ("proton_drift_ok", False), ("save_sync", True)):
        v = raw.get(k, default)
        if not isinstance(v, bool):
            bad.append(k)
            v = default
        g[k] = v
    g["autostart"] = raw.get("autostart") is True
    label = g["name"] or g["id"] or "?"
    unread(raw, GAME_KEYS, f"game {label!r}", notes)
    if bad:
        label = g["name"] or g["id"] or "?"
        notes.add(f"game {label!r}", "has fields of the wrong type (" + ", ".join(bad)
                  + "); the entry was left out")
        return None
    return g


# ------------------------------------------------------------ folders ------

# The new program's rules for the sandbox root and a sandbox HOME
# (`config::folders`). A folder it refuses there stops the whole config
# from loading, so the script never writes one.
FOLDER_SYSTEM_TREES = ("/usr", "/etc", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/proc",
                       "/sys", "/dev", "/run", "/boot", "/root", "/var/run", "/var/lock",
                       "/var/lib", "/sysroot", "/ostree")
MOUNT_BASES = (REMOVABLE, "/var/mnt", "/mnt", "/media")
VOLATILE = ("/tmp", "/var/tmp", "/dev/shm", "/run")

# The reasons in the new program's words (its message up to the `: `),
# which crates/core/tests/migrate_output.rs compares with the core's.
ROOT_FOLDER = "must not be the root folder"
OVER_HOME = "must not be the home directory or a folder above it"
CONFIG_FOLDER = "must not be, lie in or hold podstage's config folder"
DATA_FOLDER = "must not be podstage's data folder or a folder above it"
STORES = "must not lie in podstage's data folder outside its homes folder"
MOUNT_BASE = ("must not be a folder drives mount in (/mnt, /media, /var/mnt, /run/media and "
              "a user's folder there)")
EMPTIED = "must not be or lie in a folder the system empties (/tmp, /var/tmp, /dev/shm, /run)"
SYSTEM = "must not be or lie in a system folder"
# A refused sandbox folder holds Steam logins and saves.
PERSONS_STEP = ("moving or re-pointing that folder is the person's step, never an agent's: an "
                "agent stops, reports the folder and this reason, and asks the person")


def in_tree(path: str, base: str) -> bool:
    """`path` is `base` or lies below it, by whole names."""
    return path == base or path.startswith(base.rstrip("/") + "/")


def xdg_folder(var: str, default: str, host_home: str) -> str:
    """The new program's folder from an XDG variable: its value when it
    is absolute (an empty or relative one is ignored), else `default`
    below the home; then `podstage`."""
    value = os.environ.get(var, "")
    base = value if value.startswith("/") else os.path.join(host_home, default)
    return os.path.join(base, "podstage")


class Folders:
    """The folder rules of the sandbox root and a sandbox HOME. Each path
    counts as written (`..` folded) and with its links resolved, the
    guarded folders too, as the new program judges it on this machine."""

    def __init__(self, host_home: str, config_dir: str, data_dir: str) -> None:
        self.host_home, self.config_dir, self.data_dir = host_home, config_dir, data_dir

    def homes(self) -> str:
        """The default sandbox root."""
        return os.path.join(self.data_dir, "homes")

    @staticmethod
    def spellings(path: str) -> list[str]:
        return [normalise(path) or path, os.path.realpath(path)]

    def holds(self, a: list[str], b: str) -> bool:
        return any(in_tree(y, x) for x in a for y in self.spellings(b))

    def within(self, a: list[str], b: str) -> bool:
        return any(in_tree(x, y) for x in a for y in self.spellings(b))

    def in_data(self, p: str) -> str:
        if any(in_tree(p, d) for d in self.spellings(self.homes())):
            return "homes"
        if any(in_tree(p, d) for d in self.spellings(self.data_dir)):
            return "stores"
        return "outside"

    def root_problem(self, root: str) -> str | None:
        """Why the new program refuses `root` (absolute) as the sandbox
        root, in its order; None when it takes it."""
        sp = self.spellings(root)
        if "/" in sp:
            return ROOT_FOLDER
        if self.holds(sp, self.host_home):
            return OVER_HOME
        if self.holds(sp, self.config_dir) or self.within(sp, self.config_dir):
            return CONFIG_FOLDER
        if self.holds(sp, self.data_dir):
            return DATA_FOLDER
        for p in sp:
            if p in MOUNT_BASES or os.path.dirname(p) == REMOVABLE:
                return MOUNT_BASE
            where = self.in_data(p)
            if where == "homes":
                continue
            if where == "stores":
                return STORES
            if any(in_tree(p, v) for v in VOLATILE) and not in_tree(p, REMOVABLE):
                return EMPTIED
            if p in SYSTEM_ROOTS or (any(in_tree(p, t) for t in FOLDER_SYSTEM_TREES)
                                     and not in_tree(p, REMOVABLE)):
                return SYSTEM
        return None

    def home_problem(self, home: str) -> str | None:
        """Why the new program refuses `home` (absolute) as a sandbox
        HOME, in its order; None when it takes it."""
        sp = self.spellings(home)
        if self.holds(sp, self.host_home):
            return OVER_HOME
        if "/" in sp:
            return ROOT_FOLDER
        if self.holds(sp, self.config_dir) or self.within(sp, self.config_dir):
            return CONFIG_FOLDER
        if self.holds(sp, self.data_dir):
            return DATA_FOLDER
        if any(self.in_data(p) == "stores" for p in sp):
            return STORES
        return None


# ------------------------------------------------------------ conversion ---

class Converter:
    def __init__(self, old: dict, host_home: str, folders: Folders | None = None) -> None:
        self.old = old
        self.host_home = host_home
        self.folders = folders or Folders(
            host_home, os.path.join(host_home, ".config", "podstage"),
            os.path.join(host_home, ".local", "share", "podstage"))
        # Targets are compared with the home resolved, as the old program and
        # the new core resolve it.
        self.host_home_real = os.path.realpath(host_home)
        self.notes = Notes(self.folders.data_dir)
        self.web_port = 47800
        self.unplaced: list[str] = []

    # -- settings ---------------------------------------------------------
    def settings(self) -> tuple[dict, dict, dict, set[str]]:
        old, n = self.old, self.notes
        own = "settings"
        unread(old, TOP_KEYS, own, n)
        exp_old = old.get("experimental", {})
        exp_old = exp_old if isinstance(exp_old, dict) else {}
        host: dict = {}
        # Each default is 0.11's, which a key the old file leaves out takes. 0.10 wrote
        # mouse_keyboard only when true, and its default off still passed the mouse on moonshine:
        # an explicit off is carried, a missing key passes mouse and keyboard.
        for key, default, legacy in (
                ("close_desktop_steam", True, None), ("close_desktop_steam_remote", False, None),
                ("preview_keep_last", True, None),
                ("mouse_keyboard", True, "mouse_input"), ("perf_metrics", True, "perf_metrics")):
            fallback = bool(exp_old.get(legacy, default)) if legacy else default
            v = typed(old, key, (bool,), fallback, own, n)
            if v != default:
                host[key] = v
        hold = typed(old, "guide_hold_ms", (int,), 2000, own, n)
        if not 0 <= hold <= 10000:
            n.add(own, "`guide_hold_ms` is outside 0 to 10000; the default is used")
            hold = 2000
        if hold != 2000:
            host["guide_hold_ms"] = hold

        app: dict = {}
        lang = typed(old, "language", (str,), "auto", own, n)
        if lang not in LANGUAGES:
            n.add(own, "`language` is not auto, en or de; auto is used")
            lang = "auto"
        app["language"] = lang
        dirs = typed(old, "game_dirs", (list,), [], own, n)
        kept = []
        for d in dirs:
            if isinstance(d, str) and folder_problem(d) is None:
                kept.append(d)
            else:
                n.add(own, "a folder of `game_dirs` is not an absolute path, ~ or ~/...; "
                      "it was left out")
        if kept:
            app["game_dirs"] = kept
        tray = typed(old, "tray_load", (str,), "always", own, n)
        if tray not in TRAY_LOADS:
            n.add(own, "`tray_load` is not always, window or off; always is used")
            tray = "always"
        if tray != "always":
            app["tray_load"] = tray
        if typed(old, "login_start_offered", (bool,), False, own, n):
            app["login_start_offered"] = True

        web: dict = {}
        old_web = old.get("web", {})
        if not isinstance(old_web, dict):
            n.add(own, "`web` is not a table; the defaults are used")
            old_web = {}
        unread(old_web, WEB_KEYS, own, n, "web.")
        enabled = old_web.get("enabled")
        if enabled is not None and not isinstance(enabled, bool):
            n.add(own, "`web.enabled` has the wrong type; LAN access is left undecided")
        if isinstance(enabled, bool):
            bind = old_web.get("bind", "lan")
            web["lan"] = enabled and bind == "lan"
        port = typed(old_web, "port", (int,), 47800, own, n)
        if not 1024 <= port <= 65535:
            n.add(own, "`web.port` is outside 1024 to 65535; the default is used")
            port = 47800
        if port != 47800:
            web["port"] = port
        if not typed(old_web, "access_requests", (bool,), True, own, n):
            web["access_requests"] = False

        flags: set[str] = set()
        for key, on in exp_old.items():
            if key == "hdr":
                if on:
                    flags.add("hdr")
            elif key not in ("mouse_input", "perf_metrics") and on:
                n.add(own, f"the experimental feature `{key}` has no counterpart "
                      "in the new program; it is not carried")
        return host, web, app, flags

    def sandbox_root(self, app: dict) -> str | None:
        """The root as written (valid), "" for the default, None when the
        old value cannot be used."""
        root = self.old.get("sessions_home_root", "")
        if not isinstance(root, str):
            self.notes.add("settings", "`sessions_home_root` is not text; it was not carried")
            return None
        if not root:
            return ""
        if folder_problem(root) is not None:
            self.notes.add("settings", "`sessions_home_root` is not an absolute path, ~ or "
                           "~/...; it was not carried")
            return None
        where = self.expand(root)
        problem = self.folders.root_problem(where)
        if problem is not None:
            shown = repr(root) + (f" ({where})" if where != root else "")
            self.notes.add("settings", f"`sessions_home_root` {shown} is refused by the new "
                           f"program: a sandbox root {problem}. It was not carried, and the "
                           f"sandboxes kept there were left out; {PERSONS_STEP}. They can be "
                           "carried once the root is in none of the refused classes")
            return None
        app["sandbox_root"] = root
        return root

    def expand(self, path: str) -> str:
        if path == "~":
            return self.host_home
        if path.startswith("~/"):
            return self.host_home.rstrip("/") + path[1:]
        return path

    # -- sandboxes --------------------------------------------------------
    def sandboxes(self, root: str | None) -> list[dict]:
        out: list[dict] = []
        names: set[str] = set()
        blocks: list[tuple[str, int]] = []
        web_port = self.web_port
        sessions = self.old.get("sessions", [])
        if not isinstance(sessions, list):
            self.notes.add("settings", "`sessions` is not a list; no sandbox was carried")
            return out
        taken = {s["name"] for s in sessions if isinstance(s, dict) and isinstance(s.get("name"), str)}
        for raw in sessions:
            if not isinstance(raw, dict):
                self.notes.add("settings", "an entry of `sessions` is not a table; "
                               "it was left out")
                continue
            old_name = raw.get("name")
            owner = f"sandbox {old_name!r}"
            if not isinstance(old_name, str) or not SANDBOX_NAME.fullmatch(old_name) \
                    or len(old_name) > 64:
                self.notes.add(owner, "the name is not 1 to 64 characters of A-Z, a-z, "
                               "0-9, _ and -; the sandbox was left out")
                continue
            sb = self.one_sandbox(raw, old_name, owner, root, taken)
            if sb is None:
                continue
            if sb["name"] in names:
                self.notes.add(owner, "the name is used twice; the later entry was left out")
                continue
            base = sb["port_base"]
            clash = next((o for o, b in blocks if overlaps(b, base)), None)
            if clash is not None:
                self.notes.add(owner, f"its port block overlaps the one of {clash!r}; the "
                               "sandbox was left out. Give it another port_base and add it "
                               "again with `podstage sandbox add`")
                continue
            if web_port in [base + o for o in PORT_BLOCK]:
                self.notes.add(owner, f"its port block contains the web port {web_port}; "
                               "the sandbox was left out")
                continue
            names.add(sb["name"])
            blocks.append((old_name, base))
            out.append(sb)
        return out

    def one_sandbox(self, raw: dict, old_name: str, owner: str, root: str | None,
                    taken: set) -> dict | None:
        n = self.notes
        name = old_name
        unread(raw, SESSION_KEYS, owner, n)
        home = raw.get("home", "")
        if not isinstance(home, str):
            n.add(owner, "`home` is not text; the sandbox was left out")
            return None
        if name in RESERVED_SANDBOX:
            used = set(taken)
            name = f"{old_name}-sandbox"
            k = 2
            while name in used:
                name, k = f"{old_name}-sandbox-{k}", k + 1
            if not home:
                home = old_name
            n.add(owner, f"the name is reserved by the new API; it is now {name!r}. Its "
                  f"folder is still found: `home` is {home!r}. Save vaults and own copies "
                  f"are filed under the old name",
                  moves("saves", (), old_name, name, True)
                  + moves("own", (), old_name, name, True),
                  PHASE_SANDBOX)
        problem = home_problem(home)
        if problem is not None:
            n.add(owner, f"`home` {problem}; the sandbox was left out")
            return None
        # Where the HOME is, when the config says; the new program's default
        # root otherwise, which is where its rules look.
        if home.startswith("/") or home.startswith("~"):
            where: str | None = self.expand(home)
        elif root is None:
            n.add(owner, "its sandbox folder root could not be carried (see settings); "
                  "the sandbox was left out")
            return None
        elif root:
            where = os.path.join(self.expand(root), home or name)
        else:
            where = None
        judged = where or os.path.join(self.folders.homes(), home or name)
        problem = self.folders.home_problem(judged)
        if problem is not None:
            shown = home if home.startswith(("/", "~")) else judged
            shown = repr(shown) + (f" ({judged})" if judged != shown else "")
            n.add(owner, f"its HOME {shown} is refused by the new program: a sandbox HOME "
                  f"{problem}. The sandbox was left out; {PERSONS_STEP}. It can be added "
                  "again once its HOME is in none of the refused classes")
            return None
        if where is None:
            self.unplaced.append(name if not home else f"{name} (folder {home})")
        sb: dict = {"name": name, "home": home}
        if where is not None:
            sb["_home_ref"] = Raw(shlex.quote(where))
            sb["_home_label"] = where
        elif folder_name_ok(home or name):
            sb["_home_ref"] = data(f"homes/{home or name}")
            sb["_home_label"] = f"homes/{home or name}"
        res = raw.get("resolution", "deck")
        res = res if isinstance(res, str) else "deck"
        m = RESOLUTION.fullmatch(res)
        if res in PRESETS or res == "ask":
            pass
        elif m:
            res = f"{m.group(1)}x{m.group(2)}@{m.group(3) or 60}"
        else:
            n.add(owner, "`resolution` is not a preset, WxH@R or ask; deck is used")
            res = "deck"
        sb["resolution"] = res
        dyn = typed(raw, "dynamic_resolution", (bool,), True, owner, n)
        sb["dynamic_resolution"] = dyn and res != "ask"
        base = raw.get("sunshine_port_base", 47989)
        if isinstance(base, bool) or not isinstance(base, int) or not PORT_MIN <= base <= PORT_MAX:
            n.add(owner, "its port base is not a number from 1024 to 64000; the sandbox was "
                  "left out")
            return None
        sb["port_base"] = base
        apps = raw.get("app_ids", [])
        if isinstance(apps, list) and all(
                isinstance(a, int) and not isinstance(a, bool) and 0 <= a < 2 ** 32
                for a in apps):
            sb["apps"] = list(apps)
        else:
            n.add(owner, "`app_ids` is not a list of app ids; all apps are shared")
            sb["apps"] = []
        sb["preview_interval_s"] = bounded(raw, "preview_interval_s", 10, 0, U32, owner, n)
        mounts = raw.get("extra_mounts", [])
        if isinstance(mounts, list) and all(isinstance(x, str) for x in mounts):
            sb["extra_mounts"] = list(mounts)
        else:
            n.add(owner, "`extra_mounts` is not a list of text; it was not carried")
            sb["extra_mounts"] = []
        sb["library_rw"] = typed(raw, "library_rw", (bool,), False, owner, n)
        sb["steam"] = typed(raw, "steam", (bool,), True, owner, n)
        surface = raw.get("surface", "bigpicture")
        if surface not in SURFACES:
            n.add(owner, "`surface` is not bigpicture or podstage; bigpicture is used")
            surface = "bigpicture"
        sb["surface"] = surface
        sb["fec_percent"] = bounded(raw, "moonshine_fec_percent", -1, -1, 100, owner, n)
        for old_key, key in (("moonshine_keyboard_layout", "keyboard_layout"),
                             ("moonshine_keyboard_variant", "keyboard_variant")):
            sb[key] = typed(raw, old_key, (str,), "", owner, n)
        sb["disconnect_grace_min"] = bounded(raw, "moonshine_disconnect_grace_min", 10, 0,
                                             U32, owner, n)
        sb["_old_name"] = old_name
        sb["_autostart"] = raw.get("autostart_game", "")
        hidden = raw.get("hidden_games", [])
        if not (isinstance(hidden, list) and all(isinstance(h, str) for h in hidden)):
            n.add(owner, "`hidden_games` is not a list of ids; it was not carried")
            hidden = []
        sb["_hidden"] = hidden
        if raw.get("backend", "sunshine") != "sunshine":
            n.add(owner, f"the stream backend {raw['backend']!r} is not carried: the new "
                  "program has one stream path and no backend key")
        if raw.get("sunshine_extra"):
            n.add(owner, "`sunshine_extra` (settings of the old stream server) is not "
                  "carried")
        if raw.get("stream_name"):
            n.add(owner, "`stream_name` is not carried: the host name is `host.name` and "
                  "is the same for every sandbox")
        return sb

    # -- games ------------------------------------------------------------
    def games(self, sandboxes: list[dict]) -> list[dict]:
        n = self.notes
        sessions = [s for s in self.old.get("sessions", []) if isinstance(s, dict)]
        entries: list[dict] = []   # {game, origin, content, had}
        top = self.old.get("games", [])
        top = top if isinstance(top, list) else []
        for raw in top:
            g = old_game(raw, "games", n)
            if g is None:
                continue
            had = [s.get("name") for s in sessions
                   if g["id"] not in listify(s.get("hidden_games"))]
            entries.append({"game": g, "origin": g["id"], "content": None, "had": had,
                            "clash": False})
        taken = {e["game"]["id"] for e in entries}
        starts: dict = {}
        lists = []
        for s in sessions:
            sname = s.get("name")
            glist = s.get("games", [])
            glist = glist if isinstance(glist, list) else []
            parsed = [old_game(r, f"sandbox {sname!r}", n) for r in glist]
            parsed = [g for g in parsed if g is not None]
            lists.append((sname, parsed))
            taken |= {g["id"] for g in parsed}
        for sname, parsed in lists:
            listed: dict[str, dict] = {}
            for g in parsed:
                content = json.dumps({k: v for k, v in g.items() if k != "autostart"},
                                     sort_keys=True)
                keep = next((e for e in entries if e["content"] == content
                             and e["origin"] == g["id"]), None)
                if keep is None:
                    gid = g["id"]
                    if any(e["game"]["id"] == gid for e in entries):
                        gid = slug(f"{g['id']}-{sname}", taken)
                        taken.add(gid)
                    keep = {"game": {**g, "id": gid}, "origin": g["id"],
                            "content": content, "had": [], "clash": gid != g["id"]}
                    entries.append(keep)
                if sname not in keep["had"]:
                    keep["had"].append(sname)
                if listed.setdefault(g["id"], keep) is not keep:
                    raise ValueError(f"sandbox {sname!r} lists the game id {g['id']!r} "
                                     "twice with different content; the old program "
                                     "refuses that too")
                if g["autostart"] and sname not in starts:
                    starts[sname] = keep["game"]["id"]
        for sb in sandboxes:
            sb["_autostart"] = (sb["_autostart"] if isinstance(sb["_autostart"], str)
                                else "") or starts.get(sb["_old_name"], "")
        hide = self.hide_twins(entries, sessions, sandboxes)
        return self.finish_games(entries, hide, sandboxes)

    def shortcut_id(self, g: dict) -> int:
        """Steam's shortcut id (the old program's `shortcut_appid`): crc32
        over the quoted exe and the name, top bit set. The exe is the
        target for proton, else the stub path, which carries the id."""
        if g["kind"] == "proton":
            exe = expand_value(g["target"].strip(), self.host_home_real)
        else:
            exe = f"{SANDBOX_HOME}/.local/share/podstage/launchers/{g['id']}.sh"
        return zlib.crc32(f'"{exe}"{g["name"]}'.encode()) | 0x80000000

    def hide_twins(self, entries: list[dict], sessions: list[dict],
                   sandboxes: list[dict]) -> dict[str, list[str]]:
        """The old program's rule (config_migrate._hide, ported as it is):
        entries on one listed id or on one name (case-folded), kind and
        expanded target are one group; each sandbox keeps the members it
        listed, one per Steam shortcut, then every further member that
        neither shares a listed id or key with a shown one nor sits on a
        shown shortcut, and hides the rest. An autostart on a hidden member
        moves to the one shown on its shortcut."""
        n = self.notes
        parent = list(range(len(entries)))

        def find(i: int) -> int:
            while parent[i] != i:
                parent[i] = parent[parent[i]]
                i = parent[i]
            return i

        def key(e: dict) -> tuple:
            g = e["game"]
            return (g["name"].casefold(), g["kind"],
                    expand_value(g["target"].strip(), self.host_home_real))

        first: dict[tuple, int] = {}
        for i, e in enumerate(entries):
            for link in (("id", e["origin"]), ("key", key(e))):
                j = first.setdefault(link, i)
                parent[find(i)] = find(j)
        groups: dict[int, list[int]] = {}
        for i in range(len(entries)):
            groups.setdefault(find(i), []).append(i)
        hide: dict[str, list[str]] = {}
        by_old = {sb["_old_name"]: sb for sb in sandboxes}
        for group in groups.values():
            if len(group) < 2 or all(entries[i]["content"] is None for i in group):
                continue
            appid = {i: self.shortcut_id(entries[i]["game"]) for i in group}
            links = {i: {("id", entries[i]["origin"]), ("key", key(entries[i]))}
                     for i in group}
            for s in sessions:
                sname = s.get("name")
                mine = ([i for i in group if entries[i]["content"] is not None
                         and sname in entries[i]["had"]]
                        or [i for i in group if entries[i]["content"] is None
                            and sname in entries[i]["had"]])
                shown: list[int] = []
                on: dict[int, int] = {}
                for i in mine:
                    if appid[i] not in on:
                        on[appid[i]] = i
                        shown.append(i)
                seen: set = set().union(*(links[i] for i in shown))
                for i in group:
                    if i not in shown and not links[i] & seen and appid[i] not in on:
                        on[appid[i]] = i
                        shown.append(i)
                        seen |= links[i]
                for i in group:
                    if i in shown:
                        continue
                    g = entries[i]["game"]
                    hide.setdefault(sname, []).append(g["id"])
                    twin = next((j for j in shown if key(entries[j]) == key(entries[i])),
                                None)
                    if twin is None:
                        twin = on.get(appid[i])
                    if twin is not None:
                        n.add(f"sandbox {sname!r}",
                              f"the game {g['name']!r} ({g['id']}) is hidden here: "
                              f"{entries[twin]['game']['id']!r} is the same game (name, "
                              "kind and target) or on the same Steam shortcut and is shown "
                              "instead")
                    else:
                        n.add(f"sandbox {sname!r}",
                              f"the game {g['name']!r} ({g['id']}) is hidden here: another "
                              f"game was listed under the id {entries[i]['origin']!r} and "
                              "this sandbox shows that one")
                sb = by_old.get(sname)
                if sb is not None and sb["_autostart"]:
                    start = next((i for i in group
                                  if entries[i]["game"]["id"] == sb["_autostart"]), None)
                    if start is not None and start not in shown and appid[start] in on:
                        moved = entries[on[appid[start]]]["game"]["id"]
                        n.add(f"sandbox {sname!r}",
                              f"its autostart game {sb['_autostart']!r} is hidden here; the "
                              f"autostart is now {moved!r}, the entry on its Steam shortcut")
                        sb["_autostart"] = moved
        return hide

    def id_moves(self, e: dict, new: dict, old_id: str, sandboxes: list[dict]) -> tuple:
        """The commands and the loss for an entry whose folders are keyed by
        `old_id` and now by `new["id"]`: per sandbox that had it the save
        vault, the own copies and (umu on a prefix of the sandbox) the
        prefix folder `Games/umu/podstage-<id>` of its HOME; for a top-level
        entry also its state folder and shared vault. A native or umu
        shortcut id derives from the launcher path, which carries the id:
        that cannot be moved."""
        new_id = new["id"]
        commands: list[str] = []
        top = e["content"] is None
        if top:
            commands += moves("games", (), old_id, new_id)
            commands += moves("saves", ("_shared",), old_id, new_id)
        umu_own = (new["kind"] == "umu" and new["prefix_mode"] == "parallel"
                   and not trim(new["env"].get("WINEPREFIX", "")))
        shortcuts = False
        for sb in sandboxes:
            if not top and sb["_old_name"] not in e["had"]:
                continue
            commands += moves("saves", (sb["name"],), old_id, new_id)
            commands += moves("own", (sb["name"],), old_id, new_id)
            ref = sb.get("_home_ref")
            if umu_own and ref is not None and folder_name_ok(old_id) \
                    and folder_name_ok(new_id):
                label = sb["_home_label"]
                commands.append(move(below(ref, f"Games/umu/podstage-{old_id}"),
                                     below(ref, f"Games/umu/podstage-{new_id}"),
                                     f"{label}/Games/umu/podstage-{old_id}",
                                     f"{label}/Games/umu/podstage-{new_id}"))
            shortcuts = shortcuts or new["kind"] != "proton"
        loss = ""
        if shortcuts:
            loss = (" The Steam shortcut of a native or umu game takes its id from the "
                    "launcher path, which carries the game id: in each sandbox the "
                    "renamed game is a new shortcut, and play time, the Steam Input "
                    "layout and artwork of the old one stay with the old shortcut (no "
                    "command moves them)")
        if not all(folder_name_ok(x) for x in (old_id, new_id)):
            commands = []
            loss += (". The old id cannot be one folder name, so no command is printed "
                     "for its folders")
        return commands, loss

    def finish_games(self, entries, hide, sandboxes) -> list[dict]:
        n = self.notes
        final: list[dict] = []
        taken = {e["game"]["id"] for e in entries}
        order: list[tuple[dict, str, str]] = []
        for e in entries:
            g = e["game"]
            label = g["name"] or g["id"] or "?"
            owner = f"game {label!r} ({e['origin']})"
            new = self.new_game(g, owner, e["content"] is not None)
            if new is None:
                continue
            gid = new["id"]
            seen = {x["id"] for x in final}
            reasons = []
            if e["clash"]:
                reasons.append(f"two sandboxes listed different games under the id "
                               f"{e['origin']!r}; this one was given a new id")
            if not valid_game_id(gid) or gid in seen:
                fresh = slug(new["name"], taken | seen)
                reasons.append("the id " + repr(gid) + (
                    " is reserved by the new API" if gid in RESERVED_GAME else
                    " is already used" if gid in seen else
                    " is not a valid id (lower-case letters, digits and -)"))
                new["id"] = fresh
                taken.add(fresh)
            if new["id"] != e["origin"]:
                commands, loss = self.id_moves(e, new, e["origin"], sandboxes)
                n.add(owner, "; ".join(reasons) + f"; it is now {new['id']!r}. Its folders "
                      "are keyed by the old id, and so are its keys in `game-appids.json`, "
                      "`own-prefix-stamps.json` and `played.json` of each sandbox HOME; "
                      "the script rekeys none of them." + loss, commands)
            order.append((new, g["id"], new["id"]))
            final.append(new)
        ids = {x["id"] for x in final}
        old_to_new: dict[str, str] = {}
        for new, old_id, new_id in order:
            old_to_new.setdefault(old_id, new_id)
        for sb in sandboxes:
            owner = f"sandbox {sb['_old_name']!r}"
            hidden = [h for h in listify(sb.pop("_hidden")) if isinstance(h, str)]
            hidden += [h for h in hide.get(sb["_old_name"], []) if h not in hidden]
            hidden = [old_to_new.get(h, h) for h in hidden]
            keep = [h for h in hidden if h in ids]
            lost = [h for h in hidden if h not in ids]
            if lost:
                n.add(owner, "`hidden_games` names a game that is not in the new list ("
                      + ", ".join(lost) + "); the name was dropped")
            sb["hidden_games"] = list(dict.fromkeys(keep))
            raw_auto = sb.pop("_autostart")
            auto = old_to_new.get(raw_auto, raw_auto)
            if auto and auto not in ids:
                n.add(owner, "`autostart_game` names a game that is not in the new list; "
                      "no game starts with the session")
                auto = ""
            sb["autostart_game"] = auto
            sb.pop("_old_name")
        return final

    def new_game(self, g: dict, owner: str, legacy: bool) -> dict | None:
        """The new entry for `g`. `legacy`: the entry was listed below a
        sandbox, which is where the old program's per-sandbox prefix, umu
        default folder, source and cleared tool rules apply; a top-level
        entry keeps what it stores."""
        n = self.notes
        kind = g["kind"]
        if kind not in GAME_KINDS:
            n.add(owner, f"the kind {kind!r} is unknown; the game was left out")
            return None
        env = dict(g["env"])
        out: dict = {"id": g["id"], "name": g["name"], "kind": kind, "target": g["target"]}
        compat_tool = g["compat_tool"] if (kind == "proton" or not legacy) else ""
        key = {"proton": "STEAM_COMPAT_DATA_PATH", "umu": "WINEPREFIX"}.get(kind)
        env_prefix = bool(key and trim(env.get(key, "")))
        shared_prefix = trim(g["shared_prefix"]) if kind == "proton" else ""
        umu_prefix = trim(g["prefix"]) if kind == "umu" else ""
        path = ""
        if kind == "native":
            mode = "none"
        elif shared_prefix or umu_prefix:
            mode, path = "desktop", shared_prefix or umu_prefix
        elif legacy or g["prefix_per_sandbox"] or env_prefix:
            mode = "parallel"
        else:
            mode = "shared"
        if kind == "umu" and mode == "parallel" and not env_prefix and \
                (g["umu_legacy_prefix"] or legacy):
            folder = env.get("GAMEID") or "umu-default"
            env["WINEPREFIX"] = f"{SANDBOX_HOME_VAR}/Games/umu/{folder}"
            n.add(owner, "it ran on umu-run's default prefix folder "
                  f"`Games/umu/{folder}` inside each sandbox HOME. The new program would "
                  f"use `Games/umu/podstage-{g['id']}`, an empty prefix, so the game is "
                  f"written with env WINEPREFIX={env['WINEPREFIX']}, which keeps it on "
                  "its folder. Nothing is moved")
        if kind == "umu" and mode == "desktop" and trim(env.get("WINEPREFIX", "")):
            n.add(owner, "it has a desktop prefix and a WINEPREFIX in env; the new "
                  "program needs one of them. The game was left out. Add it again with "
                  "`podstage game add`, either with the desktop prefix and no WINEPREFIX, "
                  "or with a parallel prefix and the WINEPREFIX")
            return None
        out["args"], out["workdir"] = g["args"], g["workdir"]
        out["env"], out["compat_tool"] = env, compat_tool
        out["prefix_mode"], out["prefix_path"] = mode, path
        # The mode a desktop game returns to, 0.10's prefix_per_sandbox;
        # shared is the key's default. 0.10's own conversion never set it
        # for a desktop game, so a 0.9.5 one returns to shared.
        if mode == "desktop" and g["prefix_per_sandbox"]:
            out["prefix_base"] = "parallel"
        out["mounts"] = list(g["mounts"])
        art = {k: v for k, v in g["art"].items() if k in ART_SLOTS and v}
        if set(g["art"]) - set(ART_SLOTS):
            n.add(owner, "it has art for a slot the new program does not know; that "
                  "picture was dropped")
        out["art"] = art
        lock = g["host_lock"]
        if lock:
            new_lock, why, used = read_pattern(lock)
            if new_lock is None:
                n.add(owner, f"`host_lock` {why}; the game was left out. Add it again with "
                      "`podstage game add` and a pattern the Rust regex syntax reads "
                      "(no lookaround, no backreferences)")
                return None
            if has_anchor_dollar(lock):
                n.add(owner, "`host_lock` has a `$`: Python also matches it before a final "
                      "newline, the new engine only at the very end. The text it is "
                      "matched against does not end in a newline, so the meaning is the "
                      "same")
            if new_lock != lock:
                how = [CONSTRUCTS[r].rewrite for r in dict.fromkeys(used)
                       if CONSTRUCTS[r].rewrite]
                why = f" ({'; '.join(how)})" if how else ""
                n.add(owner, f"`host_lock` was rewritten for the new pattern engine{why}: "
                      f"`{lock}` became `{new_lock}`")
            differ = list(dict.fromkeys(CONSTRUCTS[r].difference for r in used
                                        if CONSTRUCTS[r].difference))
            if differ:
                n.add(owner, f"{DIFFERS}: {'. '.join(differ)}")
            lock = new_lock
        out["host_lock"] = lock
        out["saves"] = [dict(p) for p in g["saves"]]
        out["own_files"] = list(g["own_files"])
        out["desktop_appid"] = g["desktop_appid"]
        source = g["source"]
        if legacy and not source:
            source = "desktop-steam" if g["desktop_appid"] else "manual"
        out["source"], out["source_ref"] = source, g["source_ref"]
        out["proton_drift_ok"], out["save_sync"] = g["proton_drift_ok"], g["save_sync"]
        problems = game_problems(out)
        if problems:
            n.add(owner, "the new program would refuse it, so it was left out: "
                  + "; ".join(dict.fromkeys(problems)) + ". Add it again with "
                  "`podstage game add` once that is changed")
            return None
        return out


def expand_value(value: str, host_home: str) -> str:
    """`~`, `${HOST_HOME}` and `${SANDBOX_HOME}` resolved the way the old
    program's `gamepaths.expand` does."""
    if value == "~" or value.startswith("~/"):
        value = host_home + value[1:]
    return value.replace(HOST_HOME_VAR, host_home).replace(SANDBOX_HOME_VAR, SANDBOX_HOME)


def has_anchor_dollar(pattern: str) -> bool:
    """`pattern` has a `$` that is an anchor (not escaped, not in a class)."""
    in_class = False
    i = 0
    while i < len(pattern):
        c = pattern[i]
        if c == "\\":
            i += 2
            continue
        if in_class:
            in_class = c != "]"
        elif c == "[":
            in_class = True
            if pattern.startswith("^]", i + 1):
                i += 2
            elif pattern.startswith("]", i + 1):
                i += 1
        elif c == "$":
            return True
        i += 1
    return False


def listify(value) -> list:
    return value if isinstance(value, list) else []


def moves(area: str, scope: tuple[str, ...], old: str, new: str,
          holds_games: bool = False) -> list[str]:
    """The command that moves `area/[scope/]old` to `.../new` below the data
    folder; none when a part cannot be one folder name."""
    if not all(folder_name_ok(x) for x in (*scope, old, new)):
        return []
    base = "/".join([area, *scope])
    return [move(data(f"{base}/{old}"), data(f"{base}/{new}"),
                 f"{base}/{old}", f"{base}/{new}", holds_games)]


def overlaps(a: int, b: int) -> bool:
    return any(a + x == b + y for x in PORT_BLOCK for y in PORT_BLOCK)


def convert(old: dict, host_home: str, config_dir: str | None = None,
            data_dir: str | None = None) -> tuple[dict, Notes]:
    """The new config as a dict (sections as in podstage.toml) and the
    notes on what was not carried. `config_dir` and `data_dir` are the new
    program's folders, by default those below `host_home`."""
    version = old.get("config_version", 1)
    if isinstance(version, bool) or not isinstance(version, int):
        raise ValueError("config_version is not an integer")
    if version > 2:
        raise ValueError(f"config_version {version} was written by a newer podstage")
    folders = None
    if config_dir and data_dir:
        folders = Folders(host_home, config_dir, data_dir)
    c = Converter(old, host_home, folders)
    old_web = old.get("web", {})
    if isinstance(old_web, dict) and isinstance(old_web.get("port"), int) \
            and 1024 <= old_web["port"] <= 65535:
        c.web_port = old_web["port"]
    host, web, app, flags = c.settings()
    root = c.sandbox_root(app)
    if not root:
        homes = c.folders.homes()
        problem = c.folders.root_problem(homes)
        if problem is not None:
            raise ValueError(f"the sandbox root the new program would use, {homes!r}, is "
                             f"refused by it: a sandbox root {problem}, so no config loads. "
                             f"It holds the sandbox folders; {PERSONS_STEP}. The script "
                             "carries the config once that folder is in none of the "
                             "refused classes")
    sandboxes = c.sandboxes(root)
    if c.unplaced:
        c.notes.add("Sandbox folders",
                    "the config names no folder for the sandboxes. 0.10 kept them in "
                    "`homes/` next to the source checkout, or in the data folder's "
                    "`homes/` when installed as a package or AppImage. The new program "
                    "looks in <data folder>/homes/<folder> for: " + ", ".join(c.unplaced)
                    + ", and the printed commands for a HOME (the umu prefix folders) "
                    "assume the same place. A sandbox whose folder is elsewhere (a "
                    "checkout install keeps them in the checkout's `homes/`) needs its "
                    "`home` in podstage.toml set to the absolute path before the first "
                    "start, and those commands need that path in place of "
                    '`"$D"/homes/<folder>`; otherwise the new program creates an empty '
                    "folder and Steam asks for a login again")
    games = c.games(sandboxes)
    sandboxes = [{k: sb[k] for k in SANDBOX_KEYS} for sb in sandboxes]
    cfg = {"host": host, "web": web, "app": app, "experimental": sorted(flags),
           "sandbox": sandboxes, "game": games}
    general(c.notes)
    return cfg, c.notes


def general(notes: Notes) -> None:
    notes.add("Not carried by design",
              "Devices and their tokens, the Moonlight pairings and the web credentials of "
              "the old version. Devices pair again with the new host, which has a new "
              "identity")
    notes.add("Not carried by design",
              "The stream server's own settings, the stream backend choice, "
              "`retired_port_bases`")
    notes.add("Not touched",
              "Sandbox folders, prefixes, save vaults, own copies, overlays and the game "
              "folders under the data folder stay where they are. The new program finds "
              "them by the sandbox name, the game id and the HOME written above; what it "
              "does not find is listed under its sandbox or game")


# --------------------------------------------------------------- writing ---

_ESC = {"\\": "\\\\", '"': '\\"', "\b": "\\b", "\t": "\\t", "\n": "\\n", "\f": "\\f",
        "\r": "\\r"}


def tstr(s: str) -> str:
    out = []
    for c in s:
        if c in _ESC:
            out.append(_ESC[c])
        elif ord(c) < 0x20 or ord(c) == 0x7F:
            out.append(f"\\u{ord(c):04X}")
        else:
            out.append(c)
    return '"' + "".join(out) + '"'


def tval(v) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, str):
        return tstr(v)
    if isinstance(v, list):
        return "[" + ", ".join(tval(x) for x in v) + "]"
    raise TypeError(type(v))


def tkey(k: str) -> str:
    return k if re.fullmatch(r"[A-Za-z0-9_-]+", k) else tstr(k)


def table(lines: list[str], header: str, body: dict, skip=()) -> None:
    lines.append("")
    lines.append(header)
    for k, v in body.items():
        if k not in skip:
            lines.append(f"{tkey(k)} = {tval(v)}")


def render(cfg: dict) -> str:
    """The file form: only keys that differ from the default are written,
    except every key of a sandbox and `app.language`."""
    lines = [f"schema = {SCHEMA}"]
    for name in ("host", "web"):
        if cfg[name]:
            table(lines, f"[{name}]", cfg[name])
    table(lines, "[app]", cfg["app"])
    if cfg["experimental"]:
        table(lines, "[experimental]", {k: True for k in cfg["experimental"]})
    for sb in cfg["sandbox"]:
        table(lines, "[[sandbox]]", sb)
    for g in cfg["game"]:
        always = ("id", "name", "kind", "target", "prefix_mode")
        body = {k: v for k, v in g.items() if k in always
                or (v not in ("", [], {}, 0, False) and k not in ("env", "art", "saves"))}
        if g["save_sync"] is False:
            body["save_sync"] = False
        else:
            body.pop("save_sync", None)
        table(lines, "[[game]]", body)
        if g["env"]:
            table(lines, "[game.env]", g["env"])
        if g["art"]:
            table(lines, "[game.art]", g["art"])
        for pair in g["saves"]:
            table(lines, "[[game.saves]]", {k: v for k, v in pair.items() if v})
    return "\n".join(lines) + "\n"


# ------------------------------------------------------------------- cli ---

def read_old(path: str) -> dict:
    with open(path, "rb") as f:
        return tomllib.load(f)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="podstage_migrate.py",
        description="Reads the config of podstage 0.9.5 or 0.10 and writes a podstage.toml. "
                    "Reads only; changes, moves and deletes nothing; never overwrites.")
    ap.add_argument("old_config", metavar="OLD_CONFIG", help="the old config.toml")
    ap.add_argument("--out", default="podstage.toml",
                    help="the file to create (default: ./podstage.toml); must not exist")
    ap.add_argument("--dry-run", action="store_true",
                    help="print the file and the list, write nothing")
    args = ap.parse_args(argv)

    if os.path.lexists(args.out):
        print(f"refused: {args.out} exists; the script never overwrites. "
              "Name another file with --out.", file=sys.stderr)
        return 2
    try:
        old = read_old(args.old_config)
    except OSError as e:
        print(f"cannot read {args.old_config}: {e.strerror}", file=sys.stderr)
        return 1
    except UnicodeDecodeError:
        print(f"{args.old_config} is not UTF-8 text; nothing was written.", file=sys.stderr)
        return 1
    except tomllib.TOMLDecodeError as e:
        print(f"{args.old_config} is not valid TOML: {e}; nothing was written.",
              file=sys.stderr)
        return 1
    host_home = os.path.expanduser("~")
    config_dir = xdg_folder("XDG_CONFIG_HOME", ".config", host_home)
    try:
        cfg, notes = convert(old, host_home, config_dir,
                             xdg_folder("XDG_DATA_HOME", ".local/share", host_home))
        text = render(cfg)
    except ValueError as e:
        print(f"refused: {e}; nothing was written.", file=sys.stderr)
        return 1
    except (TypeError, KeyError, AttributeError, IndexError) as e:
        print(f"refused: the config has a shape the script cannot read "
              f"({type(e).__name__}); nothing was written.", file=sys.stderr)
        return 1
    summary = f"{len(cfg['sandbox'])} sandboxes and {len(cfg['game'])} games carried."
    if args.dry_run:
        print("Dry run: nothing is written. The file would be:\n")
        print(text)
        print(summary)
    else:
        try:
            fd = os.open(args.out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
        except OSError as e:
            print(f"cannot create {args.out}: {e.strerror}; nothing was written.",
                  file=sys.stderr)
            return 1
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(text)
        except OSError as e:
            # The one removal the script does: its own, partly written output.
            os.unlink(args.out)
            print(f"cannot write {args.out}: {e.strerror}; the partial file was removed.",
                  file=sys.stderr)
            return 1
        print(f"Wrote {args.out}. {summary}")
        print("Check it, then copy it to the config folder of the new program, where "
              "no podstage.toml may exist yet:")
        target = Raw(shlex.quote(os.path.join(config_dir, "podstage.toml")))
        print(f"  {copy_new(args.out, target)}")
    print("\nNot carried or changed:\n")
    print(notes.render())
    return 0


if __name__ == "__main__":
    sys.exit(main())
