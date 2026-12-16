"""Play routes over HTTP, jobs and the state sampler (web.routes_play, web.sampler)."""

import json
import threading
import time
from unittest.mock import ANY

import pytest

from podstage import config
from podstage.core import monitor, runtime
from podstage.core.actions import ActionError, Blocked, Blocker, play, sandboxes
from podstage.web import sampler

PNG_1PX = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
           b"\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\xf8\x0f"
           b"\x00\x00\x01\x01\x00\x05\x18\xd8N\x00\x00\x00\x00IEND\xaeB`\x82")


def _running(sandbox: str) -> monitor.Snapshot:
    return monitor.Snapshot(True, client_profile=sandbox, backend="sunshine")


# -- start, check, login, stop -------------------------------------------------

def test_start_returns_409_with_blockers_before_any_job(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [Blocker("desktop_steam", "x", True)])
    st, _, body = client.post("/api/v1/session/start", {"sandbox": "deck"})
    assert st == 409 and body["error"]["blockers"] == [{"code": "desktop_steam", "detail": "x", "overridable": True}]
    assert client.app.jobs.active() == []


def test_routes_always_ask_as_a_remote_caller(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: seen.append(req) or [])
    client.post("/api/v1/session/check", {"sandbox": "deck", "confirm_desktop_steam": True, "remote": False})
    assert seen[0].remote is True and seen[0].confirm_desktop_steam is True


def test_start_accepts_always_close(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: seen.append(req) or [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: {"running": True})
    st, _, body = client.post("/api/v1/session/start",
                              {"sandbox": "deck", "always_close_desktop_steam": True})
    assert st == 202 and client.app.jobs.wait(body["job"], 5).state == "done"
    assert seen[0].always_close_desktop_steam is True and seen[0].confirm_desktop_steam is False
    st, _, body = client.post("/api/v1/session/start",
                              {"sandbox": "deck", "always_close_desktop_steam": "yes"})
    assert st == 422


def test_leave_out_taken_over_is_an_answer(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: seen.append(req) or [])
    client.post("/api/v1/session/check", {"sandbox": "deck", "leave_out_taken_over": True})
    assert seen[0].leave_out_taken_over is True and seen[0].force is False
    st, _, body = client.post("/api/v1/session/check",
                              {"sandbox": "deck", "leave_out_taken_over": "yes"})
    assert st == 422 and set(body["error"]["fields"]) == {"leave_out_taken_over"}


def test_check_answers_the_blockers(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [Blocker("no_login", "y")])
    st, _, body = client.post("/api/v1/session/check", {"sandbox": "deck"})
    assert st == 200 and body == {"blockers": [{"code": "no_login", "detail": "y", "overridable": False}]}


def test_start_request_fields_are_typed(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    st, _, body = client.post("/api/v1/session/start",
                              {"sandbox": "deck", "force": "yes", "resolution": "12x"})
    assert st == 422 and set(body["error"]["fields"]) == {"force", "resolution"}
    assert client.post("/api/v1/session/start", {})[0] == 422
    assert client.app.jobs.active() == []


def test_start_passes_the_answers_and_never_attaches(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: seen.append(req) or {})
    body = {"sandbox": "deck", "resolution": "1920x1080@60", "force": True,
            "close_sandbox_steam": True, "attach": True, "app": "x"}
    client.app.jobs.wait(client.post("/api/v1/session/start", body)[2]["job"], 5)
    req = seen[0]
    assert (req.resolution, req.force, req.close_sandbox_steam) == ("1920x1080@60", True, True)
    assert req.attach is False and req.app == "" and req.remote is True


def test_start_runs_as_a_job_and_the_job_is_pollable(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: {"running": True, "sandbox": "deck", "backend": "sunshine"})
    st, _, body = client.post("/api/v1/session/start", {"sandbox": "deck"})
    assert st == 202
    job = client.app.jobs.wait(body["job"], 5)
    polled = client.get(f"/api/v1/jobs/{job.id}")[2]
    assert polled["state"] == "done" and polled["sandbox"] == "deck"


def test_a_start_blocked_inside_the_job_reports_its_blockers(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])

    def start(req, cfg=None):
        raise Blocked([Blocker("busy", "b")])
    monkeypatch.setattr(play, "start", start)
    job = client.app.jobs.wait(client.post("/api/v1/session/start", {"sandbox": "deck"})[2]["job"], 5)
    body = client.get(f"/api/v1/jobs/{job.id}")[2]
    assert body["state"] == "blocked" and body["blockers"][0]["code"] == "busy"


def test_unknown_job_is_404(client):
    assert client.get("/api/v1/jobs/0123456789ab")[0] == 404


def test_two_starts_at_once_second_is_busy_with_the_job_id(client, monkeypatch):
    gate = threading.Event()
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: gate.wait(5))
    first = client.post("/api/v1/session/start", {"sandbox": "deck"})[2]["job"]
    st, _, body = client.post("/api/v1/session/start", {"sandbox": "tv"})
    gate.set()
    assert st == 409 and body["error"] == {"code": "busy", "detail": ANY, "job": first}


def test_login_checks_its_own_gates_then_runs_a_job(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "login_check", lambda req, cfg=None: [Blocker("image_missing", "i")])
    st, _, body = client.post("/api/v1/session/login", {"sandbox": "deck"})
    assert st == 409 and body["error"]["blockers"][0]["code"] == "image_missing"
    monkeypatch.setattr(play, "login_check", lambda req, cfg=None: seen.append(req) or [])
    monkeypatch.setattr(play, "login", lambda req, cfg=None: {"running": True})
    st, _, body = client.post("/api/v1/session/login",
                              {"sandbox": "deck", "confirm_desktop_steam": True})
    assert st == 202 and client.app.jobs.wait(body["job"], 5).state == "done"
    assert seen[0].remote is True and seen[0].confirm_desktop_steam is True


def test_finish_login_route_submits_a_job(client, monkeypatch):
    """Refusals and gates answer before the job, like session/start."""
    seen = []

    def refuse(req, cfg=None):
        raise ActionError("not_login_session", "x", 409)

    monkeypatch.setattr(play, "finish_login_check", refuse)
    monkeypatch.setattr(play, "finish_login", lambda req, cfg=None: pytest.fail("ran"))
    st, _, body = client.post("/api/v1/session/finish-login", {"sandbox": "deck"})
    assert (st, body["error"]["code"]) == (409, "not_login_session")
    monkeypatch.setattr(play, "finish_login_check",
                        lambda req, cfg=None: [Blocker("desktop_steam", "x", True)])
    st, _, body = client.post("/api/v1/session/finish-login", {"sandbox": "deck"})
    assert st == 409 and body["error"]["blockers"][0]["code"] == "desktop_steam"
    assert client.app.jobs.active() == []
    monkeypatch.setattr(play, "finish_login_check", lambda req, cfg=None: seen.append(req) or [])
    monkeypatch.setattr(play, "finish_login", lambda req, cfg=None: {"running": True})
    st, _, body = client.post("/api/v1/session/finish-login",
                              {"sandbox": "deck", "always_close_desktop_steam": True})
    assert st == 202
    job = client.app.jobs.wait(body["job"], 5)
    assert (job.state, job.lane, job.kind, job.sandbox) == (
        "done", "session", "finish_login", "deck")
    assert seen[0].remote is True and seen[0].always_close_desktop_steam is True


def test_login_check_uses_the_login_gates(monkeypatch):
    from podstage.core.actions import types
    seen = []
    monkeypatch.setattr(play, "_check", lambda req, cfg, gates, what, login=False:
                        seen.append((gates, login)) or (None, []))
    play.login_check(types.StartRequest("deck"), config.AppConfig())
    gates, login = seen[0]
    assert "not_set_up" not in gates and "desktop_steam" in gates and login
    assert gates[0] == "seat_rule" and "desktop_steam_account" in gates


def test_stop_runs_as_a_job(client, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    seen = []
    monkeypatch.setattr(play, "stop", lambda sandbox, cfg=None: seen.append(sandbox) or True)
    st, _, body = client.post("/api/v1/session/stop", {"sandbox": "deck"})
    assert st == 202
    job = client.app.jobs.wait(body["job"], 5)
    assert job.state == "done" and job.result is True and seen == ["deck"]


def test_stop_of_an_unknown_sandbox_is_404_without_a_job(client):
    assert client.post("/api/v1/session/stop", {"sandbox": "deck"})[0] == 404
    assert client.app.jobs.active() == []


def test_gamepad_reconnect_runs_as_a_job_and_reports_the_reason(client, monkeypatch):
    def fail(hold_ms=3000):
        raise RuntimeError("no streaming session is running")
    monkeypatch.setattr(runtime, "gamepad_reconnect", fail)
    st, _, body = client.post("/api/v1/session/gamepad-reconnect")
    assert st == 202
    job = client.app.jobs.wait(body["job"], 5)
    assert job.state == "failed" and "no streaming session" in job.error


def test_gamepad_reconnect_action_maps_the_failure(monkeypatch):
    monkeypatch.setattr(runtime, "gamepad_reconnect", lambda hold_ms=3000: None)
    assert play.gamepad_reconnect() is None

    def fail(hold_ms=3000):
        raise RuntimeError("mirror inactive")
    monkeypatch.setattr(runtime, "gamepad_reconnect", fail)
    with pytest.raises(ActionError) as exc:
        play.gamepad_reconnect()
    assert exc.value.code == "gamepad_reconnect_failed" and exc.value.status == 409


# -- connect, pairing ----------------------------------------------------------

def test_connect_and_pairings_take_the_sandbox_from_the_query(client, monkeypatch):
    monkeypatch.setattr(play, "connect_info", lambda s, cfg=None: {"name": s})
    monkeypatch.setattr(play, "pairings", lambda s, cfg=None: [{"id": "1", "name": s, "address": ""}])
    assert client.get("/api/v1/session/connect?sandbox=deck")[2] == {"name": "deck"}
    assert client.get("/api/v1/session/pairings?sandbox=tv")[2][0]["name"] == "tv"
    st, _, body = client.get("/api/v1/session/connect")
    assert st == 422 and "sandbox" in body["error"]["fields"]


def test_pair_field_error_is_422(client):
    st, _, body = client.post("/api/v1/session/pair", {"sandbox": "deck", "pin": "12a4"})
    assert st == 422 and "pin" in body["error"]["fields"]


def test_pair_answers_paired(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "pair", lambda *a, **kw: seen.append((a, kw)) or True)
    st, _, body = client.post("/api/v1/session/pair",
                              {"sandbox": "deck", "pin": "1234", "pairing_id": "7"})
    assert st == 200 and body == {"paired": True}
    assert seen[0][0] == ("deck", "1234") and seen[0][1]["pairing_id"] == "7"
    # The wait covers a user confirming Moonlight's success dialog.
    assert seen[0][1]["timeout"] == play.PAIR_CONFIRM_S == 60
    assert seen[0][1]["client_id"] == ""                  # a 0.9.0 client sends none


def test_pair_passes_the_moonlight_id(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "pair", lambda *a, **kw: seen.append(kw) or True)
    st, _, _ = client.post("/api/v1/session/pair", {"sandbox": "tv", "pin": "1234",
                                                    "client_id": "1a2b3c4d5e6f7a84"})
    assert st == 200 and seen[0]["client_id"] == "1a2b3c4d5e6f7a84"


def test_pair_malformed_moonlight_id_is_422(client):
    st, _, body = client.post("/api/v1/session/pair", {"sandbox": "deck", "pin": "1234",
                                                       "client_id": "not-hex"})
    assert st == 422 and "client_id" in body["error"]["fields"]


# -- sunshine web UI login -----------------------------------------------------

def test_web_credentials_name_the_host_the_request_used(client):
    sandboxes.save_sandbox({"name": "deck"})
    user, password = config.sunshine_web_credentials()
    st, h, body = client.post("/api/v1/sandboxes/deck/web-credentials")
    assert st == 200 and h["Cache-Control"] == "no-store"
    assert body == {"url": "https://127.0.0.1:47990", "user": user, "password": password}
    body = client.post("/api/v1/sandboxes/deck/web-credentials",
                       headers={"Host": f"LOCALHOST:{client.port}"})[2]
    assert body["url"] == "https://localhost:47990"


def test_web_credentials_refuse_a_backend_without_a_web_ui(client):
    sandboxes.save_sandbox({"name": "tv", "backend": "moonshine"})
    st, _, body = client.post("/api/v1/sandboxes/tv/web-credentials")
    assert st == 400 and body["error"]["code"] == "no_web_ui"
    assert "password" not in json.dumps(body)


def test_web_credentials_need_a_token_and_a_post(client, srv):
    sandboxes.save_sandbox({"name": "deck"})
    assert srv.call("POST", "/api/v1/sandboxes/deck/web-credentials", {})[0] == 401
    st, h, _ = client.get("/api/v1/sandboxes/deck/web-credentials")
    assert st == 405 and h["Allow"] == "POST"
    assert client.post("/api/v1/sandboxes/guest/web-credentials")[0] == 404


def test_web_credentials_action_defaults_to_the_first_lan_address(monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "lan_ips", lambda: ["192.0.2.10", "192.0.2.11"])
    assert play.web_credentials("deck")["url"] == "https://192.0.2.10:47990"
    assert play.web_credentials("deck", host="fe80::1")["url"] == "https://[fe80::1]:47990"
    monkeypatch.setattr(runtime, "lan_ips", list)
    assert play.web_credentials("deck")["url"] == "https://localhost:47990"


# -- preview -------------------------------------------------------------------

def _thumb(tmp_path):
    thumb = tmp_path / "deck/.cache/podstage/thumb.png"
    thumb.parent.mkdir(parents=True)
    thumb.write_bytes(PNG_1PX)
    return thumb


def test_preview_serves_only_the_thumb_of_the_named_sandbox(client, tmp_path, monkeypatch):
    thumb = _thumb(tmp_path)
    client.app.sampler.snap = _running("deck")
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(thumb, 5.0, False, ""))
    st, h, body = client.get("/api/v1/session/preview.png?sandbox=deck")
    assert st == 200 and h["Content-Type"] == "image/png" and body == PNG_1PX
    assert client.get("/api/v1/session/preview.png?sandbox=deck", headers={"If-None-Match": h["ETag"]})[0] == 304
    assert client.get("/api/v1/session/preview.png?sandbox=deck&path=/etc/hostname")[2] == PNG_1PX
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(None, 0, False, "stopped"))
    assert client.get("/api/v1/session/preview.png?sandbox=deck")[0] == 404


def test_preview_etag_is_revalidated_not_forbidden_from_caching(client, tmp_path, monkeypatch):
    thumb = _thumb(tmp_path)
    client.app.sampler.snap = _running("deck")
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(thumb, 5.0, False, ""))
    _, h, _ = client.get("/api/v1/session/preview.png?sandbox=deck")
    assert "no-store" not in h["Cache-Control"] and "no-cache" in h["Cache-Control"]
    assert client.get("/api/v1/state")[1]["Cache-Control"] == "no-store"


def test_preview_is_404_when_the_sampler_sees_no_session_of_this_sandbox(client, tmp_path, monkeypatch):
    # The state file still names the sandbox after a container died; the
    # sampler's snapshot does not.
    thumb = _thumb(tmp_path)
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(thumb, 5.0, False, ""))
    assert client.get("/api/v1/session/preview.png?sandbox=deck")[0] == 404
    client.app.sampler.snap = _running("tv")
    assert client.get("/api/v1/session/preview.png?sandbox=deck")[0] == 404


def test_preview_stale_frame_is_404(client, tmp_path, monkeypatch):
    thumb = _thumb(tmp_path)
    client.app.sampler.snap = _running("deck")
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(thumb, 5.0, True, "waiting"))
    assert client.get("/api/v1/session/preview.png?sandbox=deck")[0] == 404


@pytest.mark.parametrize("swap", ["file", "dir", "fifo"])
def test_preview_follows_no_link_planted_in_the_sandbox(client, tmp_path, monkeypatch, swap):
    secret = tmp_path / "secret"
    secret.mkdir()
    (secret / "thumb.png").write_bytes(b"secret")
    (secret / "podstage").mkdir()
    (secret / "podstage/thumb.png").write_bytes(b"secret")
    thumb = tmp_path / "deck/.cache/podstage/thumb.png"
    thumb.parent.mkdir(parents=True)
    if swap == "file":
        thumb.symlink_to(secret / "thumb.png")
    elif swap == "dir":
        thumb.parent.rmdir()
        thumb.parent.symlink_to(secret)
    else:
        import os
        os.mkfifo(thumb)
    client.app.sampler.snap = _running("deck")
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(thumb, 5.0, False, ""))
    st, _, body = client.get("/api/v1/session/preview.png?sandbox=deck")
    assert st == 404 and body != b"secret"


# -- state ---------------------------------------------------------------------

def test_state_is_json_with_a_running_session_and_job_summaries(client, monkeypatch):
    snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine",
                            game=monitor.ActiveGame(570, "Game"), gpu=monitor.GpuStats("gpu", 5),
                            host=monitor.HostStats(1.5, 2, 3), perf=monitor.GamePerf(60, 59.9))
    client.app.sampler.snap = snap
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(play, "_check", lambda req, cfg, gates, what: (None, []))
    monkeypatch.setattr(play.locks, "session_busy", lambda: False)
    gate = threading.Event()
    monkeypatch.setattr(play, "stop", lambda sandbox, cfg=None: gate.wait(5))
    job = client.post("/api/v1/session/stop", {"sandbox": "deck"})[2]["job"]
    try:
        st, _, body = client.get("/api/v1/state")
    finally:
        gate.set()
    assert st == 200
    assert body["session"]["sandbox"] == "deck" and body["session"]["game"] == {"app_id": 570, "name": "Game"}
    assert body["sandboxes"][0]["state"] == "running"
    assert [j["id"] for j in body["jobs"]] == [job] and "log" not in body["jobs"][0]
    assert body["jobs"][0]["lane"] == "session" and body["config_rev"] == config.revision()
    assert body["jobs"][0]["sandbox"] == "deck"


def test_state_is_computed_once_per_snapshot_and_config(client, monkeypatch):
    calls = []

    def state(snap=None, cfg=None, active_jobs=()):
        calls.append(snap)
        return {"session": {}, "sandboxes": [], "jobs": [], "config_rev": ""}
    monkeypatch.setattr(play, "state", state)
    client.get("/api/v1/state")
    client.get("/api/v1/state")
    assert len(calls) == 1
    client.app.sampler.snap = monitor.Snapshot(False)
    client.get("/api/v1/state")
    sandboxes.save_sandbox({"name": "deck"})
    client.get("/api/v1/state")
    assert len(calls) == 3


@pytest.mark.parametrize(("vendor", "encoder"), [("nvidia", "nvenc"), ("amd", "vaapi"),
                                                 ("intel", "vaapi"), ("unknown", "nvenc")])
def test_state_names_the_encoder_family_the_quality_knobs_follow(client, monkeypatch, vendor,
                                                                 encoder):
    # The desktop page's rule: anything but a Mesa vendor gets the NVENC knobs.
    monkeypatch.setattr(runtime, "gpu_vendor", lambda: vendor)
    assert client.get("/api/v1/state")[2]["encoder"] == encoder


# -- sandboxes, quality, logs --------------------------------------------------

def test_sandbox_create_validates_on_the_server(client):
    assert client.post("/api/v1/sandboxes", {"name": "tv"})[0] == 201
    st, _, body = client.post("/api/v1/sandboxes", {"name": "tv"})
    assert st == 422 and "name" in body["error"]["fields"]
    assert client.post("/api/v1/sandboxes", {"name": "bad name"})[0] == 422


def test_sandbox_create_takes_only_name_backend_resolution(client):
    st, _, body = client.post("/api/v1/sandboxes", {"name": "tv", "backend": "moonshine",
                                                     "sunshine_port_base": 47989,
                                                     "extra_mounts": ["/opt/games"]})
    assert st == 422 and set(body["error"]["fields"]) == {"sunshine_port_base", "extra_mounts"}
    st, _, body = client.post("/api/v1/sandboxes", {"name": "tv", "backend": "moonshine",
                                                     "resolution": "ask"})
    assert st == 201 and body["backend"] == "moonshine" and body["resolution"] == "ask"


def test_sandbox_list_uses_the_sampler(client):
    sandboxes.save_sandbox({"name": "deck"})
    client.app.sampler.snap = _running("deck")
    st, _, body = client.get("/api/v1/sandboxes")
    assert st == 200 and body[0]["name"] == "deck" and body[0]["running"] is True
    assert body[0]["login"] == "none"


def test_sandbox_patch_and_quality_name_the_sandbox_in_the_path(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "update_sandbox", lambda name, patch, cfg=None: seen.append((name, patch)) or {"name": name})
    monkeypatch.setattr(play, "apply_quality", lambda name, changes, cfg=None: seen.append((name, changes)) or {"saved": True})
    assert client.patch("/api/v1/sandboxes/deck", {"stream_name": "Deck"})[2] == {"name": "deck"}
    assert client.post("/api/v1/sandboxes/tv/quality", {"changes": {"fec_percentage": "20"}})[2] == {"saved": True}
    assert seen == [("deck", {"stream_name": "Deck"}), ("tv", {"fec_percentage": "20"})]


def test_sandbox_patch_field_errors_are_422(client):
    sandboxes.save_sandbox({"name": "deck"})
    st, _, body = client.patch("/api/v1/sandboxes/deck", {"preview_interval_s": -1})
    assert st == 422 and "preview_interval_s" in body["error"]["fields"]


def test_sandbox_patch_refuses_a_backend_change_while_its_session_runs(client, monkeypatch):
    sandboxes.save_sandbox({"name": "deck"})
    monkeypatch.setattr(runtime, "status", lambda: runtime.RuntimeStatus(True, client="deck"))
    st, _, body = client.patch("/api/v1/sandboxes/deck", {"backend": "moonshine"})
    assert st == 409 and body["error"]["code"] == "session_running"
    # The profile editor sends every field: save_sandbox names the field.
    st, _, body = client.patch("/api/v1/sandboxes/deck", {"backend": "moonshine", "resolution": "1080p60"})
    assert st == 422 and "stop it first" in body["error"]["fields"]["backend"]


def test_logs_pass_cursor_and_limit(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "logs", lambda cursor="", limit=200: seen.append((cursor, limit)) or {"lines": [], "cursor": cursor})
    assert client.get("/api/v1/logs?cursor=s%3D1&limit=50")[2] == {"lines": [], "cursor": "s=1"}
    client.get("/api/v1/logs")
    assert seen == [("s=1", 50), ("", 200)]
    assert client.get("/api/v1/logs?limit=x")[0] == 422


def test_play_routes_need_a_token(srv):
    assert srv.call("GET", "/api/v1/state")[0] == 401
    assert srv.call("POST", "/api/v1/session/start", {"sandbox": "deck"})[0] == 401


# -- sampler -------------------------------------------------------------------

class _Counter:
    def __init__(self):
        self.n = 0
        self.lock = threading.Lock()

    def __call__(self):
        with self.lock:
            self.n += 1
            return monitor.Snapshot(False, detail=str(self.n))


def _until(cond, timeout=3.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if cond():
            return True
        time.sleep(0.01)
    return False


def test_sampler_first_get_samples_synchronously_then_the_thread_refreshes():
    count = _Counter()
    s = sampler.Sampler(count, interval=0.05, keepalive=5.0)
    assert s.get().detail == "1"
    assert _until(lambda: count.n >= 3)
    assert s.get().detail != "1"


def test_sampler_idles_without_viewers_and_samples_again_on_demand():
    count = _Counter()
    s = sampler.Sampler(count, interval=0.05, keepalive=0.15)
    s.get()
    assert _until(lambda: not s.running())
    settled = count.n
    time.sleep(0.2)
    assert count.n == settled
    assert s.get().detail == str(settled + 1)     # stale: sampled at once
    assert s.running()


def test_sampler_default_reads_monitor_at_call_time(monkeypatch):
    monkeypatch.setattr(monitor, "snapshot", lambda: monitor.Snapshot(True, client_profile="tv"))
    assert sampler.Sampler(interval=60).get().client_profile == "tv"


def test_sampler_thread_survives_a_failing_sample():
    calls = []

    def sample():
        calls.append(1)
        if len(calls) == 2:
            raise OSError("podman gone")
        return monitor.Snapshot(False)
    s = sampler.Sampler(sample, interval=0.05, keepalive=5.0)
    s.get()
    assert _until(lambda: len(calls) >= 4)


def test_state_body_is_plain_json(client, monkeypatch):
    # json.dumps in the route would 500 on a dataclass left in the body.
    monkeypatch.setattr(play, "state", lambda snap=None, cfg=None, active_jobs=(): {"session": {"perf": None}})
    st, h, body = client.get("/api/v1/state")
    assert st == 200 and h["Content-Type"] == "application/json"
    assert json.loads(json.dumps(body))["jobs"] == []


# -- invite ----------------------------------------------------------------------

def test_invite_url_uses_lan_address(client, monkeypatch):
    """Manage opened as ``localhost`` on the host: the address shown for the
    new device is the first LAN URL, never loopback; ``urls`` lists all."""
    from podstage.core.actions import app_config
    from podstage.web import server, service
    monkeypatch.setattr(runtime, "lan_ips", lambda: ["192.168.1.50", "10.88.0.1"])
    server._hosts_cache_clear()
    bases = service.base_urls(app_config().web)
    for host in ("localhost:47800", f"127.0.0.1:{client.port}"):
        st, _, body = client.post("/api/v1/auth/invite", headers={"Host": host})
        code = body["code"]
        assert st == 200 and body["url"] == f"{bases[0]}/i/{code}"
        assert body["urls"] == [f"{b}/i/{code}" for b in bases]
    # A LAN address the browser used reaches the host by definition: kept.
    st, _, body = client.post("/api/v1/auth/invite", headers={"Host": "10.88.0.1:47800"})
    assert st == 200 and body["url"] == f"http://10.88.0.1:47800/i/{body['code']}"
    assert body["urls"] == [f"{b}/i/{body['code']}" for b in bases]
