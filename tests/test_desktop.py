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
