"""Build a sandbox game entry from a desktop shortcut, match the folder scan
to desktop shortcuts.

Writes nothing: :func:`build` returns the entry, the caller validates and
saves it. Paths come resolved from :mod:`hostshortcuts` and are written
``~/...`` (:func:`gamescan.home_relative`); the session serves both
spellings.
"""

from __future__ import annotations

import os
import shlex
from dataclasses import dataclass, field
from pathlib import Path

from .. import config
from . import games, gamescan, hostshortcuts, mo2, provisioner
from .hostshortcuts import HostShortcut
from .mo2 import Mo2Info

_MOSHORTCUT = "moshortcut://"


@dataclass
class Takeover:
    """What a takeover of ``shortcut`` makes; ``entry`` is None unless
    ``state`` is ``ready``. ``notes[0]`` names the refusal reason."""

    shortcut: HostShortcut
    entry: config.GameEntry | None
    state: str          # ready, no_prefix, tool_missing, taken, bad_path
    # Steam's own Proton in an overlay sandbox: the caller must switch the
    # sandbox to library_rw with the entry, or make no takeover.
    needs_library_rw: bool = False
    mo2: Mo2Info | None = None
    start: str = ""                 # MO2 title, "" for the window or no MO2
    own: list[str] = field(default_factory=list)
    not_taken: list[str] = field(default_factory=list)   # wrapper words
    notes: list[str] = field(default_factory=list)


def _share_problem(p: Path) -> str:
    """Why ``p`` cannot be shared writable, "" if it can. A ``:rw`` mount of
    the home or a folder above it would hand the game the whole home; a
    system path would hide the session's own system."""
    if games.is_system_path(p):
        return "is a system path"
    if games.host_home().is_relative_to(p):
        return "is the home or a folder above it"
    return ""


def _shown(p: Path) -> str:
    return "~" if p == games.host_home() else gamescan.home_relative(p)


def own_entries(raws: list[str]) -> list[str]:
    """``own_files`` lines: normalised through :func:`games.own_file_path`
    (one spelling per file, one copy key), ``~/...``, duplicates dropped."""
    out: list[str] = []
    for raw in raws:
        f = games.own_file_path(raw)
        line = gamescan.home_relative(Path(f)) if f else ""
        if line and line not in out:
            out.append(line)
    return out


def refusal(sc: config.SessionConfig, sh: HostShortcut,
            game_id: str | None = None) -> tuple[str, str]:
    """``(state, reason)``; ``("ready", "")`` when the takeover can be made.
    The entry ``game_id`` itself may hold the shortcut: refilling it is no
    second takeover. Cheap (no MO2 read, no folder walk): lists call it per
    shortcut, :func:`build` only for the one taken over."""
    holder = next((g for g in sc.games
                   if g.desktop_appid == sh.appid and g.id != game_id), None)
    if holder is not None:
        return "taken", f"already taken over in this sandbox by {holder.id!r}"
    if sh.state == "no_prefix":
        return "no_prefix", "never started on the desktop, it has no prefix yet"
    if sh.state == "tool_missing":
        tool = sh.tool or "(none set)"
        return "tool_missing", f"compat tool {tool} is not installed on the host"
    why = _path_problem(sh)
    if why:
        return "bad_path", why
    return "ready", ""


def needs_library_rw(sc: config.SessionConfig, sh: HostShortcut) -> bool:
    """``sh`` runs Steam's own Proton and ``sc`` mounts the libraries as
    overlays: the takeover must switch ``sc`` to ``library_rw``."""
    return provisioner.compat_tool_usable(sh.tool, set()) and not sc.library_rw


def entry_needs_library_rw(sc: config.SessionConfig, g: config.GameEntry) -> bool:
    """:func:`needs_library_rw` for an entry already taken over, copied into
    ``sc``: without the switch the overlay sandbox would upgrade the
    desktop's prefix with its own Proton build."""
    return (games.takes_over(g) and not sc.library_rw
            and provisioner.compat_tool_usable(g.compat_tool, set()))


def _path_problem(sh: HostShortcut) -> str:
    """Why ``sh``'s folders cannot reach the session, "" if they can. Such
    an entry would pass validation and then stop the session start: the
    home as a game folder becomes a read-only overlay over the overlay
    storage inside it (overlayfs refuses), a system path is never mounted,
    and a ``:`` splits podman's ``-v src:dest``."""
    folder = sh.exe.parent
    why = _share_problem(folder)
    if why:
        return f"game folder {_shown(folder)} {why}, the session cannot mount it"
    paths = [folder, *sh.mounts]
    paths += [p for p in (sh.start_dir, sh.prefix) if p is not None]
    for p in paths:
        if ":" in str(p):
            return f"{_shown(p)} contains ':', which a podman mount cannot carry"
    return ""


def _mo2_start(info: Mo2Info, desktop: str, start: str | None,
               notes: list[str]) -> tuple[str, str, str]:
    """``(title, args, profile)``: the desktop's MO2 arguments (``-p <profile>``,
    ``-i <instance>`` keep the sandbox on the desktop's mod set) with the
    ``moshortcut://`` word swapped for ``start``, appended when there was
    none. ``start`` None keeps the desktop's title while the INI lists it.
    ``profile`` is the kept ``-p`` value, "" without one."""
    try:
        words = shlex.split(desktop)
    except ValueError:
        notes.append(f"launch options {desktop} are unreadable, not taken over")
        words = []
    pos, instance, old = _shortcut_word(words)
    if start is None:
        start = mo2.default_start(info, desktop)
        if old and old != start:
            notes.append(f'desktop start "{old}" is not listed in {mo2.INI}, '
                         + (f'starts "{start}"' if start else "starts the MO2 window"))
    elif start and start not in info.titles:
        notes.append(f'start "{start}" is not listed in {mo2.INI}')
    return start, _swap(words, pos, mo2.start_args(start, instance)), _profile_arg(words)


def _shortcut_word(words: list[str]) -> tuple[int, str, str]:
    """``(index, instance, title)`` of the ``moshortcut://`` word in
    ``words``; index ``len(words)`` and two "" without one."""
    pos = next((i for i, w in enumerate(words) if w.startswith(_MOSHORTCUT)),
               len(words))
    if pos == len(words):
        return pos, "", ""
    instance, _, title = words[pos][len(_MOSHORTCUT):].partition(":")
    return pos, instance, title


def _swap(words: list[str], pos: int, swap: str) -> str:
    """``words`` quoted for a launch option, ``words[pos]`` replaced by
    ``swap`` (dropped for "", appended at ``len(words)``)."""
    parts = ([shlex.quote(w) for w in words[:pos]] + ([swap] if swap else [])
             + [shlex.quote(w) for w in words[pos + 1:]])
    return " ".join(parts)


def mo2_start(args: str) -> str:
    """The direct-start title in MO2 launch ``args``, "" for the MO2 window
    or unreadable ``args``."""
    try:
        return _shortcut_word(shlex.split(args))[2]
    except ValueError:
        return ""


def with_mo2_start(args: str, start: str) -> str:
    """``args`` with the direct start ``start`` ("" the MO2 window) in place
    of their ``moshortcut://`` word; instance and other words kept.
    Unreadable ``args`` come back unchanged: a rewrite would drop words."""
    try:
        words = shlex.split(args)
    except ValueError:
        return args
    pos, instance, _ = _shortcut_word(words)
    return _swap(words, pos, mo2.start_args(start, instance))


def _profile_arg(words: list[str]) -> str:
    """MO2's ``-p``/``--profile`` value among ``words``, "" for none."""
    for i, w in enumerate(words):
        if w in ("-p", "--profile") and i + 1 < len(words):
            return words[i + 1]
        if w.startswith("--profile="):
            return w.partition("=")[2]
    return ""


def build(sc: config.SessionConfig, sh: HostShortcut, *,
          start: str | None = None, own: list[str] | None = None,
          name: str | None = None, game_id: str | None = None) -> Takeover:
    """The entry ``sc`` gets for ``sh``. Writes nothing.

    ``start`` None takes MO2's default title (:func:`mo2.default_start`),
    "" the MO2 window; ignored without MO2. ``own`` None takes MO2's
    suggestions. ``game_id`` None derives a free id from the name.
    """
    notes = [f"{raw} goes through a symlink, the session serves the resolved "
             "path only" for raw in sh.symlinked]
    state, reason = refusal(sc, sh, game_id)
    if state != "ready":
        return Takeover(sh, None, state, not_taken=list(sh.wrappers),
                        notes=[reason, *notes])

    info = mo2.read_mo2(sh.exe)
    if info is not None:
        start, args, profile = _mo2_start(info, sh.args, start, notes)
        # The kept -p decides the profile the sandbox runs; suggesting the
        # INI's selected profile would copy another profile's INI.
        info = mo2.for_profile(info, profile)
    else:
        start, args = "", sh.args
    if own is None:
        own = [str(p) for p in mo2.own_suggestions(info)] if info else []

    mounts: list[Path] = []

    def share(p: Path, what: str) -> bool:
        why = _share_problem(p)
        if why:
            notes.append(f"{what} {_shown(p)} {why}, not taken over")
            return False
        if not any(p.is_relative_to(m) for m in mounts):
            mounts[:] = [m for m in mounts if not m.is_relative_to(p)] + [p]
        return True

    share(sh.exe.parent, "game folder")
    workdir = ""
    if sh.start_dir is not None and sh.start_dir != sh.exe.parent:
        # A start folder that is not shared or does not exist would leave
        # the game in a cwd the desktop never gave it.
        if not sh.start_dir.is_dir():
            notes.append(f"start folder {_shown(sh.start_dir)} "
                         "does not exist, not taken over")
        elif share(sh.start_dir, "start folder"):
            workdir = gamescan.home_relative(sh.start_dir)
    for p in sh.mounts:
        share(p, "STEAM_COMPAT_MOUNTS folder")

    needs_rw = needs_library_rw(sc, sh)
    if needs_rw:
        notes.append(f"{sh.tool} is Steam's own Proton: in the library overlay "
                     "a sandbox update of it would differ from the desktop's "
                     "and upgrade the shared prefix; needs library_rw")

    name = (name or sh.name).strip()
    own_lines = own_entries(own)
    g = config.GameEntry(
        id=game_id or config.game_slug(name, {x.id for x in sc.games}),
        name=name, kind="proton",
        target=gamescan.home_relative(sh.exe), args=args, workdir=workdir,
        env=dict(sh.env), compat_tool=sh.tool,
        mounts=[f"{gamescan.home_relative(p)}:rw" for p in mounts],
        art={slot: gamescan.home_relative(p)
             for slot, p in hostshortcuts.complete_art(sh).items()},
        host_lock=games.lock_pattern(str(sh.exe)),
        shared_prefix=gamescan.home_relative(sh.prefix) if sh.prefix else "",
        own_files=own_lines, desktop_appid=sh.appid)
    return Takeover(sh, g, "ready", needs_rw, info, start or "", own_lines,
                    list(sh.wrappers), notes)


# -- matching -----------------------------------------------------------------

def in_folder(sh: HostShortcut, folder: Path) -> int:
    """2 when ``sh``'s exe lies in ``folder``, 1 when only its start folder
    does, else 0. Both sides compared resolved: the scan may hand in the
    ``/home`` spelling of a folder the shortcut names resolved."""
    real = Path(os.path.realpath(folder))
    if Path(os.path.realpath(sh.exe)).is_relative_to(real):
        return 2
    if (sh.start_dir is not None
            and Path(os.path.realpath(sh.start_dir)).is_relative_to(real)):
        return 1
    return 0


def match_scan(suggestions: list[gamescan.Suggestion],
               shortcuts: list[HostShortcut]) -> dict[int, HostShortcut]:
    """``{index into suggestions: shortcut}``, each side used at most once
    (two rows taking over one shortcut fail validation). An exe match beats
    a start-folder match, then the deeper folder wins."""
    pairs = []
    for i, s in enumerate(suggestions):
        depth = len(Path(os.path.realpath(s.folder)).parts)
        for j, sh in enumerate(shortcuts):
            rank = in_folder(sh, s.folder)
            if rank:
                pairs.append((-rank, -depth, i, j))
    out: dict[int, HostShortcut] = {}
    used: set[int] = set()
    for _, _, i, j in sorted(pairs):
        if i not in out and j not in used:
            out[i] = shortcuts[j]
            used.add(j)
    return out


def order_for(shortcuts: list[HostShortcut], target: str) -> list[HostShortcut]:
    """``shortcuts`` with the ones starting ``target`` first, then those in
    its folder (exe before start folder); stable otherwise."""
    raw = games.expand(target.strip())
    if not raw.startswith("/"):
        return list(shortcuts)
    exe = Path(os.path.realpath(raw))

    def rank(sh: HostShortcut) -> int:
        if Path(os.path.realpath(sh.exe)) == exe:
            return 3
        return in_folder(sh, exe.parent)

    return sorted(shortcuts, key=lambda sh: -rank(sh))


# -- dry run ------------------------------------------------------------------

def dry_run_lines(t: Takeover) -> list[str]:
    """English lines: what the entry fills, what is not taken over, notes."""
    notes = [f"Note: {n}" for n in t.notes]
    g = t.entry
    if g is None:
        return [f"Not possible: {t.notes[0]}", *notes[1:]]
    fills = ["name"]
    if g.art:
        fills.append(f"artwork ({len(g.art)} picture{'s' if len(g.art) > 1 else ''})")
    if g.compat_tool:
        fills.append("compat tool")
    if len(g.mounts) == 1:
        fills.append("folder (write)")
    elif g.mounts:
        fills.append(f"{len(g.mounts)} folders (write)")
    if g.workdir:
        fills.append("start folder")
    fills += ["shared prefix", "desktop lock"]
    if g.env:
        fills.append("environment")
    if t.mo2 is not None:
        fills.append(f'direct start "{t.start}"' if t.start else "MO2 window")
        if g.args != mo2.start_args(t.start):
            fills.append("MO2 arguments")
    elif g.args:
        fills.append("launch options")
    fills += [f"own copy {Path(f).name}" for f in g.own_files]
    lines = ["Fills: " + ", ".join(fills)]
    if t.not_taken:
        lines.append(f"Not taken over: {' '.join(t.not_taken)} "
                     f"(wrapper before {hostshortcuts.COMMAND})")
    return lines + notes
