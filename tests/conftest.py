"""Shared fixtures: keep tests away from the real per-install state."""

import pytest

from podstage import config
from podstage.core import desktop, doctor, runtime, udev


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
