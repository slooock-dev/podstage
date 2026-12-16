"""Manage routes: sandbox delete, overlay, sizes, the Steam library, the
wide sandbox PATCH and the Setup page's routes (web.routes_manage,
web.routes_play)."""

import socket
import threading
from pathlib import Path

import pytest

from podstage import config
from podstage.core import (
    doctor,
    elevate,
    provisioner,
    runtime,
    sandbox,
    teardown,
    udev,
    update,
)
from podstage.core.actions import games, play, sandboxes, setup
from podstage.web import service

JOB_WAIT_S = 5


@pytest.fixture(autouse=True)
def _stopped(monkeypatch, tmp_path):
    """No session runs (the guard asks podman otherwise); overlay storage
    under ``tmp_path``."""
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(False))
    monkeypatch.setattr(config, "DATA_DIR", tmp_path / "data")
    monkeypatch.setattr(sandbox, "_unshare_rm", lambda path: None)


def _running(monkeypatch, client_name):
    monkeypatch.setattr(runtime, "status",
                        lambda: runtime.RuntimeStatus(True, client=client_name))


def _finished(client, job_id):
    return client.app.jobs.wait(job_id, JOB_WAIT_S).to_dict()


def _profiles() -> list[str]:
    return [s.name for s in config.AppConfig.load(config.CONFIG_FILE).sessions]


# -- delete --------------------------------------------------------------------

def test_delete_is_a_maintenance_job(client, tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    home = tmp_path / "homes" / "deck"
    home.mkdir(parents=True)
    st, _, body = client.delete("/api/v1/sandboxes/deck")
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"], job["kind"], job["sandbox"]) == (
        "done", "maintenance", "delete", "deck")
    assert job["result"]["data_deleted"] is False
    assert _profiles() == [] and home.is_dir()


def test_delete_with_data(client, tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    home = tmp_path / "homes" / "deck"
    home.mkdir(parents=True)
    st, _, body = client.delete("/api/v1/sandboxes/deck", {"delete_data": True})
    assert st == 202 and _finished(client, body["job"])["result"]["data_deleted"] is True
    assert not home.exists()


def test_delete_from_the_web_never_runs_a_root_step(client, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    seen = []
    monkeypatch.setattr(sandboxes, "delete_sandbox",
                        lambda name, delete_data=False, cfg=None, *, root_ok=True:
                        seen.append((name, delete_data, root_ok)) or {})
    _, _, body = client.delete("/api/v1/sandboxes/deck", {"delete_data": True})
    _finished(client, body["job"])
    assert seen == [("deck", True, False)]


def test_delete_of_the_running_sandbox_is_409_before_any_job(client, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _running(monkeypatch, "deck")
    st, _, body = client.delete("/api/v1/sandboxes/deck")
    assert st == 409 and body["error"]["code"] == "session_running"
    assert client.app.jobs.active() == [] and _profiles() == ["deck"]


def test_delete_with_data_of_an_absolute_home_is_422_before_any_job(client, tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    config.update(lambda c: setattr(c.get("deck"), "home", str(tmp_path / "elsewhere")))
    st, _, body = client.delete("/api/v1/sandboxes/deck", {"delete_data": True})
    assert st == 422 and "delete_data" in body["error"]["fields"]
    assert client.app.jobs.active() == [] and _profiles() == ["deck"]


def test_delete_refusals(client):
    assert client.delete("/api/v1/sandboxes/tv")[0] == 404
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.delete("/api/v1/sandboxes/deck", {"delete_data": "yes"})
    assert st == 422 and "delete_data" in body["error"]["fields"]


def test_delete_while_the_maintenance_lane_is_busy(client):
    sandboxes.save_sandbox({"name": "deck"})
    gate = threading.Event()
    client.app.jobs.submit("maintenance", "build", lambda _ctx: gate.wait(JOB_WAIT_S))
    try:
        st, _, body = client.delete("/api/v1/sandboxes/deck")
        assert st == 409 and body["error"]["code"] == "busy"
    finally:
        gate.set()


# -- clear overlay -------------------------------------------------------------

def test_clear_overlay_is_a_maintenance_job(client, tmp_path, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    cleared = []
    monkeypatch.setattr(sandbox, "clear_overlays", cleared.append)
    st, _, body = client.post("/api/v1/sandboxes/deck/clear-overlay")
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"], job["kind"]) == ("done", "maintenance", "clear_overlay")
    assert cleared == [tmp_path / "homes" / "deck"]


def test_clear_overlay_of_the_running_sandbox_is_409(client, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _running(monkeypatch, None)
    st, _, body = client.post("/api/v1/sandboxes/deck/clear-overlay")
    assert st == 409 and body["error"]["code"] == "session_running"
    assert client.app.jobs.active() == []


# -- sizes ---------------------------------------------------------------------

def test_sizes_run_as_a_job(client, tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    home = tmp_path / "homes" / "deck"
    home.mkdir(parents=True)
    (home / "a").write_text("x" * 4096)
    st, _, body = client.get("/api/v1/sandboxes/deck/sizes")
    assert st == 202
    job = _finished(client, body["job"])
    assert job["state"] == "done" and job["kind"] == "sizes"
    assert set(job["result"]) == {"home", "overlay"} and job["result"]["home"] > 0
    assert client.get("/api/v1/sandboxes/tv/sizes")[0] == 404


# -- PATCH ---------------------------------------------------------------------

def test_patch_with_an_editor_field_goes_through_save_sandbox(client):
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.patch("/api/v1/sandboxes/deck", {"extra_mounts": ["relative"]})
    assert st == 422 and set(body["error"]["fields"]) == {"extra_mounts"}
    st, _, body = client.patch("/api/v1/sandboxes/deck",
                               {"extra_mounts": ["/opt/games"], "library_rw": True,
                                "moonshine_keyboard_layout": "de"})
    assert st == 200 and body["extra_mounts"] == ["/opt/games"] and body["library_rw"] is True


def test_patch_renames(client):
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.patch("/api/v1/sandboxes/deck", {"name": "sofa"})
    assert st == 200 and body["name"] == "sofa" and body["home"] == "deck"
    assert _profiles() == ["sofa"]


def test_patch_rename_of_the_running_sandbox_is_422(client, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _running(monkeypatch, "deck")
    st, _, body = client.patch("/api/v1/sandboxes/deck", {"name": "sofa"})
    assert st == 422 and "name" in body["error"]["fields"]


def test_patch_with_only_patchable_fields_stays_on_update_sandbox(client, monkeypatch):
    seen = []
    monkeypatch.setattr(sandboxes, "save_sandbox", lambda *a, **kw: seen.append("save") or {})
    monkeypatch.setattr(play, "update_sandbox",
                        lambda name, patch, cfg=None: seen.append("update") or {})
    client.patch("/api/v1/sandboxes/deck", {"stream_name": "Deck", "backend": "moonshine"})
    client.patch("/api/v1/sandboxes/deck", {"stream_name": "Deck", "resolution": "4k60"})
    assert seen == ["update", "save"]


# -- Steam library ---------------------------------------------------------------

def test_steam_library(client, monkeypatch):
    monkeypatch.setattr(provisioner, "installed_games", lambda: [(570, "Dota 2")])
    st, _, body = client.get("/api/v1/steam/library")
    assert st == 200 and body == [{"appid": 570, "name": "Dota 2"}]


def test_manage_routes_need_a_token(srv):
    for method, path in (("DELETE", "/api/v1/sandboxes/deck"),
                         ("GET", "/api/v1/sandboxes/deck/sizes"),
                         ("POST", "/api/v1/sandboxes/deck/clear-overlay"),
                         ("GET", "/api/v1/steam/library")):
        assert srv.call(method, path, {} if method != "GET" else None)[0] == 401


# -- setup -----------------------------------------------------------------------

CDI_FIX = "sudo nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml"


@pytest.fixture
def no_root(monkeypatch):
    """Any root step or shell fix fails the test."""
    def refuse(*_a, **_kw):
        raise AssertionError("must not run")
    monkeypatch.setattr(elevate, "run_root", refuse)
    monkeypatch.setattr(setup, "_shell", refuse)


def _checks(monkeypatch, *results):
    monkeypatch.setattr(doctor, "run_all", lambda: list(results))


def test_doctor_is_a_checks_job(client, monkeypatch):
    _checks(monkeypatch, doctor.CheckResult("cdi", doctor.Status.WARN, "missing", fix=CDI_FIX))
    st, _, body = client.get("/api/v1/doctor")
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"], job["kind"]) == ("done", "checks", "doctor")
    assert job["result"][0]["checks"][0]["root"] is True


def test_root_fix_answers_its_commands(client, monkeypatch, no_root):
    _checks(monkeypatch, doctor.CheckResult("cdi", doctor.Status.WARN, "missing", fix=CDI_FIX))
    st, _, body = client.post("/api/v1/doctor/fix", {"check": "cdi"})
    assert st == 200 and body == {"commands": [CDI_FIX], "needs_root": True}
    assert client.app.jobs.active() == []


def test_user_fix_is_a_job(client, monkeypatch):
    _checks(monkeypatch, doctor.CheckResult("web linger", doctor.Status.WARN, "off",
                                            fix="loginctl enable-linger"))
    ran = []
    monkeypatch.setattr(setup, "_shell", lambda line: ran.append(line) or (0, ""))
    st, _, body = client.post("/api/v1/doctor/fix", {"check": "web linger"})
    assert st == 202 and _finished(client, body["job"])["state"] == "done"
    assert ran == ["loginctl enable-linger"]
    assert client.post("/api/v1/doctor/fix", {})[0] == 422


def test_fix_all_runs_the_user_fixes_and_lists_the_root_ones(client, monkeypatch, no_root):
    _checks(monkeypatch,
            doctor.CheckResult("cdi", doctor.Status.WARN, "missing", fix=CDI_FIX),
            doctor.CheckResult("web linger", doctor.Status.WARN, "off",
                               fix="loginctl enable-linger"),
            doctor.CheckResult("web unit", doctor.Status.WARN, "no unit",
                               fix=doctor.WEB_ENABLE_FIX),
            doctor.CheckResult("bad", doctor.Status.FAIL, "x", fix="false"))
    monkeypatch.setattr(service, "enable", lambda *a, **kw: pytest.fail("enable"))
    ran = []
    monkeypatch.setattr(setup, "_shell", lambda line: ran.append(line) or (
        (0, "") if line != "false" else (1, "broken")))
    st, _, body = client.post("/api/v1/doctor/fix-all")
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"], job["kind"]) == ("done", "maintenance", "fix_all")
    assert ran == ["loginctl enable-linger", "false"]
    assert job["result"] == {
        "done": ["web linger"], "failed": {"bad": "broken"},
        "skipped": {"web unit": "run it on the host"},
        "root": [{"checks": ["cdi"], "commands": [CDI_FIX]}]}


def test_fix_all_while_the_maintenance_lane_is_busy(client, monkeypatch, no_root):
    _checks(monkeypatch)
    gate = threading.Event()
    client.app.jobs.submit("maintenance", "build", lambda _ctx: gate.wait(JOB_WAIT_S))
    try:
        st, _, body = client.post("/api/v1/doctor/fix-all")
        assert st == 409 and body["error"]["code"] == "busy"
    finally:
        gate.set()


def test_mark_applied(client):
    assert client.post("/api/v1/doctor/applied", {"check": "mdns firewall"})[0] == 200
    assert doctor._ufw_fix_state()["mdns firewall"] is True
    assert client.post("/api/v1/doctor/applied", {"check": "cdi"})[0] == 422


def test_image_build_job_carries_the_progress(client, monkeypatch):
    steps = [runtime.BuildStep("img", 1, 4, "FROM base", True, 0.1),
             runtime.BuildStep("img", 3, 4, "RUN make", False, 0.6)]
    seen = []

    def build(**kw):
        for step in steps:
            kw["on_progress"](step)
            seen.append(dict(client.app.jobs.active()[0].progress))
        return "img built"

    monkeypatch.setattr(runtime, "build_image", build)
    st, _, body = client.post("/api/v1/image/build", {"backend": "moonshine"})
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["kind"], job["result"]) == ("done", "build", "img built")
    assert [s["index"] for s in seen] == [1, 3] and job["progress"]["text"] == "RUN make"
    assert client.post("/api/v1/image/build", {"backend": "nope"})[0] == 422


def test_prune_while_a_session_runs_is_409(client, monkeypatch):
    _running(monkeypatch, "deck")
    st, _, body = client.post("/api/v1/image/prune")
    assert st == 409 and body["error"]["code"] == "session_running"
    assert client.app.jobs.active() == []


def test_update_is_checked_only_on_its_route(client, monkeypatch):
    calls = []
    info = update.UpdateInfo("0.8.0", "0.8.0", False, update.RELEASES_URL, False)
    monkeypatch.setattr(update, "check_latest", lambda: calls.append(1) or info)
    _checks(monkeypatch)
    for path in ("/api/v1/state", "/api/v1/doctor", "/api/v1/settings", "/api/v1/web/status"):
        st, _, body = client.get(path)
        if st == 202:
            _finished(client, body["job"])
    assert calls == []
    st, _, body = client.post("/api/v1/update")
    assert st == 200 and body["is_newer"] is False and calls == [1]
    client.post("/api/v1/update")
    assert calls == [1, 1]
    assert client.get("/api/v1/update")[0] == 405   # never on a GET


def test_settings_round_trip(client):
    st, _, body = client.get("/api/v1/settings")
    assert st == 200 and body["web"]["port"] == config.WEB_PORT
    st, _, body = client.patch("/api/v1/settings", {"perf_metrics": False,
                                                    "web": {"port": 47801}})
    assert st == 200 and body["perf_metrics"] is False and body["restart"] == ["web.port"]
    assert config.AppConfig.load(config.CONFIG_FILE).web.port == 47801
    st, _, body = client.patch("/api/v1/settings", {"guide_hold_ms": -1})
    assert st == 422 and set(body["error"]["fields"]) == {"guide_hold_ms"}


def test_web_service_is_not_switched_from_the_web(client, monkeypatch):
    monkeypatch.setattr(service, "disable", lambda: pytest.fail("disabled"))
    st, _, body = client.patch("/api/v1/settings", {"web": {"enabled": False}})
    assert st == 422 and set(body["error"]["fields"]) == {"web.enabled"}


def test_home_root_while_a_session_job_runs_is_409(client, tmp_path):
    gate = threading.Event()
    client.app.jobs.submit("session", "start", lambda _ctx: gate.wait(JOB_WAIT_S))
    try:
        st, _, body = client.post("/api/v1/settings/home-root",
                                  {"path": str(tmp_path / "elsewhere")})
        assert st == 409 and body["error"]["code"] == "session_running"
    finally:
        gate.set()
    assert not (tmp_path / "elsewhere").exists()


def test_home_root_moves_as_a_job(client, tmp_path):
    (tmp_path / "homes" / "deck").mkdir(parents=True)
    st, _, body = client.post("/api/v1/settings/home-root", {"path": str(tmp_path / "big")})
    assert st == 202
    job = _finished(client, body["job"])
    assert job["state"] == "done" and job["result"] == str(tmp_path / "big")
    assert (tmp_path / "big" / "deck").is_dir()


@pytest.fixture
def uninstall_stub(monkeypatch):
    udev_art = teardown.Artifact("udev", "udev rules", True, "rules", root=True)
    monkeypatch.setattr(teardown, "inventory", lambda: [
        udev_art, teardown.Artifact("ports", "ports", False, root=True),
        teardown.Artifact("mdns", "mdns", False, root=True, shared=True),
        teardown.Artifact("cdi", "cdi", False, root=True, shared=True)])
    monkeypatch.setattr(teardown, "_firewall_kind", lambda: None)
    monkeypatch.setattr(teardown, "leftovers", lambda include_shared=False: [udev_art])
    removed = []
    monkeypatch.setattr(teardown, "remove_user_artifacts",
                        lambda keep_sandboxes=False, *, root_ok=True:
                        removed.append(root_ok) or [("image", "removed")])
    return removed


@pytest.fixture
def launcher(monkeypatch):
    monkeypatch.setattr(service, "launcher_argv",
                        lambda command="serve": ["/opt/podstage.AppImage", command])


def _systemd_runs(rec) -> list[list[str]]:
    return [c for c in rec.calls if c[0] == "systemd-run"]


def test_uninstall_answer_carries_the_commands_before_any_removal(
        client, uninstall_stub, web_service_calls, launcher, no_root):
    st, _, body = client.get("/api/v1/uninstall")
    assert st == 200 and body[0]["key"] == "udev"
    st, _, body = client.post("/api/v1/uninstall", {"sandboxes": True, "shared": True})
    assert st == 200 and body["needs_root"] is True
    assert body["commands"][0].startswith("rm -f ") and body["unit"] == "podstage-uninstall"
    # Nothing removed in this process; the unit starts after the answer.
    assert uninstall_stub == [] and client.app.jobs.active() == []
    (run,) = _systemd_runs(web_service_calls)
    assert run[:2] == ["systemd-run", "--user"] and "--on-active=5" in run
    assert run[run.index("--") + 1:] == ["/opt/podstage.AppImage", "uninstall", "--yes",
                                         "--all"]


def test_uninstall_keeps_sandboxes_unless_asked(client, uninstall_stub, web_service_calls,
                                                launcher):
    st, _, _ = client.post("/api/v1/uninstall", {})
    assert st == 200
    (run,) = _systemd_runs(web_service_calls)
    assert run[run.index("--") + 1:] == ["/opt/podstage.AppImage", "uninstall", "--yes",
                                         "--keep-sandboxes"]
    assert client.post("/api/v1/uninstall", {"sandboxes": "yes"})[0] == 422


def test_second_uninstall_is_already_scheduled(client, uninstall_stub, web_service_calls,
                                               launcher):
    assert client.post("/api/v1/uninstall", {})[0] == 200
    st, _, body = client.post("/api/v1/uninstall", {"sandboxes": True})
    assert st == 409 and body["error"]["code"] == "uninstall_scheduled"
    assert len(_systemd_runs(web_service_calls)) == 1


def test_uninstall_with_a_failing_systemd_run(client, uninstall_stub, web_service_calls,
                                              launcher):
    web_service_calls.reply = lambda argv: (
        (1, "Failed to connect to bus") if argv[0] == "systemd-run" else (0, ""))
    st, _, body = client.post("/api/v1/uninstall", {"sandboxes": True})
    assert st == 500 and body["error"]["code"] == "handoff_failed"
    assert "Failed to connect to bus" in body["error"]["detail"]
    assert uninstall_stub == [] and client.app.uninstall_scheduled is False


def test_uninstall_while_a_maintenance_job_runs_is_409(client, uninstall_stub,
                                                      web_service_calls, launcher):
    gate = threading.Event()
    client.app.jobs.submit("maintenance", "build", lambda _ctx: gate.wait(JOB_WAIT_S))
    try:
        st, _, body = client.post("/api/v1/uninstall", {})
        assert st == 409 and body["error"]["code"] == "busy"
    finally:
        gate.set()
    assert _systemd_runs(web_service_calls) == []


def test_setup_plan_never_touches_the_web_unit(client, monkeypatch):
    monkeypatch.setattr(service, "ensure_default", lambda: pytest.fail("ensure_default"))
    monkeypatch.setattr(service, "enable", lambda *a, **kw: pytest.fail("enable"))
    monkeypatch.setattr(udev, "stage", dict)
    _checks(monkeypatch)
    st, _, body = client.get("/api/v1/setup/plan")
    assert st == 202
    job = _finished(client, body["job"])
    assert job["state"] == "done" and job["result"]["web"] is None


def test_web_enable_fix_is_refused(client, monkeypatch, no_root):
    monkeypatch.setattr(service, "enable", lambda *a, **kw: pytest.fail("enable"))
    _checks(monkeypatch, doctor.CheckResult("web unit", doctor.Status.WARN, "no unit",
                                            fix=doctor.WEB_ENABLE_FIX))
    st, _, body = client.post("/api/v1/doctor/fix", {"check": "web unit"})
    assert st == 409 and body["error"]["code"] == "own_unit"
    assert client.app.jobs.active() == []


def test_desktop_entries_fix_is_refused(client, monkeypatch, no_root):
    from podstage.core import desktop
    monkeypatch.setattr(desktop, "refresh_entries",
                        lambda: pytest.fail("refresh"))
    _checks(monkeypatch, doctor.CheckResult("desktop entries", doctor.Status.WARN, "gone",
                                            fix=doctor.DESKTOP_ENTRIES_FIX))
    st, _, body = client.post("/api/v1/doctor/fix", {"check": "desktop entries"})
    assert st == 409 and body["error"]["code"] == "own_unit"
    assert client.app.jobs.active() == []


def test_show_commands_never_starts_a_fix(client, monkeypatch, no_root):
    _checks(monkeypatch, doctor.CheckResult("web linger", doctor.Status.WARN, "off",
                                            fix="loginctl enable-linger"))
    st, _, body = client.post("/api/v1/doctor/fix", {"check": "web linger", "show": True})
    assert st == 200 and body == {"commands": [], "needs_root": False,
                                  "fix": "loginctl enable-linger"}
    assert client.app.jobs.active() == []
    assert client.post("/api/v1/doctor/fix", {"check": "web linger", "show": 1})[0] == 422


def test_web_status(client, monkeypatch, _tmp_x11_sockets):
    _tmp_x11_sockets.mkdir(exist_ok=True)
    (_tmp_x11_sockets / "X0").touch()
    monkeypatch.setenv("DISPLAY", ":0")
    st, _, body = client.get("/api/v1/web/status")
    assert st == 200 and {"enabled", "unit", "active", "bind", "port", "url"} <= set(body)
    assert body["display"] is True
    monkeypatch.delenv("DISPLAY")
    assert client.get("/api/v1/web/status")[2]["display"] is False


# -- visible host login ------------------------------------------------------------

@pytest.fixture
def spawned(monkeypatch, _tmp_x11_sockets) -> list:
    """The host-login Steam is recorded, never started: ``(argv, env)``.
    Display :0 has its socket; ``DISPLAY`` is unset until a test sets it.
    No seat rule is installed: the host login does not read it."""
    from podstage.web import routes_manage
    calls: list = []
    monkeypatch.setattr(routes_manage, "_spawn_steam",
                        lambda launch: calls.append((launch["argv"], launch["env"])) or 0)
    _tmp_x11_sockets.mkdir(exist_ok=True)
    (_tmp_x11_sockets / "X0").touch()
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    monkeypatch.delenv("DISPLAY", raising=False)
    return calls


def test_host_login_needs_a_display(client, spawned):
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login")
    assert (st, body["error"]["code"]) == (409, "no_display")
    assert client.app.jobs.active() == [] and spawned == []


def test_host_login_is_a_session_job(client, spawned, monkeypatch, tmp_path):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setenv("DISPLAY", ":0")
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login")
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"], job["kind"], job["sandbox"]) == (
        "done", "session", "host_login", "deck")
    [(argv, env)] = spawned
    assert argv == ["steam"] and env["HOME"] == str(tmp_path / "homes" / "deck")


def test_host_login_asks_before_closing_desktop_steam(client, spawned, monkeypatch):
    from podstage.core.session import Session
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setenv("DISPLAY", ":0")
    closed = []
    monkeypatch.setattr(Session, "_host_steam_running", lambda self: not closed)
    monkeypatch.setattr(Session, "close_desktop_steam",
                        lambda self, timeout=20: closed.append(1) or True)
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login")
    assert (st, body["error"]["code"]) == (409, "blocked")
    assert [(b["code"], b["overridable"]) for b in body["error"]["blockers"]] == [
        ("desktop_steam", True)]
    assert closed == [] and spawned == []
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login",
                              {"confirm_desktop_steam": True})
    assert st == 202 and _finished(client, body["job"])["state"] == "done"
    assert closed == [1] and len(spawned) == 1


def test_host_login_accepts_always_close(client, spawned, monkeypatch):
    seen = []
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setenv("DISPLAY", ":0")
    monkeypatch.setattr(sandboxes, "host_login_check",
                        lambda name, **kw: seen.append(kw) or [])
    monkeypatch.setattr(sandboxes, "host_login_prepare",
                        lambda name, **kw: seen.append(kw) or {"argv": ["steam"], "env": {}})
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login",
                              {"always_close_desktop_steam": True})
    assert st == 202 and _finished(client, body["job"])["state"] == "done"
    assert [kw.get("always_close_desktop_steam") for kw in seen] == [True, True]
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login",
                              {"always_close_desktop_steam": "yes"})
    assert st == 422


def test_host_login_holds_the_session_lane_while_steam_runs(client, spawned, monkeypatch):
    from podstage.core.session import Session
    from podstage.web import routes_manage
    sandboxes.save_sandbox({"name": "deck"})
    sandboxes.save_sandbox({"name": "tv"})
    monkeypatch.setenv("DISPLAY", ":0")
    running, release = threading.Event(), threading.Event()
    steam_open = []

    def blocking(launch):
        steam_open.append(1)
        running.set()
        release.wait(JOB_WAIT_S)
        steam_open.clear()
        return 0

    monkeypatch.setattr(routes_manage, "_spawn_steam", blocking)
    monkeypatch.setattr(Session, "sandbox_steam_running",
                        lambda self: bool(steam_open) and self.cfg.name == "deck")
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login")
    assert st == 202 and running.wait(JOB_WAIT_S)
    try:
        for path, data in (("/api/v1/sandboxes/tv/host-login", {}),
                           ("/api/v1/session/start", {"sandbox": "tv"})):
            st, _, refused = client.post(path, data)
            assert (st, refused["error"]["code"], refused["error"]["job"]) == (
                409, "busy", body["job"]), path
        for method, path in (("delete", "/api/v1/sandboxes/deck"),
                             ("post", "/api/v1/sandboxes/deck/clear-overlay")):
            st, _, refused = getattr(client, method)(path)
            assert (st, refused["error"]["code"]) == (409, "sandbox_steam_open"), path
    finally:
        release.set()
    assert _finished(client, body["job"])["state"] == "done"
    assert client.app.jobs.active() == []


def test_host_login_refusals(client, spawned, monkeypatch):
    monkeypatch.setenv("DISPLAY", ":0")
    assert client.post("/api/v1/sandboxes/tv/host-login")[0] == 404
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login",
                              {"confirm_desktop_steam": "yes"})
    assert (st, body["error"]["code"]) == (422, "invalid")
    _running(monkeypatch, "tv")
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login")
    assert (st, body["error"]["code"]) == (409, "session_running")
    assert spawned == []


def test_setup_routes_need_a_token(srv):
    for method, path in (("GET", "/api/v1/doctor"), ("POST", "/api/v1/doctor/fix"),
                         ("POST", "/api/v1/doctor/fix-all"),
                         ("PATCH", "/api/v1/settings"), ("POST", "/api/v1/uninstall"),
                         ("POST", "/api/v1/image/build"), ("POST", "/api/v1/update")):
        assert srv.call(method, path, {} if method != "GET" else None)[0] == 401


# -- games ---------------------------------------------------------------------

@pytest.fixture
def home(tmp_path, monkeypatch):
    h = tmp_path / "home"
    h.mkdir()
    monkeypatch.setattr(Path, "home", lambda: h)
    return h


def _game(client, **kw):
    data = {"name": "Example Game", "target": "/opt/games/example/game.exe", **kw}
    return client.post("/api/v1/sandboxes/deck/games", data)


def test_game_add_patch_and_confirm(client, home):
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = _game(client)
    assert st == 201 and body["game"]["id"] == "example-game"
    st, _, body = client.get("/api/v1/sandboxes/deck/games")
    assert st == 200 and [g["id"] for g in body] == ["example-game"]
    st, _, body = client.patch("/api/v1/sandboxes/deck/games/example-game", {"name": "Renamed"})
    assert st == 409 and body["error"]["code"] == "confirm_needed"
    assert body["error"]["confirm"] == ["new_shortcut_id"]
    st, _, body = client.patch("/api/v1/sandboxes/deck/games/example-game",
                               {"name": "Renamed", "confirm": ["new_shortcut_id"]})
    assert st == 200 and body["game"]["name"] == "Renamed"
    st, _, body = client.patch("/api/v1/sandboxes/deck/games/example-game", {"target": ""})
    assert st == 422 and "target" in body["error"]["fields"]


def test_game_name_with_markup_is_stored_verbatim(client, home):
    sandboxes.save_sandbox({"name": "deck"})
    _game(client)
    name = "<script>alert(1)</script>"
    st, _, body = client.patch("/api/v1/sandboxes/deck/games/example-game",
                               {"name": name, "confirm": ["new_shortcut_id"]})
    assert st == 200 and body["game"]["name"] == name
    assert config.AppConfig.load(config.CONFIG_FILE).get("deck").games[0].name == name


def test_game_delete_and_copy(client, home):
    sandboxes.save_sandbox({"name": "deck"})
    sandboxes.save_sandbox({"name": "tv"})
    _game(client)
    st, _, body = client.post("/api/v1/sandboxes/deck/games/copy",
                              {"ids": ["example-game"], "to": "tv"})
    assert st == 200 and body["copied"] == [{"id": "example-game", "as": "example-game"}]
    st, _, _ = client.delete("/api/v1/sandboxes/deck/games/example-game")
    assert st == 200
    assert client.delete("/api/v1/sandboxes/deck/games/example-game")[0] == 404


def test_game_art_route_serves_only_the_referenced_file(client, home, png):
    sandboxes.save_sandbox({"name": "deck"})
    cover = home / "cover.png"
    cover.write_bytes(png)
    _game(client, art={"grid": str(cover)})
    st, headers, body = client.get("/api/v1/sandboxes/deck/games/example-game/art/grid")
    assert st == 200 and headers["Content-Type"] == "image/png" and body == png
    st, _, _ = client.get("/api/v1/sandboxes/deck/games/example-game/art/hero")
    assert st == 404
    # a renamed non-image is refused when read
    cover.write_bytes(b"not a picture")
    assert client.get("/api/v1/sandboxes/deck/games/example-game/art/grid")[0] == 404


ART_URL = "/api/v1/sandboxes/deck/games/example-game/art/grid"


def _upload(client, data: bytes, ctype: str = "image/png"):
    return client.call("POST", ART_URL, raw=data,
                       headers=client._auth({"Content-Type": ctype}))


def _raw_head(client, head: bytes) -> bytes:
    """Send request line and headers only; the status line of the answer."""
    s = socket.create_connection(("127.0.0.1", client.port))
    try:
        s.sendall(head)
        s.settimeout(5)
        return s.recv(64)
    finally:
        s.close()


def test_game_art_upload_takes_the_raw_picture(client, home, png):
    sandboxes.save_sandbox({"name": "deck"})
    _game(client)
    st, _, body = _upload(client, png)
    staged = config.ART_DIR / "deck/staged/example-game-grid.png"
    assert st == 200 and body["path"] == str(staged) and staged.read_bytes() == png
    # The magic bytes decide: a PNG sent as image/jpeg is stored as a PNG.
    assert _upload(client, png, "image/jpeg")[2]["path"] == str(staged)
    st, _, body = _upload(client, b"GIF89a-not-allowed")
    assert st == 422 and "data" in body["error"]["fields"]
    assert _upload(client, png, "application/json")[0] == 415
    assert _upload(client, png, "image/gif")[0] == 415
    # Bigger than the JSON cap: the upload route has its own.
    big = png + b"\0" * (1 << 20)
    assert _upload(client, big)[0] == 200


def test_game_art_upload_checks_the_length_first(client, home):
    sandboxes.save_sandbox({"name": "deck"})
    _game(client)
    auth = f"Authorization: Bearer {client.token}\r\n".encode()
    head = (b"POST " + ART_URL.encode() + b" HTTP/1.1\r\nHost: 127.0.0.1\r\n" + auth
            + b"Content-Type: image/png\r\n")
    assert _raw_head(client, head + b"\r\n").startswith(b"HTTP/1.1 411 ")
    over = str(games.ART_UPLOAD_MAX + 1).encode()
    assert _raw_head(client, head + b"Content-Length: " + over + b"\r\n\r\n").startswith(
        b"HTTP/1.1 413 ")
    # Every other route keeps the 1 MiB JSON cap.
    patch = (b"PATCH /api/v1/sandboxes/deck/games/example-game HTTP/1.1\r\n"
             b"Host: 127.0.0.1\r\n" + auth + b"Content-Type: application/json\r\n"
             b"Content-Length: 1048577\r\n\r\n")
    assert _raw_head(client, patch).startswith(b"HTTP/1.1 413 ")


def test_fs_route(client, home):
    (home / "Games").mkdir()
    st, _, body = client.get("/api/v1/fs")
    assert st == 200 and body["entries"] == [{"name": str(home), "dir": True}]
    st, _, body = client.get(f"/api/v1/fs?path={home}&kind=dir")
    assert st == 200 and body["entries"] == [{"name": "Games", "dir": True}]
    st, _, body = client.get("/api/v1/fs?path=/etc")
    assert st == 403 and body["error"]["code"] == "forbidden"


def test_games_scan_is_a_checks_job(client, home):
    sandboxes.save_sandbox({"name": "deck"})
    exe = home / "Games/Example/game.exe"
    exe.parent.mkdir(parents=True)
    exe.write_bytes(b"MZ")
    st, _, body = client.post("/api/v1/games/scan", {"dirs": [str(home / "Games")],
                                                     "sandbox": "deck"})
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"]) == ("done", "checks")
    assert [s["name"] for s in job["result"]] == ["Example"]
    st, _, body = client.post("/api/v1/games/scan", {"dirs": ["/etc"]})
    assert st == 403 and client.app.jobs.active() == []


def test_game_saves_routes(client, home, monkeypatch):
    from podstage.core.session import Session
    sandboxes.save_sandbox({"name": "deck"})
    _game(client)
    st, _, body = client.get("/api/v1/sandboxes/deck/games/example-game/saves")
    assert st == 200 and body["status"] == "new" and body["snapshots"] == []
    monkeypatch.setattr(Session, "save_command",
                        lambda self, gid, action, arg="": f"{gid} {action} {arg}")
    st, _, body = client.post("/api/v1/sandboxes/deck/games/example-game/saves",
                              {"action": "resolve", "arg": "host"})
    assert st == 200 and body == {"message": "example-game resolve host"}
    st, _, body = client.post("/api/v1/sandboxes/deck/games/example-game/save-candidates",
                              {"prefix": ""})
    assert st == 202 and _finished(client, body["job"])["result"] == []


def test_only_the_art_upload_relaxes_the_body_rules():
    from podstage.web import server
    relaxed = [(r.method, r.pattern, r.group, r.auth, r.action, r.body_types)
               for r in server.default_routes() if r.max_body or r.body_types]
    assert relaxed == [("POST", "/api/v1/sandboxes/{name}/games/{id}/art/{slot}", "manage",
                        True, "games.store_art", ("image/png", "image/jpeg"))]


# -- takeover, own copies, MO2 starts, staged art ------------------------------

APPID = 3000000001


def _desktop(monkeypatch, home: Path, tool: str = "GE-Proton-Example") -> None:
    """One desktop shortcut "Example Game" with its prefix, no host Steam read."""
    from podstage.core.hostshortcuts import HostShortcut, HostShortcuts
    exe = home / "Games/Example/game.exe"
    exe.parent.mkdir(parents=True)
    exe.write_bytes(b"MZ")
    data = home / f"compat/{APPID}"
    (data / "pfx").mkdir(parents=True)
    sh = HostShortcut(appid=APPID, name="Example Game", exe=exe, start_dir=exe.parent,
                      launch_options="", icon="", tool=tool, tool_ok=True, prefix=data)
    monkeypatch.setattr(games, "_desktop", lambda: HostShortcuts(items=[sh]))


def test_takeover_routes(client, home, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _desktop(monkeypatch, home, "proton_experimental")
    base = "/api/v1/sandboxes/deck/desktop-shortcuts"
    st, _, body = client.get(f"{base}?target=/opt/games/x.exe")
    assert st == 200 and [i["name"] for i in body["items"]] == ["Example Game"]
    assert body["items"][0]["needs_library_rw"] is True
    st, _, body = client.post(f"{base}/{APPID}/preview", {})
    assert st == 202
    job = _finished(client, body["job"])
    assert (job["state"], job["lane"]) == ("done", "checks")
    assert job["result"]["entry"]["desktop_appid"] == APPID
    st, _, body = client.post(f"{base}/{APPID}/takeover", {"name": "Example Game"})
    assert (st, body["error"]["code"], body["error"]["confirm"]) == (
        409, "confirm_needed", ["library_rw"])
    st, _, body = client.post(f"{base}/{APPID}/takeover", {"confirm": ["library_rw"]})
    assert st == 201 and body["game"]["desktop"] and body["library_rw"]
    st, _, body = client.post(f"{base}/{APPID}/takeover", {})
    assert (st, body["error"]["code"]) == (409, "takeover_refused")
    assert client.post(f"{base}/12/preview", {})[0] == 404
    assert client.post(f"{base}/abc/takeover", {})[0] == 422
    assert client.post(f"{base}/{APPID}/takeover", {"game": 5})[0] == 422
    assert client.post(f"{base}/{APPID}/preview", {"name": 5})[0] == 422


def test_own_add_route(client, home, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _desktop(monkeypatch, home)
    client.post(f"/api/v1/sandboxes/deck/desktop-shortcuts/{APPID}/takeover", {})
    ini = home / "Games/Example/settings.ini"
    url = "/api/v1/sandboxes/deck/games/own-add"
    st, _, body = client.post(url, {"id": "example-game", "game": {}, "path": str(ini)})
    assert st == 200 and body == {"line": "~/Games/Example/settings.ini", "host": str(ini)}
    st, _, body = client.post(url, {"id": "example-game", "game": {}, "path": "/etc/x.ini"})
    assert st == 422 and "path" in body["error"]["fields"]
    assert client.post(url, {"id": 5, "game": {}, "path": str(ini)})[0] == 422
    assert client.post(url, {"id": "nope", "game": {}, "path": str(ini)})[0] == 404


def test_own_file_routes(client, home, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    _desktop(monkeypatch, home)
    client.post(f"/api/v1/sandboxes/deck/desktop-shortcuts/{APPID}/takeover", {})
    ini = home / "Games/Example/settings.ini"
    ini.write_text("a=1")
    st, _, _ = client.patch("/api/v1/sandboxes/deck/games/example-game",
                            {"own_files": [str(ini)]})
    assert st == 200
    url = "/api/v1/sandboxes/deck/games/example-game/own-file"
    st, _, body = client.get(f"{url}?path={ini}")
    assert st == 200 and (body["text"], body["source"]) == ("a=1", "desktop")
    st, _, body = client.post(url, {"path": str(ini), "text": "a=2"})
    assert st == 200 and body["copied"] is not None and ini.read_text() == "a=1"
    assert client.get(f"{url}?path={ini}")[2]["text"] == "a=2"
    copy = config.own_copy_path("deck", "example-game", str(ini))
    copy.write_bytes(b"a=2\r\nb=3\r\n")
    body = client.get(f"{url}?path={ini}")[2]
    assert body["newline"] == "\r\n"
    st, _, _ = client.post(url, {"path": str(ini), "text": "a=2\nb=3\n", "newline": body["newline"]})
    assert st == 200 and copy.read_bytes() == b"a=2\r\nb=3\r\n"
    assert client.post(url, {"path": str(ini), "text": "a", "newline": 1})[0] == 422
    assert client.post(url, {"path": str(ini), "text": "\ud800"})[0] == 422
    ini.write_bytes(b"a" * (games.OWN_TEXT_MAX + 1))
    client.post("/api/v1/sandboxes/deck/games/example-game/own-reset", {"path": str(ini)})
    st, _, body = client.get(f"{url}?path={ini}")
    assert (st, body["error"]["code"]) == (413, "too_large")
    assert client.get(f"{url}?path=/etc/passwd")[0] == 404
    assert client.post(url, {"path": str(ini), "text": 5})[0] == 422


def test_mo2_route(client, home):
    sandboxes.save_sandbox({"name": "deck"})
    exe = home / "Games/ExampleList/ModOrganizer.exe"
    exe.parent.mkdir(parents=True)
    exe.write_bytes(b"MZ")
    (exe.parent / "ModOrganizer.ini").write_text(
        "[customExecutables]\nsize=1\n1\\title=Play Game\n1\\binary=C:\\\\game.exe\n")
    st, _, body = client.get(f"/api/v1/sandboxes/deck/mo2?target={exe}&args=")
    assert st == 200 and body == {"mo2": {"titles": ["Play Game"], "start": ""}}
    st, _, body = client.get("/api/v1/sandboxes/deck/mo2?target=/etc/ModOrganizer.exe")
    assert st == 403


def test_staged_art_discard_route(client, home, png):
    sandboxes.save_sandbox({"name": "deck"})
    _game(client)
    _upload(client, png)
    st, _, body = client.delete("/api/v1/sandboxes/deck/games/example-game/art")
    assert st == 200 and body == {"discarded": 1}
    assert not (config.ART_DIR / "deck/staged/example-game-grid.png").exists()


def test_host_login_without_display_names_only_x11(client, spawned):
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.post("/api/v1/sandboxes/deck/host-login")
    assert st == 409 and "WAYLAND" not in body["error"]["detail"]
    assert "DISPLAY" in body["error"]["detail"]
