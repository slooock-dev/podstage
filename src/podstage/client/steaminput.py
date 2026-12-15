"""The Steam Input layout of the client's shortcut on the Deck: the right
trackpad as a mouse whose click is a left click.

Steam takes a game's layout from ``configset_controller_neptune.vdf`` in
``steamapps/common/Steam Controller Configs/<account>/config/``: under
``controller_config`` one entry per game, a non-Steam shortcut keyed by its
lowercased name, ``"template"`` naming a file in
``controller_base/templates/``. Valve's "Gamepad with Mouse Trackpad"
(:data:`SOURCE`) moves the pointer with the right trackpad but binds its
click to R3; :data:`TEMPLATE` is that file with this one binding turned into
a left click, derived from the installed copy at each write.

Steam keeps the layouts in memory and may write them back on exit, so
:func:`write` refuses while Steam runs, as ``shortcut.write`` does. Only our
entry changes; the rest of the file stays byte-identical. A layout the user
made in Steam (an entry with more than a ``template``) is kept.
"""

import re
import stat
from collections.abc import Iterable
from pathlib import Path
from typing import NamedTuple

from . import shortcut

SOURCE = "controller_neptune_gamepad+mouse.vdf"
TEMPLATE = "controller_neptune_podstage.vdf"
CONFIGSET = "configset_controller_neptune.vdf"

_BACKUP_SUFFIX = ".podstage-backup"
_R3 = re.compile(r'"binding"(\s+)"xinput_button JOYSTICK_RIGHT"')
# KeyValues text: quoted strings, braces, comments, whitespace; a BOM only
# at the start. Any other character (unquoted tokens, conditionals) fails
# the parse.
_TOKEN = re.compile(r'"(?:\\.|[^"\\])*"|[{}]|//[^\n]*|\s+')
_MAX_DEPTH = 32


class LayoutError(Exception):
    """The layout was not written; the configset is as it was."""


class _Malformed(ValueError):
    pass


class _Token(NamedTuple):
    text: str               # without the quotes
    start: int
    end: int
    quoted: bool


class _Entry(NamedTuple):
    """One key of an object. ``start``/``end`` span its value: the quoted
    string, or the object from ``{`` to ``}`` inclusive."""

    key: str
    start: int
    end: int
    children: "list[_Entry] | None"     # None for a string value
    value: str = ""


def _tokens(text: str) -> list[_Token]:
    out = []
    pos = 1 if text.startswith("\ufeff") else 0
    for m in _TOKEN.finditer(text, pos):
        if m.start() != pos:
            break
        pos = m.end()
        tok = m.group()
        if tok.startswith('"'):
            out.append(_Token(tok[1:-1], m.start(), m.end(), True))
        elif tok in ("{", "}"):
            out.append(_Token(tok, m.start(), m.end(), False))
    if pos != len(text):
        raise _Malformed(f"unexpected text at offset {pos}")
    return out


def _parse(text: str, root_key: str) -> tuple[list[_Entry], int]:
    """The entries of the top object ``root_key`` and the offset of its
    closing brace."""
    toks = _tokens(text)
    if not toks or not toks[0].quoted or toks[0].text.lower() != root_key:
        raise _Malformed(f'no "{root_key}" at the top')
    entries, pos, closing = _object(toks, 1, 0)
    if pos != len(toks):
        raise _Malformed("data after the top object")
    return entries, closing


def _object(toks: list[_Token], pos: int, depth: int) -> tuple[list[_Entry], int, int]:
    """``(entries, next token, offset of the closing brace)`` of the object
    opening at ``toks[pos]``."""
    if depth > _MAX_DEPTH or pos >= len(toks) or toks[pos].quoted or toks[pos].text != "{":
        raise _Malformed("object expected")
    pos += 1
    entries = []
    while pos < len(toks) and (toks[pos].quoted or toks[pos].text != "}"):
        key = toks[pos]
        if not key.quoted or pos + 1 >= len(toks):
            raise _Malformed("key expected")
        value = toks[pos + 1]
        if value.quoted:
            entries.append(_Entry(key.text, value.start, value.end, None, value.text))
            pos += 2
        elif value.text == "{":
            children, pos, closing = _object(toks, pos + 1, depth + 1)
            entries.append(_Entry(key.text, value.start, closing + 1, children))
        else:
            raise _Malformed("value expected")
    if pos >= len(toks):
        raise _Malformed("truncated")
    return entries, pos + 1, toks[pos].start


def configset(root: Path, account: str) -> Path:
    """The Deck layout file of ``account`` (the ``userdata`` dir name)."""
    return root / "steamapps" / "common" / "Steam Controller Configs" / account / "config" / CONFIGSET


# -- template ------------------------------------------------------------------

def derive(text: str) -> str:
    """Valve's :data:`SOURCE` with the right trackpad's click as a left
    click. Raises ``ValueError`` unless there is exactly one
    ``absolute_mouse`` group, it is the right trackpad's in a preset, and
    its one click binding is R3: a changed template is not guessed at."""
    entries, _ = _parse(text, "controller_mappings")
    mouse = [e for e in entries if e.key.lower() == "group" and e.children is not None
             and any(c.key.lower() == "mode" and c.value == "absolute_mouse" for c in e.children)]
    if len(mouse) != 1:
        raise ValueError(f"{len(mouse)} absolute_mouse groups, expected 1")
    group = mouse[0]
    gid = next((c.value for c in group.children or [] if c.key.lower() == "id"), "")
    on_right = any(
        b.key == gid and b.value == "right_trackpad active"
        for p in entries if p.key.lower() == "preset" and p.children is not None
        for s in p.children if s.key.lower() == "group_source_bindings" and s.children is not None
        for b in s.children)
    if not gid or not on_right:
        raise ValueError("the absolute_mouse group is not the right trackpad's")
    found = list(_R3.finditer(text, group.start, group.end))
    if len(found) != 1:
        raise ValueError(f"{len(found)} R3 bindings in the trackpad group, expected 1")
    m = found[0]
    return text[:m.start()] + f'"binding"{m.group(1)}"mouse_button LEFT"' + text[m.end():]


def _template(root: Path) -> None:
    """Write :data:`TEMPLATE` beside Valve's templates when it differs."""
    templates = root / "controller_base" / "templates"
    src = templates / SOURCE
    try:
        text = src.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise LayoutError(f"{src}: not found") from None
    except (OSError, UnicodeDecodeError) as e:
        raise LayoutError(f"{src}: {e}") from None
    try:
        made = derive(text)
    except ValueError as e:
        raise LayoutError(f"{src}: unexpected layout ({e})") from None
    dst = templates / TEMPLATE
    if dst.is_symlink():
        raise LayoutError(f"{dst}: is a symlink, left untouched")
    try:
        if dst.read_text(encoding="utf-8") == made:
            return
    except (OSError, UnicodeDecodeError):
        pass
    shortcut.atomic_write(dst, made.encode("utf-8"), 0o644)


# -- configset -------------------------------------------------------------------

def _entry_text(name: str, nl: str = "\n") -> str:
    return f'"{name}"{nl}\t{{{nl}\t\t"template"\t\t"{TEMPLATE}"{nl}\t}}'


def _updated(text: str, name: str) -> tuple[str, str]:
    """``(result, new text)``: our entry in ``text`` set to :data:`TEMPLATE`."""
    entries, closing = _parse(text, "controller_config")
    ours = [e for e in entries if e.key.lower() == name]
    if len(ours) > 1:
        raise _Malformed(f'{len(ours)} entries "{name}"')
    if not ours:
        nl = "\r\n" if "\r\n" in text else "\n"    # the file's own line ends
        lead = "" if text[:closing].endswith("\n") else nl
        return "added", f"{text[:closing]}{lead}\t{_entry_text(name, nl)}{nl}{text[closing:]}"
    entry = ours[0]
    if entry.children is None:
        raise _Malformed(f'"{name}" is not an object')
    if [c.key.lower() for c in entry.children] != ["template"] or entry.children[0].children:
        return "kept", text
    if entry.children[0].value == TEMPLATE:
        return "unchanged", text
    template = entry.children[0]
    return "updated", f'{text[:template.start]}"{TEMPLATE}"{text[template.end:]}'


def write(root: Path, account: str, name: str = shortcut.NAME) -> str:
    """Point the layout of the shortcut ``name`` of ``account`` in the
    Steam install ``root`` at :data:`TEMPLATE`. ``"added"``, ``"updated"``,
    ``"unchanged"`` or ``"kept"`` (a layout of the user's own).

    Raises :class:`LayoutError` with the configset untouched while Steam
    runs, when Valve's template is missing or changed shape, when the
    configset is a symlink, is not UTF-8 or does not parse, or holds the
    entry twice or as a string. The first change backs the file up once.
    An entry already ours re-derives the template too, so a template a Steam
    update removed comes back; a Valve template that changed shape then
    raises even though the old copy may still serve.
    """
    name = name.lower()
    if shortcut.steam_running():
        raise LayoutError("Steam is running; it would overwrite the layout on exit")
    path = configset(root, account)
    if path.is_symlink():
        raise LayoutError(f"{path}: is a symlink, left untouched")
    try:
        raw: bytes | None = path.read_bytes()
    except FileNotFoundError:
        raw = None
    except OSError as e:
        raise LayoutError(f"{path}: {e.strerror}") from None
    if raw:
        try:
            result, text = _updated(raw.decode("utf-8"), name)
        except (UnicodeDecodeError, _Malformed) as e:
            raise LayoutError(f"{path}: not a layout file ({e}), left untouched") from None
    else:
        result, text = "added", f'"controller_config"\n{{\n\t{_entry_text(name)}\n}}\n'
    if result in ("kept", "unchanged"):
        if result == "unchanged":
            _template(root)
        return result
    _template(root)
    path.parent.mkdir(parents=True, exist_ok=True)
    mode = stat.S_IMODE(path.stat().st_mode) if raw is not None else 0o644
    backup = path.with_name(path.name + _BACKUP_SUFFIX)
    if raw and not backup.exists():
        shortcut.atomic_write(backup, raw, mode)
    shortcut.atomic_write(path, text.encode("utf-8"), mode)
    return result


def install_all(accounts: Iterable[Path]) -> dict[str, str]:
    """:func:`write` for each ``userdata/<account>`` dir in ``accounts``.
    Configset path -> result or the error text."""
    out: dict[str, str] = {}
    for account in accounts:
        root = account.parent.parent
        try:
            out[str(configset(root, account.name))] = write(root, account.name)
        except (LayoutError, OSError) as e:
            out[str(configset(root, account.name))] = str(e) or type(e).__name__
    return out
