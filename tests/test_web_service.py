"""The web service user unit, its default-on rule and the mDNS publisher.
systemctl, loginctl and avahi are recorded by conftest, never run."""

import json
import os
import socket
from unittest.mock import ANY

import pytest

from podstage import config, resources
from podstage.web import server, service

APPIMAGE = "/opt/apps/podstage.AppImage"


@pytest.fixture
def appimage(monkeypatch):
    monkeypatch.setenv("APPIMAGE", APPIMAGE)


@pytest.fixture
def checkout(monkeypatch):
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(resources, "IS_CHECKOUT", True)


def _exec_start(text: str) -> str:
    return next(line for line in text.splitlines() if line.startswith("ExecStart="))


# -- unit text -----------------------------------------------------------------

def test_unit_text_for_an_appimage(appimage):
    text = service.unit_text()
    assert _exec_start(text) == f'ExecStart="{APPIMAGE}" serve'
    assert "Restart=on-failure" in text.splitlines()
    assert "RestartSec=10" in text.splitlines()
    assert "Environment=PYTHONUNBUFFERED=1" in text.splitlines()
    assert "PYTHONPATH" not in text
    assert "WantedBy=default.target" in text.splitlines()
    # A launcher that is gone stops retrying instead of restarting forever.
    assert f"StartLimitBurst={service.START_LIMIT_BURST}" in text.splitlines()
    assert f"StartLimitIntervalSec={service.START_LIMIT_INTERVAL}" in text.splitlines()
    assert text.index("StartLimitBurst") < text.index("[Service]")
    assert "network-online" not in text


def test_unit_text_for_a_checkout(checkout):
    text = service.unit_text()
    assert _exec_start(text).endswith(" -m podstage.cli serve")
    assert f"Environment=PYTHONPATH={resources.ROOT / 'src'}" in text.splitlines()


def test_unit_text_for_a_pip_install(monkeypatch):
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(resources, "IS_CHECKOUT", False)
    monkeypatch.setattr(service.shutil, "which",
                        lambda name: "/opt/venv/bin/podstage" if name == "podstage" else None)
    assert service.launcher_argv() == ["/opt/venv/bin/podstage", "serve"]
    assert _exec_start(service.unit_text()) == 'ExecStart="/opt/venv/bin/podstage" serve'


def test_unit_text_keeps_spaces_and_specifiers_literal(monkeypatch):
    monkeypatch.setenv("APPIMAGE", "/opt/my apps/100%$HOME.AppImage")
    assert _exec_start(service.unit_text()) == \
        'ExecStart="/opt/my apps/100%%$$HOME.AppImage" serve'


def test_unit_text_without_a_launcher_raises(monkeypatch):
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(resources, "IS_CHECKOUT", False)
    monkeypatch.setattr(service.shutil, "which", lambda name: None)
    monkeypatch.setattr(service.sys, "executable", "/nonexistent/python3")
    assert service.launcher_argv() is None
    with pytest.raises(RuntimeError):
        service.unit_text()


# -- enable / disable ----------------------------------------------------------

def test_enable_writes_starts_and_persists(appimage, web_service_calls):
    service.enable()
    assert service.UNIT_FILE.read_text() == service.unit_text()
    assert web_service_calls.calls == [
        ["systemctl", "--user", "daemon-reload"],
        ["systemctl", "--user", "enable", "--now", "podstage-web.service"],
    ]
    assert config.AppConfig.load(config.CONFIG_FILE).web.enabled is True


def test_enable_restarts_a_unit_whose_file_changed(appimage, web_service_calls, monkeypatch):
    service.enable()
    web_service_calls.calls.clear()
    service.enable()
    assert ["systemctl", "--user", "restart", service.UNIT_NAME] not in web_service_calls.calls
    monkeypatch.setenv("APPIMAGE", "/opt/apps/podstage-new.AppImage")
    service.enable()
    assert web_service_calls.calls[-1] == ["systemctl", "--user", "restart", service.UNIT_NAME]


def test_enable_failure_leaves_no_unit_and_no_decision(appimage, web_service_calls):
    web_service_calls.reply = lambda argv: (1, "Failed to connect to bus") \
        if "enable" in argv else (0, "")
    with pytest.raises(RuntimeError, match="Failed to connect to bus"):
        service.enable()
    assert not service.UNIT_FILE.exists()
    assert config.AppConfig.load(config.CONFIG_FILE).web.enabled is None
    # enable --now that fails at the start has created the wants link already
    assert web_service_calls.calls[-2:] == [
        ["systemctl", "--user", "disable", service.UNIT_NAME],
        ["systemctl", "--user", "daemon-reload"]]


def test_enable_failure_restores_the_previous_unit(appimage, web_service_calls, monkeypatch):
    service.enable()
    before = service.UNIT_FILE.read_text()
    monkeypatch.setenv("APPIMAGE", "/opt/apps/podstage-new.AppImage")
    web_service_calls.reply = lambda argv: (1, "start failed") if "restart" in argv else (0, "")
    with pytest.raises(RuntimeError):
        service.enable()
    assert service.UNIT_FILE.read_text() == before
    assert ["systemctl", "--user", "disable", service.UNIT_NAME] not in web_service_calls.calls


def test_enable_resets_the_failed_state_of_an_existing_unit(appimage, web_service_calls):
    """After the start limit was hit, systemd refuses starts until reset."""
    service.enable()
    web_service_calls.calls.clear()
    service.enable()
    assert web_service_calls.calls.index(
        ["systemctl", "--user", "reset-failed", service.UNIT_NAME]) < \
        web_service_calls.calls.index(
            ["systemctl", "--user", "enable", "--now", service.UNIT_NAME])


def test_disable_removes_and_persists(appimage, web_service_calls):
    service.enable()
    web_service_calls.calls.clear()
    service.disable()
    assert not service.UNIT_FILE.exists()
    assert ["systemctl", "--user", "disable", "--now", service.UNIT_NAME] \
        in web_service_calls.calls
    assert config.AppConfig.load(config.CONFIG_FILE).web.enabled is False


def test_disable_without_a_unit_only_records_the_answer(web_service_calls):
    service.disable()
    assert web_service_calls.calls == []
    assert config.AppConfig.load(config.CONFIG_FILE).web.enabled is False


# -- default on ----------------------------------------------------------------

def test_ensure_default_asks_an_existing_install(appimage, web_service_calls):
    config.CONFIG_FILE.write_text('[[sessions]]\nname = "deck"\n')
    assert service.ensure_default() == "ask"
    assert not service.UNIT_FILE.exists()
    assert web_service_calls.calls == []


def test_ensure_default_asks_an_existing_config_without_sandboxes(appimage):
    """Seeding a profile into it is no opt-in to the web service (F4)."""
    config.CONFIG_FILE.write_text('language = "en"\n')
    assert service.ensure_default() == "ask"
    assert not service.UNIT_FILE.exists()
    assert config.AppConfig.load(config.CONFIG_FILE).web.enabled is None


def test_ensure_default_enables_a_new_install(appimage, web_service_calls):
    assert not config.CONFIG_FILE.exists()
    assert service.ensure_default() == "enabled"
    assert service.UNIT_FILE.exists()
    assert ["systemctl", "--user", "enable", "--now", service.UNIT_NAME] \
        in web_service_calls.calls
    assert service.ensure_default() == "ok"


def test_ensure_default_moves_the_unit_to_an_updated_appimage(appimage, web_service_calls,
                                                              monkeypatch):
    """The AppImage name carries the version: an update moves the launcher."""
    assert service.ensure_default() == "enabled"
    monkeypatch.setenv("APPIMAGE", "/opt/apps/podstage-0.9.0-x86_64.AppImage")
    web_service_calls.calls.clear()
    assert service.ensure_default() == "updated"
    assert _exec_start(service.UNIT_FILE.read_text()) == \
        'ExecStart="/opt/apps/podstage-0.9.0-x86_64.AppImage" serve'
    assert ["systemctl", "--user", "restart", service.UNIT_NAME] in web_service_calls.calls
    assert service.ensure_default() == "ok"


def test_ensure_default_leaves_a_disabled_service_off(appimage):
    config.CONFIG_FILE.write_text('[[sessions]]\nname = "deck"\n[web]\nenabled = false\n')
    assert service.ensure_default() == "off"
    assert not service.UNIT_FILE.exists()


# -- status --------------------------------------------------------------------

def test_status_reports_config_and_unit(appimage, web_service_calls, monkeypatch):
    monkeypatch.setattr(service.runtime, "lan_ips", lambda: ["192.0.2.10", "192.0.2.20"])
    assert service.status() == {"enabled": None, "unit": False, "active": False,
                                "bind": "lan", "port": 47800, "url": None}
    service.enable()
    st = service.status()
    assert st["enabled"] is True and st["unit"] and st["active"]
    assert st["url"] == "http://192.0.2.10:47800"
    web_service_calls.reply = lambda argv: (3, "inactive") if "is-active" in argv else (0, "")
    assert service.status()["active"] is False
    assert service.status()["url"] is None


def test_base_urls_follow_bind_and_port(monkeypatch):
    monkeypatch.setattr(service.runtime, "lan_ips", lambda: ["192.0.2.10", "192.0.2.20"])
    lan = config.WebConfig(enabled=True, bind="lan", port=47801)
    assert service.base_urls(lan) == ["http://192.0.2.10:47801", "http://192.0.2.20:47801"]
    loop = config.WebConfig(enabled=True, bind="127.0.0.1")
    assert service.base_urls(loop) == ["http://127.0.0.1:47800"]
    monkeypatch.setattr(service.runtime, "lan_ips", list)
    monkeypatch.setattr(socket, "gethostname", lambda: "living-room-pc")
    assert service.base_urls(lan) == ["http://living-room-pc.local:47801"]


def test_unit_is_current_names_this_install(appimage, monkeypatch):
    assert not service.unit_is_current()
    service.enable()
    assert service.unit_is_current()
    monkeypatch.setenv("APPIMAGE", "/opt/apps/podstage-new.AppImage")
    assert not service.unit_is_current()


def test_unit_is_current_in_a_checkout_accepts_another_interpreter(checkout, monkeypatch,
                                                                   tmp_path):
    other = tmp_path / "python3"
    other.write_text("")
    other.chmod(0o755)
    monkeypatch.setattr(service.sys, "executable", str(other))
    service.enable()
    monkeypatch.setattr(service.sys, "executable", "/usr/bin/python3")
    assert service.unit_is_current()
    other.unlink()
    assert not service.unit_is_current()


@pytest.mark.parametrize("answer, expected", [((0, "Linger=no"), False),
                                              ((0, "Linger=yes"), True),
                                              ((1, "no such user"), None)])
def test_linger(web_service_calls, answer, expected):
    web_service_calls.reply = lambda argv: answer
    assert service.linger() is expected
    assert web_service_calls.calls[0][:3] == ["loginctl", "show-user", ANY]


# -- mDNS ----------------------------------------------------------------------

def test_start_mdns_announces_on_the_lan(web_service_calls, monkeypatch):
    monkeypatch.setattr(service.shutil, "which", lambda name: f"/usr/bin/{name}")
    monkeypatch.setattr(socket, "gethostname", lambda: "living-room-pc")
    assert service.start_mdns(47800, "lan") == 4242
    assert web_service_calls.spawned == [
        ["avahi-publish-service", "living-room-pc", "_podstage._tcp", "47800", ANY, "api=1"]]
    assert web_service_calls.spawned[0][4].startswith("version=")


def test_start_mdns_stays_quiet_on_loopback_or_without_avahi(web_service_calls, monkeypatch):
    monkeypatch.setattr(service.shutil, "which", lambda name: f"/usr/bin/{name}")
    assert service.start_mdns(47800, "127.0.0.1") is None
    monkeypatch.setattr(service.shutil, "which", lambda name: None)
    assert service.start_mdns(47800, "lan") is None
    assert web_service_calls.spawned == []


def test_start_mdns_spawn_failure_serves_without_it(monkeypatch):
    monkeypatch.setattr(service.shutil, "which", lambda name: f"/usr/bin/{name}")

    def broken(argv):
        raise PermissionError(13, "Permission denied")

    monkeypatch.setattr(service, "_spawn", broken)
    assert service.start_mdns(47800, "lan") is None


def test_serve_publishes_while_listening_and_stops_on_exit(monkeypatch):
    events = []

    class FakeHttpd:
        def serve_forever(self):
            events.append("serving")
            raise KeyboardInterrupt

        def server_close(self):
            events.append("closed")

    monkeypatch.setattr(server, "make_server", lambda addr, port: FakeHttpd())
    monkeypatch.setattr(service, "start_mdns",
                        lambda port, bind: events.append(("mdns", port, bind)) or 77)
    monkeypatch.setattr(service, "stop_mdns", lambda pid: events.append(("stop", pid)))
    assert server.serve("lan", 47801) == 0
    assert events == [("mdns", 47801, "lan"), "serving", "closed", ("stop", 77)]


# -- the served build ----------------------------------------------------------

@pytest.fixture
def image_file(tmp_path, monkeypatch):
    """A real launcher file behind APPIMAGE: its identity is its stat."""
    path = tmp_path / "podstage.AppImage"
    path.write_bytes(b"build one")
    monkeypatch.setenv("APPIMAGE", str(path))
    return path


def _rebuild(path) -> None:
    """Replace the file at the same path, as a build script does."""
    st = path.stat()
    tmp = path.with_name(path.name + ".new")
    tmp.write_bytes(b"build two, same version")
    os.utime(tmp, ns=(st.st_atime_ns, st.st_mtime_ns + 1_000_000_000))
    os.replace(tmp, path)


def test_enable_records_the_launcher_it_started(image_file, web_service_calls):
    service.enable()
    assert json.loads(service.SERVED_FILE.read_text())["identity"] == \
        service.launcher_identity()


def test_ensure_default_restarts_a_unit_whose_launcher_was_rebuilt(image_file,
                                                                   web_service_calls):
    """Same path, same version: only the file's identity tells the builds apart."""
    assert service.ensure_default() == "enabled"
    web_service_calls.calls.clear()
    assert service.ensure_default() == "ok"
    assert ["systemctl", "--user", "restart", service.UNIT_NAME] \
        not in web_service_calls.calls
    _rebuild(image_file)
    assert service.ensure_default() == "updated"
    assert web_service_calls.calls[-1] == ["systemctl", "--user", "restart", service.UNIT_NAME]
    web_service_calls.calls.clear()
    assert service.ensure_default() == "ok"
    assert ["systemctl", "--user", "restart", service.UNIT_NAME] \
        not in web_service_calls.calls


def test_enable_restarts_a_running_unit_on_a_rebuilt_launcher(image_file, web_service_calls):
    service.enable()
    _rebuild(image_file)
    web_service_calls.calls.clear()
    service.enable()
    assert web_service_calls.calls[-1] == ["systemctl", "--user", "restart", service.UNIT_NAME]


def test_a_stopped_unit_is_not_restarted(image_file, web_service_calls):
    service.enable()
    _rebuild(image_file)
    web_service_calls.reply = lambda argv: (3, "inactive") if "is-active" in argv else (0, "")
    web_service_calls.calls.clear()
    assert service.ensure_default() == "ok"
    assert ["systemctl", "--user", "restart", service.UNIT_NAME] \
        not in web_service_calls.calls


def test_a_running_unit_without_a_record_is_restarted(image_file, web_service_calls):
    """A unit started by a build that records nothing serves an unknown build."""
    service.enable()
    service.SERVED_FILE.unlink()
    assert service.ensure_default() == "updated"


def test_the_record_of_a_live_unit_process_counts(image_file, web_service_calls, monkeypatch):
    """The served process records itself; a process outside the unit does not count."""
    service.enable()
    in_unit = {os.getpid(): True}
    monkeypatch.setattr(service, "_in_unit", lambda pid: in_unit.get(pid, False))
    service.record_served()
    assert json.loads(service.SERVED_FILE.read_text())["pid"] == os.getpid()
    assert not service.served_is_stale()
    _rebuild(image_file)
    assert service.served_is_stale()
    in_unit[os.getpid()] = False
    service.SERVED_FILE.write_text(json.dumps({"pid": os.getpid(),
                                               "identity": service.launcher_identity()}))
    assert service.served_is_stale()


def test_record_served_writes_nothing_outside_the_unit(image_file, monkeypatch):
    monkeypatch.setattr(service, "_in_unit", lambda pid: False)
    service.record_served()
    assert not service.SERVED_FILE.exists()


def test_checkout_identity_follows_the_sources(checkout, monkeypatch, tmp_path):
    """In a checkout the unit runs the source tree, whichever Python starts it."""
    src = tmp_path / "src" / "podstage"
    src.mkdir(parents=True)
    (src / "a.py").write_text("")
    monkeypatch.setattr(resources, "ROOT", tmp_path)
    first = service.launcher_identity()
    monkeypatch.setattr(service.sys, "executable", "/usr/bin/python3")
    assert service.launcher_identity() == first
    st = (src / "a.py").stat()
    os.utime(src / "a.py", ns=(st.st_atime_ns, st.st_mtime_ns + 1_000_000_000))
    assert service.launcher_identity() != first
    second = service.launcher_identity()
    (src / "b.py").write_text("")
    os.utime(src / "b.py", ns=(1, 1))
    assert service.launcher_identity() != second


def test_checkout_unit_restarts_on_changed_sources(checkout, monkeypatch, tmp_path,
                                                   web_service_calls):
    src = tmp_path / "src" / "podstage"
    src.mkdir(parents=True)
    (src / "a.py").write_text("")
    monkeypatch.setattr(resources, "ROOT", tmp_path)
    assert service.ensure_default() == "enabled"
    assert service.ensure_default() == "ok"
    st = (src / "a.py").stat()
    os.utime(src / "a.py", ns=(st.st_atime_ns, st.st_mtime_ns + 1_000_000_000))
    assert service.ensure_default() == "updated"


def test_an_entry_script_reached_through_a_link_is_one_build(tmp_path, monkeypatch,
                                                             web_service_calls):
    """pipx: the desktop resolves ~/.local/bin/podstage (a link), the unit's
    PATH the venv's script. One file, one identity, no restart."""
    monkeypatch.delenv("APPIMAGE", raising=False)
    monkeypatch.setattr(resources, "IS_CHECKOUT", False)
    script = tmp_path / "venv" / "bin" / "podstage"
    script.parent.mkdir(parents=True)
    script.write_text("#!/bin/sh\n")
    link = tmp_path / "local-bin" / "podstage"
    link.parent.mkdir()
    link.symlink_to(script)
    found = {"podstage": str(script)}
    monkeypatch.setattr(service.shutil, "which", lambda name: found.get(name))
    unit_side = service.launcher_identity()
    found["podstage"] = str(link)
    assert service.launcher_identity() == unit_side
    service._write_served(unit_side, None)
    assert not service.served_is_stale()


def test_serve_records_the_served_build(monkeypatch):
    seen = []

    class FakeHttpd:
        def serve_forever(self):
            raise KeyboardInterrupt

        def server_close(self):
            pass

    monkeypatch.setattr(server, "make_server", lambda addr, port: FakeHttpd())
    monkeypatch.setattr(service, "start_mdns", lambda port, bind: None)
    monkeypatch.setattr(service, "record_served", lambda: seen.append("recorded"))
    assert server.serve("127.0.0.1", 47801) == 0
    assert seen == ["recorded"]


# -- CLI -----------------------------------------------------------------------

def _ok_check():
    from podstage.core import doctor
    return doctor.CheckResult("podman", doctor.Status.OK, "ok")

def test_cli_enable_status_disable(appimage, web_service_calls, monkeypatch, capsys):
    from podstage import cli
    monkeypatch.setattr(service.runtime, "lan_ips", lambda: ["192.0.2.10"])
    assert cli.main(["web", "enable"]) == 0
    assert "http://192.0.2.10:47800" in capsys.readouterr().out
    assert cli.main(["web", "status"]) == 0
    out = capsys.readouterr().out
    assert "Web service: on" in out and "running" in out
    assert "http://192.0.2.10:47800" in out
    assert cli.main(["web", "disable"]) == 0
    assert not service.UNIT_FILE.exists()
    assert cli.main(["web", "status"]) == 0
    assert "Web service: off" in capsys.readouterr().out


def test_cli_enable_failure_exits_1(appimage, web_service_calls, capsys):
    from podstage import cli
    web_service_calls.reply = lambda argv: (1, "Failed to connect to bus")
    assert cli.main(["web", "enable"]) == 1
    assert "Failed to connect to bus" in capsys.readouterr().err


def test_cli_setup_names_an_undecided_service(appimage, web_service_calls, monkeypatch,
                                              capsys):
    import argparse

    from podstage import cli
    from podstage.core import udev
    config.CONFIG_FILE.write_text('[[sessions]]\nname = "deck"\n')
    monkeypatch.setattr(cli.doctor, "run_all", lambda: [_ok_check()])
    monkeypatch.setattr(udev, "stage", lambda: {"static": "a", "owner": "b", "modules": "c"})
    assert cli.cmd_setup(argparse.Namespace(applied=False)) == 0
    assert ("Web service not decided: podstage web enable | podstage web disable"
            in capsys.readouterr().out)
    assert not service.UNIT_FILE.exists() and web_service_calls.calls == []
    assert config.AppConfig.load(config.CONFIG_FILE).web.enabled is None


def test_cli_setup_creates_the_unit_for_a_new_install(appimage, monkeypatch, capsys):
    import argparse

    from podstage import cli
    from podstage.core import udev
    monkeypatch.setattr(cli.doctor, "run_all", lambda: [_ok_check()])
    monkeypatch.setattr(udev, "stage", lambda: {"static": "a", "owner": "b", "modules": "c"})
    assert cli.cmd_setup(argparse.Namespace(applied=False)) == 0
    assert "Web service enabled" in capsys.readouterr().out
    assert service.UNIT_FILE.exists()


# -- a restart waits for actions in flight ---------------------------------------

def _hold_session(monkeypatch):
    from podstage.core import locks
    monkeypatch.setattr(locks, "session_busy", lambda: True)


RESTART = ["systemctl", "--user", "restart", service.UNIT_NAME]


def test_ensure_default_defers_a_stale_restart_while_the_session_is_busy(
        image_file, web_service_calls, monkeypatch):
    """A Deck start, stop or login holds the session lock: the restart would
    kill its web process. The next call after the lock is free restarts."""
    assert service.ensure_default() == "enabled"
    _rebuild(image_file)
    web_service_calls.calls.clear()
    with monkeypatch.context() as m:
        _hold_session(m)
        assert service.ensure_default() == "ok"
    assert RESTART not in web_service_calls.calls
    assert service.ensure_default() == "updated"
    assert web_service_calls.calls[-1] == RESTART


def test_ensure_default_defers_a_stale_restart_while_a_web_job_runs(
        image_file, web_service_calls):
    import threading

    from podstage.core import jobs
    assert service.ensure_default() == "enabled"
    _rebuild(image_file)
    web_service_calls.calls.clear()
    release, held = threading.Event(), threading.Event()
    runner = jobs.JobRunner()
    job = runner.submit("maintenance", "move", lambda ctx: held.set() or release.wait(5))
    assert held.wait(5)
    assert service.ensure_default() == "ok"
    assert RESTART not in web_service_calls.calls
    release.set()
    runner.wait(job.id, 5)
    assert service.ensure_default() == "updated"
    assert web_service_calls.calls[-1] == RESTART


def test_enable_defers_the_restart_and_leaves_it_to_the_next_call(
        image_file, web_service_calls, monkeypatch):
    service.enable()
    _rebuild(image_file)
    web_service_calls.calls.clear()
    with monkeypatch.context() as m:
        _hold_session(m)
        service.enable()
    assert RESTART not in web_service_calls.calls
    assert not service.SERVED_FILE.exists()
    service.enable()
    assert web_service_calls.calls[-1] == RESTART
