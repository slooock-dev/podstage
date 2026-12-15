"""The client's entry in the Deck's Steam library: ``shortcuts.vdf`` plus
grid artwork, per Steam account.

Steam keeps the shortcut list in memory and rewrites ``shortcuts.vdf`` on
exit: a file written while Steam runs is overwritten silently, so
:func:`write` refuses then. Foreign entries go back byte-identical
(:mod:`podstage.core.binvdf` keeps their wire types); a read-back check
restores the original bytes when they do not.
"""

import filecmp
import os
import shutil
import stat
import subprocess
import tempfile
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any

from ..core import binvdf

NAME = "podstage"
TAG = "podstage-client"
# Source file in the art dir -> grid file name, ``{id}`` the shortcut's app id.
ART = {"capsule.png": "{id}p.png", "wide.png": "{id}.png", "hero.png": "{id}_hero.png",
       "logo.png": "{id}_logo.png", "icon.png": "{id}_icon.png"}

# Expanded at call time.
ROOT_CANDIDATES = ("~/.local/share/Steam", "~/.steam/steam")
FLATPAK_ROOTS = ("~/.var/app/com.valvesoftware.Steam/.local/share/Steam",
                 "~/.var/app/com.valvesoftware.Steam/data/Steam")

_BACKUP_SUFFIX = ".podstage-backup"
# Results of :func:`write`; anything else in :func:`install_all` is an error text.
WRITTEN = ("added", "updated", "unchanged")


class ShortcutError(Exception):
    """The shortcut could not be written; the file is as it was."""


def steam_roots() -> list[Path]:
    """Existing Steam installs, resolved, without duplicates (``~/.steam/steam``
    is usually a link to ``~/.local/share/Steam``)."""
    out: list[Path] = []
    for cand in ROOT_CANDIDATES:
        p = Path(cand).expanduser()
        if p.is_dir() and (r := p.resolve()) not in out:
            out.append(r)
    return out


def flatpak_steam() -> bool:
    """Whether the Steam flatpak (``com.valvesoftware.Steam``) has a Steam
    tree. Its shortcuts are not written: its sandbox cannot run the
    client's ``launch.sh``."""
    return any(Path(c).expanduser().is_dir() for c in FLATPAK_ROOTS)


def account_dirs(root: Path) -> list[Path]:
    """``userdata/<account id>`` dirs that hold a ``config/``; ``0`` is not
    an account."""
    try:
        dirs = sorted((root / "userdata").iterdir())
    except OSError:
        return []
    return [d for d in dirs if d.name.isascii() and d.name.isdigit()
            and d.name != "0" and (d / "config").is_dir()]


def steam_running(run: Any = subprocess) -> bool:
    """Whether a Steam client process runs. No answer (no ``pgrep``) counts
    as running: a write under a running Steam is lost without a trace."""
    try:
        return run.run(["pgrep", "-x", "steam"], stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, check=False).returncode == 0
    except OSError:
        return True


def shutdown_steam(timeout: float = 60, run: Any = subprocess,
                   sleep: Callable[[float], Any] = time.sleep) -> bool:
    """Ask Steam to exit and wait up to ``timeout`` s. True once it is gone."""
    if not steam_running(run=run):
        return True
    deadline = time.monotonic() + timeout
    try:
        run.run(["steam", "-shutdown"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL, timeout=max(timeout, 1), check=False)
    except (OSError, subprocess.TimeoutExpired):
        pass
    while steam_running(run=run):
        if time.monotonic() >= deadline:
            return False
        sleep(1)
    return True


def entry(launch_sh: Path, icon: Path, old: dict | None = None) -> dict:
    """The shortcut record that starts ``launch_sh``. Steam's own fields of
    ``old`` (play time and the like) are kept."""
    exe = f'"{launch_sh}"'
    out = dict(old or {})
    out.update({
        "appid": binvdf.shortcut_id(exe, NAME),
        "appname": NAME,
        "Exe": exe,
        "StartDir": f'"{launch_sh.parent}"',
        "icon": str(icon),
        "LaunchOptions": "",
    })
    for key, default in binvdf.SHORTCUT_DEFAULTS.items():
        out.setdefault(key, default)
    out["tags"] = {"0": TAG}
    return out


def write(account: Path, launch_sh: Path, art_dir: Path) -> str:
    """Add or update the client's shortcut in ``account``'s ``shortcuts.vdf``
    and copy the artwork into its grid. Returns ``"added"``, ``"updated"``
    or ``"unchanged"``.

    Ours is the entry whose ``Exe`` is ``launch_sh``: after the client moved,
    a second entry is added and the old one stays. Raises
    :class:`ShortcutError` with the file untouched while Steam runs, when the
    file does not parse or does not survive the codec byte-identically
    (duplicate keys), when it is a symlink, or when the read-back differs
    from what was written (the original bytes are put back). The artwork is
    copied first: a failed copy leaves the file as it was.
    """
    if steam_running():
        raise ShortcutError("Steam is running; it would overwrite shortcuts.vdf on exit")
    config_dir = account / "config"
    vdf = config_dir / "shortcuts.vdf"
    if vdf.is_symlink():
        # os.replace would turn the link into a file; the target is not ours.
        raise ShortcutError(f"{vdf}: is a symlink, left untouched")
    try:
        original: bytes | None = vdf.read_bytes()
    except FileNotFoundError:
        original = None
    except OSError as e:
        raise ShortcutError(f"{vdf}: {e.strerror}") from None
    if original:
        try:
            root = binvdf.loads(original)
        except ValueError as e:
            raise ShortcutError(f"{vdf}: not a shortcuts file ({e}), left untouched") from None
        if not isinstance(root.get("shortcuts"), dict):
            raise ShortcutError(f"{vdf}: no shortcuts map, left untouched")
        # The read-back parses with the same codec and cannot see what a
        # parse drops (a duplicate key): foreign entries would change silently.
        if binvdf.dumps(root) != original:
            raise ShortcutError(f"{vdf}: does not round-trip byte-identically, left untouched")
    else:
        root = {"shortcuts": {}}

    shortcuts = root["shortcuts"]
    exe = f'"{launch_sh}"'
    grid = config_dir / "grid"
    appid = binvdf.shortcut_id(exe, NAME)
    key = next((k for k, v in shortcuts.items()
                if isinstance(v, dict) and v.get("Exe") == exe), None)
    old = shortcuts.get(key) if key is not None else None
    built = entry(launch_sh, grid / ART["icon.png"].format(id=appid), old)
    _copy_art(art_dir, grid, appid)
    if built == old:
        result = "unchanged"
    else:
        result = "updated" if key is not None else "added"
        if key is None:
            key = str(max((int(k) for k in shortcuts if k.isascii() and k.isdigit()),
                          default=-1) + 1)
        shortcuts[key] = built
        _commit(vdf, original, root)
    return result


def _commit(vdf: Path, original: bytes | None, root: dict) -> None:
    """Back up once, replace ``vdf`` atomically, read it back. On a
    difference put ``original`` back (the in-memory copy: an older backup
    would drop changes made since) and raise."""
    backup = vdf.with_name(vdf.name + _BACKUP_SUFFIX)
    mode = stat.S_IMODE(vdf.stat().st_mode) if original is not None else 0o644
    if original is not None and not backup.exists():
        atomic_write(backup, original, mode)
    atomic_write(vdf, binvdf.dumps(root), mode)
    try:
        back = binvdf.loads(vdf.read_bytes())
    except (OSError, ValueError):
        back = None
    if back != root:
        if original is None:
            vdf.unlink(missing_ok=True)
        else:
            atomic_write(vdf, original, mode)
        raise ShortcutError(f"{vdf}: read-back differs from what was written, original restored")


def atomic_write(path: Path, data: bytes, mode: int) -> None:
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise


def _copy_art(art_dir: Path, grid: Path, appid: int) -> None:
    grid.mkdir(parents=True, exist_ok=True)
    for src, pattern in ART.items():
        dst = grid / pattern.format(id=appid)
        if not (dst.is_file() and filecmp.cmp(art_dir / src, dst, shallow=False)):
            shutil.copyfile(art_dir / src, dst)


def install_all(launch_sh: Path, art_dir: Path) -> dict[str, str]:
    """:func:`write` for every account of every Steam install. Account path
    -> ``"added"``, ``"updated"``, ``"unchanged"`` or the error text."""
    out: dict[str, str] = {}
    for root in steam_roots():
        for account in account_dirs(root):
            try:
                out[str(account)] = write(account, launch_sh, art_dir)
            except (ShortcutError, OSError) as e:
                out[str(account)] = str(e) or type(e).__name__
    return out
