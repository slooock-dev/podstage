"""Read the host Steam's non-Steam shortcuts for a takeover.

Read-only: nothing below the host Steam root is opened for writing, not
``shortcuts.vdf``, ``config.vdf`` nor the grid. The desktop Steam owns them
and rewrites them from memory on exit, so a write there would be lost or
would clobber the user's own change.

Every failure (no Steam, no login, a broken file) is an empty
:class:`HostShortcuts` with one English reason, never an exception: the
takeover dialog and the folder scan still open on such a host.
"""

from __future__ import annotations

import os
import re
import shlex
from dataclasses import dataclass, field
from pathlib import Path

from . import binvdf, games, gamescan, provisioner, steam

COMMAND = "%command%"
# Largest shortcuts.vdf read. Steam's runs to kilobytes; the cap keeps a
# web request from reading an arbitrary file into memory.
SHORTCUTS_MAX = 8 << 20
_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
_TOOL_NAME = re.compile(r'"name"\s+"([^"]*)"')
_GRID_SLOTS = ("grid", "wide", "hero", "logo")


@dataclass
class HostShortcut:
    """One desktop shortcut that runs a Windows exe, with resolved paths."""

    appid: int                     # from the record, unsigned, never recomputed
    name: str
    exe: Path
    start_dir: Path | None
    launch_options: str
    icon: str                      # the record's field as written
    tool: str                      # compat tool name, "" for none
    tool_ok: bool
    prefix: Path | None            # only with a pfx/ folder
    env: dict[str, str] = field(default_factory=dict)
    args: str = ""
    mounts: list[Path] = field(default_factory=list)
    wrappers: list[str] = field(default_factory=list)   # not taken over
    art: dict[str, Path] = field(default_factory=dict)  # grid and icon, see complete_art
    symlinked: list[str] = field(default_factory=list)  # spellings not served

    @property
    def state(self) -> str:
        """``ready``, ``no_prefix`` (never ran on the desktop, a takeover
        would start on an empty prefix) or ``tool_missing``."""
        if self.prefix is None:
            return "no_prefix"
        if not self.tool_ok:
            return "tool_missing"
        return "ready"


@dataclass
class HostShortcuts:
    items: list[HostShortcut] = field(default_factory=list)
    other: int = 0                 # shortcuts that are not Windows games
    reason: str = ""               # why ``items`` is empty, "" otherwise


def split_launch_options(text: str) -> tuple[dict[str, str], list[str], str]:
    """``(env, wrappers, args)`` of Steam launch options.

    Before ``%command%``: leading ``KEY=VALUE`` words are env, every word
    from the first other one on is a wrapper command. After it: args. Without
    ``%command%`` Steam appends the whole text as args.
    """
    head, sep, tail = text.partition(COMMAND)
    if not sep:
        return {}, [], text.strip()
    try:
        words = shlex.split(head)
    except ValueError:
        words = head.split()
    env: dict[str, str] = {}
    wrappers: list[str] = []
    for word in words:
        if not wrappers and _ASSIGN.match(word):
            key, _, value = word.partition("=")
            env[key] = value
        else:
            wrappers.append(word)
    return env, wrappers, tail.strip()


def _compat_names(steam_root: Path) -> dict[str, str]:
    """``{app id: tool name}`` of the host ``CompatToolMapping``."""
    try:
        text = (steam_root / "config/config.vdf").read_text(errors="replace")
    except OSError:
        return {}
    block = provisioner.extract_compat_block(text) or ""
    names: dict[str, str] = {}
    for app, entry in provisioner.compat_entries(block).items():
        m = _TOOL_NAME.search(entry)
        if m and m.group(1):
            names[app] = m.group(1)
    return names


def _tool_for(names: dict[str, str], appid: int) -> str:
    return names.get(str(appid)) or names.get("0", "")


def host_compat_tool(steam_root: Path, appid: int) -> str:
    """The host's compat tool for ``appid``: its own mapping, else the global
    default (``"0"``), else ""."""
    return _tool_for(_compat_names(steam_root), appid)


def _host_tools(steam_root: Path) -> set[str]:
    """Custom compat tools installed on the host (folders or links to one)."""
    try:
        return {p.name for p in (steam_root / "compatibilitytools.d").iterdir()
                if p.is_dir()}
    except OSError:
        return set()


def _text(rec: dict, key: str) -> str:
    value = rec.get(key)
    return value if isinstance(value, str) else ""


def _unquote(value: str) -> str:
    return value.strip().strip('"')


def _resolve(raw: str, notes: list[str]) -> Path:
    """``raw`` with symlinks resolved; ``raw`` goes to ``notes`` when a
    symlink other than the home link shaped it. The session serves the
    resolved spelling and the home link only, any other spelling in a file
    the game reads names nothing there."""
    resolved = Path(os.path.realpath(raw))
    lexical = Path(os.path.normpath(raw))
    home = Path.home()
    if lexical.is_relative_to(home):
        lexical = games.host_home() / lexical.relative_to(home)
    if lexical != resolved:
        notes.append(raw)
    return resolved


def _art(grid: Path, appid: int, icon: str) -> dict[str, Path]:
    """Steam's grid files of ``appid`` and the record's icon when it is a
    picture. No folder walk: the list read stays cheap."""
    art: dict[str, Path] = {}
    for slot in _GRID_SLOTS:
        stem = games._ART_STEM[slot].format(appid)
        for ext in games.ART_EXTS:
            p = grid / f"{stem}{ext}"
            if p.is_file():
                art[slot] = p
                break
    pic = Path(_unquote(icon))
    if pic.is_absolute() and pic.suffix.lower() in games.ART_EXTS and pic.is_file():
        art["icon"] = pic
    return art


def complete_art(s: HostShortcut) -> dict[str, Path]:
    """``s.art`` plus the exe folder's scan for the slots still missing.

    For the one shortcut being taken over: the scan walks the folder (a
    modlist root holds every mod), too slow to run per listed shortcut.
    Never walks a system path, the home or a folder above it.
    """
    art = dict(s.art)
    folder = s.exe.parent
    if (len(art) < len(_GRID_SLOTS) + 1 and folder.is_dir()
            and not games.is_system_path(folder)
            and not games.host_home().is_relative_to(folder)):
        for slot, p in gamescan.scan_folder(folder, gamescan.ART_DEPTH).art.items():
            art.setdefault(slot, p)
    return art


def _shortcut(rec: dict, steam_root: Path, names: dict[str, str],
              tools: set[str], grid: Path) -> HostShortcut | None:
    """The shortcut of record ``rec`` (keys lower-cased), None when it is not
    a Windows game: no appid, a flatpak, or an ``Exe`` that is no absolute
    ``.exe`` path (launchers like lutris, scripts, Linux binaries)."""
    appid = rec.get("appid")
    exe_raw = _unquote(_text(rec, "exe"))
    if (isinstance(appid, bool) or not isinstance(appid, int)
            or _text(rec, "flatpakappid")
            or not exe_raw.lower().endswith(".exe")
            or not Path(exe_raw).is_absolute()):
        return None
    notes: list[str] = []
    exe = _resolve(exe_raw, notes)
    dir_raw = _unquote(_text(rec, "startdir"))
    start = _resolve(dir_raw, notes) if Path(dir_raw).is_absolute() else None

    options = _text(rec, "launchoptions")
    env, wrappers, args = split_launch_options(options)
    data_raw = env.pop("STEAM_COMPAT_DATA_PATH", "")
    if data_raw:
        data = _resolve(data_raw, notes) if Path(data_raw).is_absolute() else None
    else:
        data = Path(os.path.realpath(steam_root / "steamapps/compatdata" / str(appid)))
    prefix = data if data is not None and (data / "pfx").is_dir() else None
    mounts: list[Path] = []
    for raw in env.pop("STEAM_COMPAT_MOUNTS", "").split(":"):
        if not Path(raw).is_absolute():
            continue
        p = _resolve(raw, notes)
        if p.is_dir() and p not in mounts:
            mounts.append(p)

    tool = _tool_for(names, appid)
    icon = _text(rec, "icon")
    return HostShortcut(
        appid=appid, name=_text(rec, "appname") or Path(exe_raw).stem,
        exe=exe, start_dir=start, launch_options=options, icon=icon,
        tool=tool, tool_ok=provisioner.compat_tool_usable(tool, tools),
        prefix=prefix, env=env, args=args, mounts=mounts, wrappers=wrappers,
        art=_art(grid, appid, icon), symlinked=notes)


def read_host_shortcuts(steam_root: Path | None = None) -> HostShortcuts:
    """The non-Steam shortcuts of the host's active Steam account.

    ``steam_root`` None looks the host Steam up now.
    """
    root = steam_root if steam_root is not None else steam.find_steam_root()
    if root is None:
        return HostShortcuts(reason="host Steam not found")
    userdata = games.active_userdata_in(root, strict=True)
    if userdata is None:
        logins = games.steam_logins(root)
        if not logins:
            return HostShortcuts(reason="no Steam login on the host")
        if len(logins) > 1 and not any(most for _, most in logins):
            return HostShortcuts(reason="several Steam accounts, none marked most recent")
        return HostShortcuts(reason="no user data for the host's Steam account")
    try:
        with (userdata / "config/shortcuts.vdf").open("rb") as f:
            data = f.read(SHORTCUTS_MAX + 1)
    except FileNotFoundError:
        return HostShortcuts(reason="no non-Steam shortcuts on the host")
    except OSError as e:
        return HostShortcuts(reason=f"shortcuts.vdf unreadable: {e.strerror or e}")
    if len(data) > SHORTCUTS_MAX:
        return HostShortcuts(reason=f"shortcuts.vdf unreadable: larger than "
                                    f"{SHORTCUTS_MAX >> 20} MiB")
    try:
        top = binvdf.loads(data)
    except ValueError as e:
        return HostShortcuts(reason=f"shortcuts.vdf unreadable: {e}")
    records = {k.lower(): v for k, v in top.items()}.get("shortcuts")
    if not isinstance(records, dict):
        return HostShortcuts(reason="shortcuts.vdf unreadable: no shortcuts section")

    names, tools = _compat_names(root), _host_tools(root)
    grid = userdata / "config/grid"
    out = HostShortcuts()
    for rec in records.values():
        if not isinstance(rec, dict):
            continue
        try:
            s = _shortcut({k.lower(): v for k, v in rec.items()}, root, names, tools, grid)
        except OSError:
            continue    # a path the user may not stat (EACCES)
        if s is None:
            out.other += 1
        else:
            out.items.append(s)
    return out
