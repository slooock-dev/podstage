"""Suggest non-Steam game entries from folders on disk.

Every folder below a scanned directory is one suggestion (a scanned
directory with startable files of its own is one itself). Nothing is added
here: the caller shows the suggestions and the user picks.
"""

from __future__ import annotations

import os
import re
from collections.abc import Sequence
from dataclasses import dataclass, field
from pathlib import Path

from .. import config
from . import games

MAX_DEPTH = 3
# Art is taken from this depth and above; a walk for art stops here.
ART_DEPTH = 2
# Never the game: uninstallers, runtimes, crash reporters.
_EXCLUDE = re.compile(
    r"(unins\d*|uninstall|redist|vc_?redist|vcredist|directx|dxsetup|dxwebsetup"
    r"|dotnet|desktop-runtime|crashhandler|crashreport|crashpad|unitycrashhandler|ue\d?prereq"
    r"|prereq|oalinst|physx|easyanticheat|eac_setup|cleanup)", re.IGNORECASE)
_INSTALLER = re.compile(r"(setup|install)", re.IGNORECASE)
_SKIP_DIRS = {"drive_c", "dosdevices", "pfx", "compatdata", "shadercache",
              "_commonredist", "redist", "directx", "vcredist", ".git",
              "__pycache__", "node_modules"}
_START_SCRIPT = re.compile(r"^(start|run|launch|play)", re.IGNORECASE)
_ART_WORDS = (("logo", ("logo",)),
              ("hero", ("hero", "background")),
              ("icon", ("icon",)),
              ("wide", ("banner", "header", "wide", "capsule")),
              ("grid", ("cover", "poster", "grid", "box", "folder")))


@dataclass
class Candidate:
    """One startable file in a game folder."""

    path: Path
    kind: str          # suggested GameEntry.kind
    size: int
    depth: int
    installer: bool = False


@dataclass
class Suggestion:
    folder: Path
    name: str
    candidates: list[Candidate] = field(default_factory=list)  # best first
    art: dict[str, Path] = field(default_factory=dict)
    present: bool = False     # a candidate is already a game of the sandbox

    @property
    def best(self) -> Candidate | None:
        return self.candidates[0] if self.candidates else None

    @property
    def ignored(self) -> bool:
        """Nothing startable found."""
        return not self.candidates

    @property
    def installer(self) -> bool:
        return bool(self.best and self.best.installer)

    @property
    def linux_build(self) -> bool:
        """A Windows exe is suggested, but a Linux build sits beside it."""
        return bool(self.best and self.best.kind == "proton"
                    and any(c.kind == "native" for c in self.candidates))

    @property
    def more_exe(self) -> int:
        return sum(1 for c in self.candidates[1:] if c.kind == "proton")

    def hints(self) -> list[str]:
        """English one-liners for the CLI; the GUI builds its own."""
        out = []
        if self.art.get("grid"):
            out.append("cover in folder")
        if self.more_exe:
            out.append(f"{self.more_exe} more exe")
        if self.linux_build:
            out.append("also a Linux build here")
        if self.installer:
            out.append("looks like an installer")
        return out

    def to_entry(self, taken: set[str], candidate: Candidate | None = None,
                 name: str | None = None) -> config.GameEntry:
        """A GameEntry for ``candidate`` (default: the best one)."""
        c = candidate or self.best
        if c is None:
            raise ValueError(f"{self.folder}: nothing to start")
        name = (name or self.name).strip()
        g = config.GameEntry(id=config.game_slug(name, taken), name=name,
                             kind=c.kind, target=home_relative(c.path))
        if c.path.parent != self.folder:
            # The exe sits in a subfolder; the game needs all of its folder.
            g.mounts = [home_relative(self.folder)]
        g.art = {slot: home_relative(p) for slot, p in self.art.items()}
        return g


def home_relative(p: Path, home: Path | None = None) -> str:
    """``p`` as ``~/…`` when inside the host home."""
    home = home or games.host_home()
    try:
        return "~/" + str(p.relative_to(home))
    except ValueError:
        return str(p)


def _is_elf(p: Path) -> bool:
    try:
        with p.open("rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def _desktop_target(p: Path, folder: Path) -> Path | None:
    """The program a .desktop file in the folder starts, if it lies there."""
    try:
        text = p.read_text(errors="replace")
    except OSError:
        return None
    m = re.search(r"^Exec=(\S+)", text, re.MULTILINE)
    if not m:
        return None
    t = Path(m.group(1).strip('"'))
    return t if t.is_absolute() and t.is_file() and t.is_relative_to(folder) else None


def _candidate(p: Path, folder: Path, depth: int) -> Candidate | None:
    name = p.name
    low = name.lower()
    try:
        size = p.stat().st_size
    except OSError:
        return None
    if low.endswith(".exe"):
        if _EXCLUDE.search(low):
            return None
        return Candidate(p, "proton", size, depth,
                         installer=bool(_INSTALLER.search(low)))
    if low.endswith(".desktop"):
        t = _desktop_target(p, folder)
        return Candidate(t, "native", t.stat().st_size, depth) if t else None
    if low.endswith(".sh"):
        if _EXCLUDE.search(low):
            return None
        return Candidate(p, "native", size, depth,
                         installer=bool(_INSTALLER.search(low)))
    if "." in name.lstrip(".") and not low.endswith((".x86_64", ".x86", ".bin")):
        return None  # libraries, data files
    if os.access(p, os.X_OK) and _is_elf(p):
        return Candidate(p, "native", size, depth)
    return None


def _rank(c: Candidate) -> tuple:
    # Installers last; Mod Organizer 2 first (a modlist starts through it, its
    # folder also holds the game and the modding tools); then nearest the root
    # (a start script beside the game folder is the intended entry); a Windows
    # exe before a Linux file at the same depth; start scripts before other
    # Linux files; big first.
    script = c.path.suffix == ".sh" and bool(_START_SCRIPT.match(c.path.name))
    mo2 = c.path.name.lower() == "modorganizer.exe"
    return (c.installer, not mo2, c.depth, c.kind != "proton", not script, -c.size)


def fenced(path: Path, fence: Sequence[Path]) -> bool:
    """Whether resolved ``path`` is or lies in one of the resolved ``fence``
    folders."""
    if not fence:
        return False
    real = Path(os.path.realpath(path))
    return any(real.is_relative_to(f) for f in fence)


def scan_folder(folder: Path, max_depth: int = MAX_DEPTH,
                fence: Sequence[Path] = ()) -> Suggestion:
    """The suggestion for one game folder. Symlinks are not followed, and
    no folder inside a resolved ``fence`` folder (a sandbox HOME below a
    game folder: its Steam install would list as candidates) is entered."""
    sug = Suggestion(folder=folder, name=folder.name.replace("_", " ").strip())
    seen: set[Path] = set()
    art_depth: dict[str, int] = {}
    for root, dirs, files in os.walk(folder, followlinks=False):
        rel = Path(root).relative_to(folder)
        depth = 0 if str(rel) == "." else len(rel.parts)
        if depth >= max_depth:
            dirs[:] = []
        dirs[:] = sorted(d for d in dirs if d.lower() not in _SKIP_DIRS
                         and not fenced(Path(root) / d, fence))
        for f in sorted(files):
            p = Path(root) / f
            if p.is_symlink():
                continue
            low = f.lower()
            if low.endswith(games.ART_EXTS) and depth <= ART_DEPTH:
                stem = Path(low).stem
                for slot, words in _ART_WORDS:
                    if any(w in stem for w in words) and (
                            slot not in sug.art or depth < art_depth[slot]):
                        sug.art[slot], art_depth[slot] = p, depth
                        break
                continue
            c = _candidate(p, folder, depth)
            if c and c.path not in seen:
                seen.add(c.path)
                sug.candidates.append(c)
    sug.candidates.sort(key=_rank)
    return sug


def scan(dirs: list[Path], existing: Sequence[config.GameEntry] = (),
         max_depth: int = MAX_DEPTH, fence: Sequence[Path] = ()) -> list[Suggestion]:
    """Suggestions for every game folder in ``dirs``, by name.

    ``existing`` marks suggestions whose candidate is already a game. No
    folder inside a resolved ``fence`` folder is listed or walked.
    """
    taken = {Path(games.target(g)) for g in existing}
    out: list[Suggestion] = []
    for d in dirs:
        d = Path(games.expand(str(d)))
        if not d.is_dir() or fenced(d, fence):
            continue
        own = scan_folder(d, max_depth=0)
        if own.candidates:
            folders = [d]
        else:
            folders = sorted(p for p in d.iterdir()
                             if p.is_dir() and not p.is_symlink()
                             and not p.name.startswith(".") and not fenced(p, fence))
        for f in folders:
            sug = scan_folder(f, max_depth, fence)
            sug.present = any(c.path in taken for c in sug.candidates)
            out.append(sug)
    out.sort(key=lambda s: s.name.lower())
    return out
