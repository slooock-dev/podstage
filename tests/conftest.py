"""Shared fixtures: keep tests away from the real per-install state."""

from pathlib import Path

import pytest

from podstage import config
from podstage.core import desktop, doctor, games, runtime, steam, udev

# The real lookup, for the tests that exercise it over a patched home.
_REAL_HOME_LINK = games.home_link


@pytest.fixture(autouse=True)
def _tmp_desktop_files(tmp_path, monkeypatch):
    """Point the XDG integration files at tmp paths. Uninstall removes them,
    so without this a test run would delete the developer's own menu entry
    and autostart (both are resolved from $HOME at import time)."""
    monkeypatch.setattr(desktop, "MENU_DIR", tmp_path / "applications")
    monkeypatch.setattr(desktop, "MENU_FILE",
                        tmp_path / "applications/podstage.desktop")
    monkeypatch.setattr(desktop, "AUTOSTART_FILE",
                        tmp_path / "autostart/podstage.desktop")
    monkeypatch.setattr(desktop, "ICON_DEST",
                        tmp_path / "icons/hicolor/scalable/apps/podstage.svg")


@pytest.fixture(autouse=True)
def _tmp_web_credentials(tmp_path, monkeypatch):
    """Point the web-credentials store at a tmp file so no test reads or
    creates the user's real ~/.local/share/podstage credentials."""
    monkeypatch.setattr(config, "WEB_CREDENTIALS_FILE",
                        tmp_path / "web_credentials.json")
    # Same for what podstage recorded as its own ufw fixes: a developer host
    # that ran the fix must not change what the checks report.
    monkeypatch.setattr(doctor, "UFW_FIX_STATE", tmp_path / "ufw-fix.json")


@pytest.fixture(autouse=True)
def _tmp_cdi_spec(tmp_path, monkeypatch):
    """The moonshine start and the doctor sandbox probe regenerate a CDI spec
    with the host's nvidia-ctk, and a failed run deletes the previous one.
    Neither the tool nor the user's data dir is part of a test; a test that
    needs a generated spec stubs ``_run`` and ``shutil.which`` itself."""
    monkeypatch.setattr(runtime, "CDI_SPEC_DIR", tmp_path / "cdi")
    real_which = runtime.shutil.which
    monkeypatch.setattr(runtime.shutil, "which",
                        lambda name, *a, **kw: None if name == "nvidia-ctk"
                        else real_which(name, *a, **kw))


@pytest.fixture(autouse=True)
def _tmp_seat_rule(tmp_path, monkeypatch):
    """A sunshine start reads the installed seat rule and refuses without
    it, so a test never depends on the host's /etc. Absent by default; a
    test that starts sunshine requests ``seat_rule``."""
    monkeypatch.setattr(udev, "STATIC_DEST",
                        tmp_path / "etc-udev" / "99-podstage-virtual-inputs.rules")


@pytest.fixture
def seat_rule(_tmp_seat_rule) -> Path:
    """The shipped seat rule, installed at the patched path."""
    udev.STATIC_DEST.parent.mkdir(parents=True, exist_ok=True)
    udev.STATIC_DEST.write_text(udev.STATIC_SRC.read_text())
    return udev.STATIC_DEST


@pytest.fixture(autouse=True)
def _tmp_modules_load(tmp_path, monkeypatch):
    """The udev check and the teardown inventory read the installed
    modules-load file, which exists on a developer host after one install.
    A test that needs it present writes it."""
    monkeypatch.setattr(udev, "MODULES_DEST", tmp_path / "modules-load-podstage.conf")


@pytest.fixture(autouse=True)
def _tmp_config_file(tmp_path, monkeypatch):
    """The CLI and GUI entry points pin the sandbox location into config.toml;
    a test that runs them must not write the developer's real config."""
    monkeypatch.setattr(config, "CONFIG_FILE", tmp_path / "config-default.toml")


@pytest.fixture(autouse=True)
def _tmp_saves_root(tmp_path, monkeypatch):
    """Save vaults go to a tmp dir: a session built in a test creates its
    vault root, which must not land in the user's data dir."""
    monkeypatch.setattr(config, "SAVES_ROOT", tmp_path / "saves")


@pytest.fixture(autouse=True)
def _tmp_own_root(tmp_path, monkeypatch):
    """Own copies go to a tmp dir: a session built in a test copies desktop
    files there, which must not land in the user's data dir."""
    monkeypatch.setattr(config, "OWN_ROOT", tmp_path / "own")


@pytest.fixture(autouse=True)
def _no_home_link(tmp_path, monkeypatch):
    """Whether the host home is a /home symlink differs per machine, and a
    session built with the link writes its /home root into the user's data
    dir. Default: no link, root and sandbox homes under tmp_path (sandbox
    path checks resolve the homes folder, which must not be the real one)."""
    monkeypatch.setattr(games, "home_link", lambda: None)
    monkeypatch.setattr(runtime, "HOME_ROOT", tmp_path / "home-root")
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", tmp_path / "homes")


@pytest.fixture(autouse=True)
def _no_desktop_steam(monkeypatch):
    """No Steam runs: a real pgrep sees the developer's desktop Steam, and
    the session start would then read the host and sandbox accounts. A test
    that needs one patches ``steam.pgrep_steam`` itself."""
    monkeypatch.setattr(steam, "pgrep_steam", lambda: "")


@pytest.fixture
def linked_home(monkeypatch):
    """Host home /home/user linked to /var/home/user, without reading the
    real /home: the lookup is restored, its two inputs patched."""
    monkeypatch.setattr(games, "home_link", _REAL_HOME_LINK)
    monkeypatch.setattr(Path, "home", lambda: Path("/home/user"))
    monkeypatch.setattr(games, "host_home", lambda: Path("/var/home/user"))
