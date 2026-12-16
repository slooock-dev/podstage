import errno
import importlib
import os
import subprocess
from pathlib import Path

import pytest

from podstage.core import desktop


@pytest.fixture
def paths(tmp_path: Path, monkeypatch):
    launcher = tmp_path / "ui.sh"
    launcher.write_text("#!/bin/sh\n")
    icon_src = tmp_path / "podstage.svg"
    icon_src.write_text("<svg/>")
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(desktop.resources, "IS_CHECKOUT", True)
    monkeypatch.setattr(desktop.resources, "ROOT", tmp_path)
    monkeypatch.setattr(desktop, "ICON_SRC", icon_src)
    monkeypatch.setattr(desktop, "ICON_DEST", tmp_path / "icons/podstage.svg")
    monkeypatch.setattr(desktop, "AUTOSTART_FILE", tmp_path / "autostart/podstage.desktop")
    monkeypatch.setattr(desktop, "MENU_DIR", tmp_path / "applications")
    monkeypatch.setattr(desktop, "MENU_FILE", tmp_path / "applications/podstage.desktop")
    return tmp_path


def test_autostart_roundtrip(paths):
    assert not desktop.autostart_is_enabled()
    desktop.autostart_enable()
    assert desktop.autostart_is_enabled()
    assert "X-KDE-autostart-after" in desktop.AUTOSTART_FILE.read_text()
    desktop.autostart_disable()
    assert not desktop.autostart_is_enabled()
    desktop.autostart_disable()  # idempotent


def test_menu_roundtrip_installs_icon(paths, monkeypatch):
    monkeypatch.setattr(desktop.shutil, "which", lambda _n: None)  # skip db refresh
    assert not desktop.menu_is_installed()
    desktop.menu_install()
    assert desktop.menu_is_installed()
    text = desktop.MENU_FILE.read_text()
    assert "Categories=Game;Utility;" in text
    assert "Icon=podstage" in text
    assert desktop.ICON_DEST.exists()  # icon installed alongside
    desktop.menu_remove()
    assert not desktop.menu_is_installed()


def test_write_requires_launcher(paths):
    (paths / "ui.sh").unlink()
    with pytest.raises(RuntimeError):
        desktop.autostart_enable()


def test_remove_all_clears_entries_and_icon(paths, monkeypatch):
    monkeypatch.setattr(desktop, "_refresh_menu", lambda: None)
    assert desktop.remove_all() == []          # nothing installed yet
    assert desktop.installed_paths() == []
    desktop.menu_install()
    desktop.autostart_enable()
    assert desktop.installed_paths() == [desktop.MENU_FILE, desktop.AUTOSTART_FILE,
                                         desktop.ICON_DEST]
    assert desktop.remove_all() == ["menu entry", "autostart", "icon"]
    assert desktop.installed_paths() == []


def test_entry_variants():
    assert "X-KDE-autostart-after" in desktop.desktop_entry(autostart=True)
    assert "Categories" in desktop.desktop_entry(autostart=False)


def test_launcher_inside_an_appimage_is_the_appimage(tmp_path, monkeypatch):
    image = tmp_path / "my apps/podstage-x86_64.AppImage"
    image.parent.mkdir()
    image.write_text("")
    monkeypatch.setenv("APPIMAGE", str(image))
    assert desktop.launcher_exec() == f'"{image}"'


def test_launcher_in_a_checkout_is_ui_sh(monkeypatch):
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(desktop.resources, "IS_CHECKOUT", True)
    assert desktop.launcher_exec() == f'"{desktop.resources.ROOT / "ui.sh"}"'


def test_launcher_of_a_pip_install_is_the_gui_script(tmp_path, monkeypatch):
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(desktop.resources, "IS_CHECKOUT", False)
    script = tmp_path / "podstage-ui"
    monkeypatch.setattr(desktop.shutil, "which",
                        lambda n: str(script) if n == "podstage-ui" else None)
    assert desktop.launcher_exec() == f'"{script}"'


def test_refresh_rewrites_entries_pointing_elsewhere(paths, monkeypatch):
    """A moved AppImage or a switch to the checkout leaves an Exec line that
    starts nothing; the GUI rewrites the entries it finds at startup."""
    monkeypatch.setattr(desktop, "_refresh_menu", lambda: None)
    desktop.autostart_enable()
    desktop.AUTOSTART_FILE.write_text(
        desktop.AUTOSTART_FILE.read_text().replace(
            desktop.launcher_exec(), '"/gone/podstage.AppImage"'))
    assert desktop.refresh_entries() == [desktop.AUTOSTART_FILE]
    assert desktop.launcher_exec() in desktop.AUTOSTART_FILE.read_text()
    assert desktop.refresh_entries() == []        # current: untouched
    assert not desktop.menu_is_installed()        # absent stays absent


def test_paths_follow_xdg(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "cfg"))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "data"))
    try:
        importlib.reload(desktop)
        assert desktop.AUTOSTART_FILE == tmp_path / "cfg/autostart/podstage.desktop"
        assert desktop.MENU_FILE == tmp_path / "data/applications/podstage.desktop"
        assert desktop.ICON_DEST.is_relative_to(tmp_path / "data")
    finally:
        monkeypatch.undo()
        importlib.reload(desktop)


def test_tray_entry_and_mode(paths):
    assert desktop.autostart_mode() == "off"
    desktop.autostart_enable(tray=True)
    text = desktop.AUTOSTART_FILE.read_text()
    assert f'Exec="{paths / "ui.sh"}" --tray\n' in text
    assert "X-KDE-autostart-after=panel" in text
    assert desktop.autostart_mode() == "tray"
    desktop.autostart_enable()
    assert desktop.autostart_mode() == "window"
    assert "--tray" not in desktop.AUTOSTART_FILE.read_text()
    desktop.autostart_disable()
    assert desktop.autostart_mode() == "off"


def test_refresh_keeps_tray_and_swaps_launcher(paths, monkeypatch):
    monkeypatch.setattr(desktop, "_refresh_menu", lambda: None)
    new = paths / "podstage-0.9.3.AppImage"
    new.write_text("")
    monkeypatch.setenv("APPIMAGE", str(new))
    old = '"/old/podstage-0.9.2.AppImage"'
    desktop.AUTOSTART_FILE.parent.mkdir(parents=True)
    desktop.AUTOSTART_FILE.write_text(
        desktop.desktop_entry(autostart=True, tray=True).replace(
            desktop.launcher_exec(), old))
    desktop.MENU_FILE.parent.mkdir(parents=True)
    desktop.MENU_FILE.write_text(
        desktop.desktop_entry(autostart=False).replace(desktop.launcher_exec(), old))
    assert desktop.refresh_entries() == [desktop.AUTOSTART_FILE, desktop.MENU_FILE]
    text = desktop.AUTOSTART_FILE.read_text()
    assert f'Exec="{new}" --tray\n' in text
    assert "--tray" not in desktop.MENU_FILE.read_text()
    os.utime(desktop.AUTOSTART_FILE, (1, 1))
    assert desktop.refresh_entries() == []
    assert desktop.AUTOSTART_FILE.stat().st_mtime == 1


def test_entry_launcher_parses_quoted_exec(tmp_path):
    f = tmp_path / "e.desktop"
    f.write_text('[Desktop Entry]\nExec="/a b/x.AppImage" --tray\n')
    assert desktop.entry_launcher(f) == Path("/a b/x.AppImage")
    f.write_text("[Desktop Entry]\nName=x\n")
    assert desktop.entry_launcher(f) is None
    assert desktop.entry_launcher(tmp_path / "missing.desktop") is None


@pytest.fixture
def image(tmp_path: Path, monkeypatch):
    """A fake AppImage under a fake Downloads, ``APPLICATIONS`` in tmp."""
    src = tmp_path / "Downloads/podstage-0.9.3-x86_64.AppImage"
    src.parent.mkdir()
    src.write_bytes(b"\x7fELF image")
    src.chmod(0o750)
    monkeypatch.setenv("APPIMAGE", str(src))
    monkeypatch.setattr(desktop, "APPLICATIONS", tmp_path / "Applications")
    return src


def test_move_appimage_moves_and_keeps_mode(image):
    new = desktop.move_appimage()
    assert new == desktop.APPLICATIONS / image.name
    assert not image.exists()
    assert new.read_bytes() == b"\x7fELF image"
    assert new.stat().st_mode & 0o777 == 0o750


def test_move_appimage_refuses_a_different_file(image):
    other = desktop.APPLICATIONS / image.name
    other.parent.mkdir()
    other.write_bytes(b"another build")
    with pytest.raises(RuntimeError, match="exists"):
        desktop.move_appimage()
    assert image.read_bytes() == b"\x7fELF image"
    assert other.read_bytes() == b"another build"


def test_move_appimage_same_bytes_drops_source(image):
    same = desktop.APPLICATIONS / image.name
    same.parent.mkdir()
    same.write_bytes(image.read_bytes())
    same.chmod(0o644)
    assert desktop.move_appimage() == same
    assert not image.exists()
    assert same.stat().st_mode & 0o777 == 0o750


def test_move_appimage_without_an_appimage(monkeypatch):
    monkeypatch.delenv("APPIMAGE", raising=False)
    assert desktop.appimage_path() is None
    with pytest.raises(RuntimeError):
        desktop.move_appimage()


def test_in_downloads_and_applications(image, tmp_path, monkeypatch):
    assert desktop.appimage_path() == image
    assert desktop.in_applications(desktop.APPLICATIONS / image.name)
    assert not desktop.in_applications(image)
    monkeypatch.setattr(desktop.shutil, "which",
                        lambda n: "/usr/bin/xdg-user-dir" if n == "xdg-user-dir" else None)

    def user_dir(out: str):
        return lambda cmd, **_k: subprocess.CompletedProcess(cmd, 0, out + "\n", "")

    monkeypatch.setattr(desktop.subprocess, "run", user_dir(str(image.parent)))
    assert desktop.in_downloads(image)
    assert not desktop.in_downloads(desktop.APPLICATIONS / image.name)
    # xdg-user-dir prints $HOME for an unset dir: that is not Downloads.
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setattr(desktop.subprocess, "run", user_dir(str(tmp_path / "home")))
    assert desktop.downloads_dir() == tmp_path / "home/Downloads"
    assert not desktop.in_downloads(tmp_path / "home/podstage.AppImage")
    monkeypatch.setattr(desktop.shutil, "which", lambda _n: None)
    assert desktop.in_downloads(tmp_path / "home/Downloads/podstage.AppImage")


def _cross_device(monkeypatch):
    def rename(*_a):
        raise OSError(errno.EXDEV, "Invalid cross-device link")
    monkeypatch.setattr(desktop.os, "rename", rename)


def test_move_appimage_across_devices_keeps_mode(image, monkeypatch):
    _cross_device(monkeypatch)
    new = desktop.move_appimage()
    assert new.read_bytes() == b"\x7fELF image"
    assert new.stat().st_mode & 0o777 == 0o750
    assert not image.exists()
    assert not list(desktop.APPLICATIONS.glob("*.part"))


def test_move_appimage_failed_copy_leaves_no_file(image, monkeypatch):
    _cross_device(monkeypatch)

    def short_copy(src, dst, **_k):
        Path(dst).write_bytes(b"\x7fE")
        raise OSError(errno.ENOSPC, "No space left on device")

    monkeypatch.setattr(desktop.shutil, "copy2", short_copy)
    with pytest.raises(OSError):
        desktop.move_appimage()
    assert list(desktop.APPLICATIONS.iterdir()) == []
    assert image.read_bytes() == b"\x7fELF image"


def test_tests_never_reach_the_real_applications_folder(tmp_path):
    """conftest points the move target at tmp: a test moving an AppImage
    must not write the developer's ~/Applications."""
    assert desktop.APPLICATIONS.is_relative_to(tmp_path)
