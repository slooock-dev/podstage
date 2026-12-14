"""XDG desktop integration for the server GUI.

Two independent, user-level (no root) integrations, both plain ``.desktop``
files pointing at the launcher of this install (:func:`launcher_exec`):

  * autostart — ~/.config/autostart/podstage.desktop → GUI launches at login
    ("PC on → server GUI is up").
  * application menu — ~/.local/share/applications/podstage.desktop → the
    GUI shows up in the distribution's app launcher.

Toggled from the GUI's setup page or with ``podstage desktop``; removed again
by ``podstage uninstall`` (see :mod:`podstage.core.teardown`).
"""

import os
import shutil
import subprocess
import sys
from pathlib import Path

from .. import resources

ICON_SRC = resources.ROOT / "assets/podstage.svg"

AUTOSTART_FILE = Path.home() / ".config/autostart/podstage.desktop"
MENU_DIR = Path.home() / ".local/share/applications"
MENU_FILE = MENU_DIR / "podstage.desktop"
# hicolor scalable app icon → `Icon=podstage` resolves to it in any DE.
ICON_DEST = Path.home() / ".local/share/icons/hicolor/scalable/apps/podstage.svg"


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


def desktop_entry(*, autostart: bool) -> str:
    """A .desktop entry launching the GUI. ``autostart`` adds the KDE
    autostart-ordering hint; the menu variant adds launcher categories."""
    lines = [
        "[Desktop Entry]",
        "Type=Application",
        "Name=podstage",
        "Comment=podstage Streaming-Server GUI",
        f"Exec={launcher_exec()}",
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


def _write(path: Path, *, autostart: bool) -> None:
    launcher = _launcher()
    if launcher is None or not launcher.exists():
        raise RuntimeError(f"launcher missing: {launcher or 'podstage-ui'}")
    _ensure_icon()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(desktop_entry(autostart=autostart))


# -- autostart (login) ------------------------------------------------------

def autostart_is_enabled() -> bool:
    return AUTOSTART_FILE.exists()


def autostart_enable() -> None:
    _write(AUTOSTART_FILE, autostart=True)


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
    stay absent. Returns the files rewritten."""
    expected = f"Exec={launcher_exec()}\n"
    rewritten = []
    for path, autostart in ((AUTOSTART_FILE, True), (MENU_FILE, False)):
        if not path.exists() or expected in path.read_text():
            continue
        try:
            _write(path, autostart=autostart)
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
