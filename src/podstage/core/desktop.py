"""XDG desktop integration for the server GUI.

Two independent, user-level (no root) integrations, both plain ``.desktop``
files pointing at the launcher of this install (:func:`launcher_exec`); the
paths follow ``XDG_CONFIG_HOME`` / ``XDG_DATA_HOME`` at import:

  * autostart: autostart/podstage.desktop → GUI launches at login ("PC on →
    server GUI is up"). Exec is ``<launcher>`` (window) or
    ``<launcher> --tray`` (tray only, no window).
  * application menu: applications/podstage.desktop → the GUI shows up in the
    distribution's app launcher; always the plain ``<launcher>`` form.

:func:`refresh_entries` compares the launcher only and keeps the ``--tray``
flag of the file it rewrites; dropping it would turn a tray login into an
open window, silently.

Toggled from the GUI's setup page or with ``podstage desktop``; removed again
by ``podstage uninstall`` (see :mod:`podstage.core.teardown`).

:func:`move_appimage` puts the AppImage into ``~/Applications``; the entries
and the web unit follow only when the moved file starts once.
"""

import errno
import filecmp
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

from .. import resources
from ..config import _xdg

ICON_SRC = resources.ROOT / "assets/podstage.svg"

TRAY_ARG = "--tray"

_CONFIG_HOME = _xdg("XDG_CONFIG_HOME", Path.home() / ".config")
_DATA_HOME = _xdg("XDG_DATA_HOME", Path.home() / ".local/share")
AUTOSTART_FILE = _CONFIG_HOME / "autostart/podstage.desktop"
MENU_DIR = _DATA_HOME / "applications"
MENU_FILE = MENU_DIR / "podstage.desktop"
# hicolor scalable app icon → `Icon=podstage` resolves to it in any DE.
ICON_DEST = _DATA_HOME / "icons/hicolor/scalable/apps/podstage.svg"
# A convention (Gear Lever, AppImageLauncher), not an XDG directory.
APPLICATIONS = Path.home() / "Applications"


def _launcher() -> Path | None:
    """The file that starts the GUI of this install, None if there is none.

    The AppImage runtime exports ``APPIMAGE`` (the image file, not its mount);
    a checkout starts through ``ui.sh``; a pip/pipx install through its
    ``podstage-ui`` script.
    """
    image = os.environ.get("APPIMAGE")
    if image:
        return Path(image)
    if resources.IS_CHECKOUT:
        return resources.ROOT / "ui.sh"
    script = shutil.which("podstage-ui")
    if script:
        return Path(script)
    found = Path(sys.executable).with_name("podstage-ui")
    return found if found.exists() else None


def launcher_exec() -> str:
    """The Exec value for the entries, quoted for paths with spaces."""
    launcher = _launcher()
    return f'"{launcher}"' if launcher else ""


def entry_launcher(path: Path) -> Path | None:
    """The launcher an entry's ``Exec=`` names (first argument, quotes
    removed); None without file or Exec."""
    try:
        text = path.read_text()
    except OSError:
        return None
    for line in text.splitlines():
        if line.startswith("Exec="):
            try:
                words = shlex.split(line[5:])
            except ValueError:
                return None
            return Path(words[0]) if words else None
    return None


def _entry_is_tray(path: Path) -> bool:
    try:
        lines = path.read_text().splitlines()
    except OSError:
        return False
    return any(ln.startswith("Exec=") and ln.endswith(f" {TRAY_ARG}") for ln in lines)


def desktop_entry(*, autostart: bool, tray: bool = False) -> str:
    """A .desktop entry launching the GUI. ``autostart`` adds the KDE
    autostart-ordering hint; the menu variant adds launcher categories.
    ``tray`` appends ``--tray`` (GUI without a window)."""
    lines = [
        "[Desktop Entry]",
        "Type=Application",
        "Name=podstage",
        "Comment=podstage Streaming-Server GUI",
        f"Exec={launcher_exec()}{' ' + TRAY_ARG if tray else ''}",
        "Icon=podstage",
        "Terminal=false",
    ]
    if autostart:
        lines.append("X-KDE-autostart-after=panel")
    else:
        lines.append("Categories=Game;Utility;")
        lines.append("Keywords=stream;moonlight;sunshine;steam;")
    return "\n".join(lines) + "\n"


def _ensure_icon() -> None:
    """Install the app icon so `Icon=podstage` resolves (idempotent)."""
    if not ICON_SRC.exists():
        return
    ICON_DEST.parent.mkdir(parents=True, exist_ok=True)
    if not ICON_DEST.exists() or ICON_DEST.read_bytes() != ICON_SRC.read_bytes():
        ICON_DEST.write_bytes(ICON_SRC.read_bytes())


def _write(path: Path, *, autostart: bool, tray: bool = False) -> None:
    launcher = _launcher()
    if launcher is None or not launcher.exists():
        raise RuntimeError(f"launcher missing: {launcher or 'podstage-ui'}")
    _ensure_icon()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(desktop_entry(autostart=autostart, tray=tray))


# -- AppImage location -------------------------------------------------------

def appimage_path() -> Path | None:
    """The running AppImage file, None outside an AppImage or when the file
    is gone."""
    image = os.environ.get("APPIMAGE")
    return Path(image) if image and Path(image).is_file() else None


def downloads_dir() -> Path:
    """``xdg-user-dir DOWNLOAD``, else ``~/Downloads``. xdg-user-dir prints
    ``$HOME`` for an unset directory; taken as is, every file in the home
    would count as downloaded."""
    home = Path.home()
    if shutil.which("xdg-user-dir"):
        try:
            out = subprocess.run(["xdg-user-dir", "DOWNLOAD"], capture_output=True,
                                 text=True, timeout=5, check=False).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            out = ""
        if out and Path(out) != home:
            return Path(out)
    return home / "Downloads"


def _inside(path: Path, folder: Path) -> bool:
    return path.resolve().is_relative_to(folder.resolve())


def in_applications(path: Path) -> bool:
    return _inside(path, APPLICATIONS)


def in_downloads(path: Path) -> bool:
    return _inside(path, downloads_dir())


def move_appimage(dest_dir: Path | None = None) -> Path:
    """Move the running AppImage into ``dest_dir`` (``APPLICATIONS``) under
    its name, mode kept; returns the new path. A file of that name with other
    bytes is refused, one with the same bytes replaces the move. Across
    filesystems the copy goes to ``<name>.part`` first: a failed copy under
    the real name would be a truncated AppImage that starts nothing. The
    running process is unaffected: its mount holds the file open. Entries
    and the web unit still name the old path until the moved file starts
    once (:func:`refresh_entries`, ``service.ensure_default``)."""
    src = appimage_path()
    if src is None:
        raise RuntimeError("not running from an AppImage")
    dest = (dest_dir or APPLICATIONS) / src.name
    if dest.exists() and dest.resolve() == src.resolve():
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists():
        if not filecmp.cmp(src, dest, shallow=False):
            raise RuntimeError(f"{dest} exists")
        shutil.copymode(src, dest)
        src.unlink()
        return dest
    try:
        os.rename(src, dest)
    except OSError as e:
        if e.errno != errno.EXDEV:
            raise
        part = dest.with_name(dest.name + ".part")
        try:
            shutil.copy2(src, part)
            os.replace(part, dest)
        except BaseException:
            part.unlink(missing_ok=True)
            raise
        src.unlink()
    return dest


# -- autostart (login) ------------------------------------------------------

def autostart_is_enabled() -> bool:
    return AUTOSTART_FILE.exists()


def autostart_mode() -> str:
    """``off`` (no entry), ``tray`` (Exec ends in ``--tray``) or ``window``."""
    if not AUTOSTART_FILE.exists():
        return "off"
    return "tray" if _entry_is_tray(AUTOSTART_FILE) else "window"


def autostart_enable(tray: bool = False) -> None:
    _write(AUTOSTART_FILE, autostart=True, tray=tray)


def autostart_disable() -> None:
    AUTOSTART_FILE.unlink(missing_ok=True)


# -- application menu -------------------------------------------------------

def menu_is_installed() -> bool:
    return MENU_FILE.exists()


def menu_install() -> None:
    _write(MENU_FILE, autostart=False)
    _refresh_menu()


def menu_remove() -> None:
    MENU_FILE.unlink(missing_ok=True)
    _refresh_menu()


def _refresh_menu() -> None:
    """Nudge desktops that cache the menu database. Best-effort — most DEs
    pick up the file without it."""
    if shutil.which("update-desktop-database"):
        subprocess.run(["update-desktop-database", str(MENU_DIR)],
                       capture_output=True, timeout=30, check=False)


def refresh_entries() -> list[Path]:
    """Rewrite installed entries whose Exec no longer names this install's
    launcher. A moved AppImage, or a switch between AppImage and checkout,
    leaves an entry that starts nothing, silently. Entries that are absent
    stay absent. The launcher is compared alone and a rewrite keeps the
    ``--tray`` flag the file had. Returns the files rewritten."""
    current = _launcher()
    rewritten = []
    for path, autostart in ((AUTOSTART_FILE, True), (MENU_FILE, False)):
        if not path.exists() or entry_launcher(path) == current:
            continue
        try:
            _write(path, autostart=autostart, tray=_entry_is_tray(path))
        except RuntimeError:
            continue
        rewritten.append(path)
    if MENU_FILE in rewritten:
        _refresh_menu()
    return rewritten


# -- teardown ---------------------------------------------------------------

def installed_paths() -> list[Path]:
    """The integration files currently on disk, in removal order. All three
    live under podstage-specific names, so uninstall can drop them blindly."""
    return [p for p in (MENU_FILE, AUTOSTART_FILE, ICON_DEST) if p.exists()]


def remove_all() -> list[str]:
    """Remove both entries and the installed icon. Returns the labels of what
    was actually there."""
    removed = []
    if menu_is_installed():
        menu_remove()
        removed.append("menu entry")
    if autostart_is_enabled():
        autostart_disable()
        removed.append("autostart")
    if ICON_DEST.exists():
        ICON_DEST.unlink(missing_ok=True)
        removed.append("icon")
    return removed
