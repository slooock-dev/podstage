"""Read a Mod Organizer 2 modlist folder (read-only).

``ModOrganizer.ini`` lists the executables MO2 can start and the selected
profile. The takeover offers ``moshortcut://:<title>`` as a direct start and
suggests the active profile's ``*prefs.ini`` as an own copy when the profile
keeps local INIs. Every unreadable or unexpected file yields ``None`` or an
empty result, never an exception.
"""

from __future__ import annotations

import configparser
import re
import shlex
from dataclasses import dataclass, field, replace
from pathlib import Path

INI = "ModOrganizer.ini"
_BYTEARRAY = re.compile(r"^@ByteArray\((.*)\)$", re.DOTALL)
_SHORTCUT = re.compile(r'("?)moshortcut://[^:"\s]*:((?(1)[^"]*|[^"\s]*))')
_SCRIPT_EXTENDERS = ("se_loader.exe", "se64_loader.exe")


@dataclass
class Mo2Info:
    folder: Path
    titles: list[str] = field(default_factory=list)
    binaries: dict[str, str] = field(default_factory=dict)
    profile: str = ""
    profile_dir: Path | None = None
    local_settings: bool = False
    profiles_root: Path | None = None


def _value(raw: str) -> str:
    """Strip Qt's ``@ByteArray(...)`` wrapper and undouble backslashes."""
    raw = raw.strip()
    if len(raw) >= 2 and raw[0] == raw[-1] == '"':
        raw = raw[1:-1]
    m = _BYTEARRAY.match(raw)
    if m:
        raw = m.group(1)
    return raw.replace("\\\\", "\\")


def _parser(path: Path) -> configparser.RawConfigParser | None:
    cp = configparser.RawConfigParser(strict=False, interpolation=None)
    cp.optionxform = str  # type: ignore[assignment,method-assign]
    try:
        cp.read_string(path.read_text(encoding="utf-8-sig", errors="replace"))
    except (OSError, configparser.Error):
        return None
    return cp


def _get(cp: configparser.RawConfigParser, section: str, key: str) -> str:
    return _value(cp.get(section, key, fallback=""))


def _host_path(raw: str, folder: Path) -> Path:
    """Map a MO2 path to the host: ``Z:\\x`` is ``/x``, ``%BASE_DIR%`` is the
    modlist folder, ``/`` and ``\\`` both separate."""
    raw = raw.replace("%BASE_DIR%", str(folder))
    if re.match(r"^[A-Za-z]:", raw):
        raw = raw[2:]
    try:
        return Path(raw.replace("\\", "/")).resolve()
    except (OSError, RuntimeError):
        return Path(raw.replace("\\", "/"))


def _executables(cp: configparser.RawConfigParser) -> tuple[list[str], dict[str, str]]:
    section = "customExecutables"
    titles: list[str] = []
    binaries: dict[str, str] = {}
    if not cp.has_section(section):
        return titles, binaries
    rows: dict[int, dict[str, str]] = {}
    for key in cp.options(section):
        idx, _, name = key.partition("\\")
        if idx.isdigit() and name in ("title", "binary"):
            rows.setdefault(int(idx), {})[name] = _get(cp, section, key)
    for idx in sorted(rows):
        title = rows[idx].get("title", "")
        if title and title not in binaries:
            titles.append(title)
            binaries[title] = rows[idx].get("binary", "")
    return titles, binaries


def _profiles_root(cp: configparser.RawConfigParser, folder: Path) -> Path:
    base = _get(cp, "Settings", "base_directory")
    base_dir = _host_path(base, folder) if base else folder
    raw = _get(cp, "Settings", "profiles_directory")
    if raw:
        return _host_path(raw.replace("%BASE_DIR%", str(base_dir)), base_dir)
    return base_dir / "profiles"


def _profile_dir(root: Path, profile: str) -> Path | None:
    if not profile or "/" in profile or profile in (".", ".."):
        return None
    path = root / profile
    try:
        return path if path.is_dir() else None
    except OSError:
        return None


def _local_settings(profile_dir: Path | None) -> bool:
    if profile_dir is None:
        return False
    cp = _parser(profile_dir / "settings.ini")
    if cp is None:
        return False
    return _get(cp, "General", "LocalSettings").lower() == "true"


def read_mo2(target: Path) -> Mo2Info | None:
    """Info for ``ModOrganizer.exe`` with its ini beside it, else None."""
    if target.name.lower() != "modorganizer.exe":
        return None
    folder = target.parent
    cp = _parser(folder / INI)
    if cp is None:
        return None
    titles, binaries = _executables(cp)
    profile = _get(cp, "General", "selected_profile")
    root = _profiles_root(cp, folder)
    pdir = _profile_dir(root, profile)
    return Mo2Info(folder, titles, binaries, profile, pdir,
                   _local_settings(pdir), root)


def for_profile(info: Mo2Info, profile: str) -> Mo2Info:
    """``info`` for ``profile`` instead of the INI's selected one: MO2's
    ``-p <profile>`` argument overrides ``selected_profile``. A profile
    without a folder gives no profile dir (no suggestions)."""
    if not profile or profile == info.profile or info.profiles_root is None:
        return info
    pdir = _profile_dir(info.profiles_root, profile)
    return replace(info, profile=profile, profile_dir=pdir,
                   local_settings=_local_settings(pdir))


def default_start(info: Mo2Info, shortcut_args: str) -> str:
    """Title to start: the one in the shortcut's ``moshortcut://`` argument if
    listed, else the script extender, else the first row, else ""."""
    m = _SHORTCUT.search(shortcut_args)
    if m and m.group(2) in info.titles:
        return m.group(2)
    for title in info.titles:
        if info.binaries.get(title, "").lower().endswith(_SCRIPT_EXTENDERS):
            return title
    return info.titles[0] if info.titles else ""


def start_args(title: str, instance: str = "") -> str:
    """Launch arguments for a direct start, "" for the MO2 window.
    ``instance`` names a global MO2 instance, "" the portable one. A value
    with ``"``, ``\\``, ``$`` or a backtick is shell-quoted so shlex and
    Steam's launch-option shell both read it back as one argument."""
    if not title:
        return ""
    arg = f"moshortcut://{instance}:{title}"
    if any(c in instance + title for c in '"\\$`'):
        return shlex.quote(arg)
    return f'"{arg}"'


def own_suggestions(info: Mo2Info) -> list[Path]:
    """Profile INIs worth an own copy: ``*prefs.ini`` of a profile with local
    settings. Without LocalSettings MO2 writes the game's global INIs."""
    if not info.local_settings or info.profile_dir is None:
        return []
    try:
        return sorted(p for p in info.profile_dir.iterdir()
                      if p.is_file() and p.name.lower().endswith("prefs.ini"))
    except OSError:
        return []
