"""Locate the desktop Steam install and enumerate its library folders.

Used by ``doctor`` (validation) and later by the provisioner (to symlink shared
game files into an isolated streaming library).
"""

import re
import subprocess
from dataclasses import dataclass
from pathlib import Path

HOME = Path.home()

# Candidate locations for the primary Steam install, in priority order.
_STEAM_ROOT_CANDIDATES = [
    HOME / ".steam/steam",          # symlink on most Fedora/Bazzite setups
    HOME / ".local/share/Steam",
    HOME / ".steam/root",
]

_PATH_RE = re.compile(r'"path"\s+"([^"]+)"')


def pgrep_steam() -> str:
    """``pid command line`` of every running steamwebhelper ("" on error).

    Matched on the process name (comm), not the command line: a shell or an
    editor whose arguments hold the word would otherwise count as a running
    Steam, and the start would ask to close a desktop Steam that is not
    there."""
    try:
        return subprocess.run(["pgrep", "-a", "-x", "steamwebhelper"],
                              capture_output=True, text=True, check=False,
                              timeout=10).stdout
    except (OSError, subprocess.SubprocessError):
        return ""


def desktop_steam_running(sandbox_home: Path) -> bool:
    """True if a Steam runs under a HOME other than ``sandbox_home``.

    The container's own Steam shows up in a host pgrep too, with
    ``/home/player/...`` paths (the in-container HOME): that one is neither
    the desktop nor the sandbox Steam, so it never counts.
    """
    return any(str(sandbox_home) not in ln and "/home/player/" not in ln
               for ln in pgrep_steam().splitlines() if ln.strip())


def find_steam_root() -> Path | None:
    """Return the resolved primary Steam directory, or None if not found."""
    for cand in _STEAM_ROOT_CANDIDATES:
        if cand.exists():
            return cand.resolve()
    return None


@dataclass
class LibraryFolder:
    path: Path

    @property
    def steamapps(self) -> Path:
        return self.path / "steamapps"

    @property
    def common(self) -> Path:
        return self.steamapps / "common"


def library_folders(steam_root: Path | None = None) -> list[LibraryFolder]:
    """Parse ``steamapps/libraryfolders.vdf`` and return all library folders.

    Uses a tolerant line-based scan for ``"path" "..."`` entries rather than a
    full VDF parser — sufficient for locating where game files live.
    """
    steam_root = steam_root or find_steam_root()
    if steam_root is None:
        return []
    vdf = steam_root / "steamapps/libraryfolders.vdf"
    folders: list[LibraryFolder] = []
    seen: set[Path] = set()
    if vdf.exists():
        for m in _PATH_RE.finditer(vdf.read_text(errors="replace")):
            p = Path(m.group(1))
            if p not in seen and (p / "steamapps").exists():
                seen.add(p)
                folders.append(LibraryFolder(p))
    # Always include the root itself as a library folder.
    if steam_root not in seen and (steam_root / "steamapps").exists():
        folders.insert(0, LibraryFolder(steam_root))
    return folders
