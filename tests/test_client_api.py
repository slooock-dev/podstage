"""The Deck client's host API against the real server, its state file and
the mDNS browse parser (client.api, client.state, client.discover)."""

import json
import os
import socket
import stat
import subprocess
import threading
import time

import pytest

from podstage import API_LEVEL
from podstage.client import api, discover, state
from podstage.core.actions import Blocker, play
from podstage.web import auth, router, server


def _base(running) -> str:
    return f"http://127.0.0.1:{running.port}"


def _paired(client) -> api.HostApi:
    return api.HostApi(_base(client), client.token)


# -- HostApi -------------------------------------------------------------------

def test_hello_needs_no_token(srv):
    hello = api.HostApi(_base(srv)).hello()
    assert hello["product"] == "podstage" and hello["api"] == api.API_LEVEL == API_LEVEL


def test_pair_device_returns_a_token_that_passes_state(client, monkeypatch):
    monkeypatch.setattr(play, "state", lambda snap=None, cfg=None, active_jobs=(): {"sandboxes": []})
    host = api.HostApi(_base(client))
    token = host.pair_device(auth.create_invite()["code"], "deck")
    assert token and api.HostApi(_base(client), token).state()["sandboxes"] == []
    assert host.token == token


def test_pair_device_with_a_spent_code_is_no_invite(srv):
    code = auth.create_invite()["code"]
    api.HostApi(_base(srv)).pair_device(code, "deck")
    with pytest.raises(api.ApiError) as exc:
        api.HostApi(_base(srv)).pair_device(code, "deck")
    assert (exc.value.status, exc.value.code) == (403, "no_invite")


def test_a_revoked_token_is_unauthorized(client):
    host = _paired(client)
    auth.revoke("phone")
    with pytest.raises(api.Unauthorized):
        host.state()


def test_no_token_is_unauthorized(srv):
    with pytest.raises(api.Unauthorized):
        api.HostApi(_base(srv)).state()


def test_a_closed_port_is_unreachable_within_the_timeout():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    t0 = time.monotonic()
    with pytest.raises(api.HostUnreachable):
        api.HostApi(f"http://127.0.0.1:{port}", timeout=1.0).hello()
    assert time.monotonic() - t0 < 1.5


def test_a_silent_host_times_out_as_unreachable():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        s.listen()
        t0 = time.monotonic()
        with pytest.raises(api.HostUnreachable):
            api.HostApi(f"http://127.0.0.1:{s.getsockname()[1]}", timeout=0.3).hello()
        assert time.monotonic() - t0 < 1.5


def test_a_blocked_start_raises_with_the_blockers(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [Blocker("desktop_steam", "x", True)])
    with pytest.raises(api.ApiError) as exc:
        _paired(client).start("deck")
    err = exc.value
    assert (err.status, err.code) == (409, "blocked") and err.blockers[0]["code"] == "desktop_steam"


def test_start_sends_the_answers(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: seen.append(req) or [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: {"running": True})
    host = _paired(client)
    assert host.check("deck", confirm_desktop_steam=True) == []
    job = host.start("deck", confirm_desktop_steam=True, force=True)
    assert client.app.jobs.wait(job, 5).state == "done"
    assert seen[0].confirm_desktop_steam and seen[1].force and seen[1].sandbox == "deck"


def test_finish_login_sends_the_answers(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "finish_login_check", lambda req, cfg=None: seen.append(req) or [])
    monkeypatch.setattr(play, "finish_login", lambda req, cfg=None: {"running": True})
    job = _paired(client).finish_login("deck", force=True)
    assert client.app.jobs.wait(job, 5).state == "done"
    assert seen[0].force and seen[0].sandbox == "deck"


def test_a_busy_lane_names_the_running_job(client, monkeypatch):
    gate = threading.Event()
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: gate.wait(5))
    host = _paired(client)
    first = host.start("deck")
    try:
        with pytest.raises(api.ApiError) as exc:
            host.start("tv")
    finally:
        gate.set()
    assert (exc.value.status, exc.value.code, exc.value.job) == (409, "busy", first)


def test_field_errors_carry_the_fields(client):
    with pytest.raises(api.ApiError) as exc:
        _paired(client).start("")
    assert exc.value.status == 422 and exc.value.fields == {"sandbox": "required"}


def test_wait_job_returns_the_final_dict_and_reports_updates(client, monkeypatch):
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: time.sleep(0.2) or {"running": True})
    host = _paired(client)
    updates = []
    final = host.wait_job(host.start("deck"), on_update=updates.append, poll=0.05, timeout=5)
    assert final["state"] == "done" and final["result"] == {"running": True}
    assert updates and updates[-1] == final


def test_wait_job_gives_up_after_the_timeout(client, monkeypatch):
    gate = threading.Event()
    monkeypatch.setattr(play, "start_check", lambda req, cfg=None: [])
    monkeypatch.setattr(play, "start", lambda req, cfg=None: gate.wait(5))
    host = _paired(client)
    try:
        with pytest.raises(TimeoutError):
            host.wait_job(host.start("deck"), poll=0.05, timeout=0.2)
    finally:
        gate.set()


def test_an_unknown_job_is_not_found(client):
    with pytest.raises(api.ApiError) as exc:
        _paired(client).job("0123456789ab")
    assert (exc.value.status, exc.value.code) == (404, "not_found")


def test_connect_pairings_and_pair_reach_their_actions(client, monkeypatch):
    seen = []
    monkeypatch.setattr(play, "connect_info", lambda s, cfg=None: {"name": s})
    monkeypatch.setattr(play, "pairings", lambda s, cfg=None: [{"id": "1", "name": s, "address": ""}])
    monkeypatch.setattr(play, "pair", lambda *a, **kw: seen.append((a, kw)) or True)
    host = _paired(client)
    assert host.connect("deck") == {"name": "deck"}
    assert host.pairings("deck")[0]["name"] == "deck"
    assert host.pair("deck", "1234", pairing_id="7") is True
    assert seen[0][0][:2] == ("deck", "1234") and seen[0][1]["pairing_id"] == "7"
    assert host.pair("tv", "1234", client_id="1a2b3c4d5e6f7a84") is True
    assert seen[1][1]["client_id"] == "1a2b3c4d5e6f7a84"


def test_request_and_poll_paths(srv):
    host = api.HostApi(_base(srv))
    req = host.request_access("steamdeck")
    assert set(req) == {"id", "poll", "check"} and 10 <= req["check"] <= 99
    assert host.poll_access(req["id"], req["poll"]) == {"state": "pending"}
    assert host.poll_access(req["id"], "wrong") == {"state": "unknown"}
    assert auth.allow_request(req["id"])
    got = host.poll_access(req["id"], req["poll"])
    assert got["state"] == "allowed" and got["token"]
    assert [d["name"] for d in auth.devices()] == ["steamdeck"]
    assert not host.token                  # the caller decides what to keep


def test_request_access_without_an_id_is_a_bad_response(web_server):
    other = web_server([router.Route(
        "POST", "/api/v1/auth/request", lambda _req: router.json_response({"check": 42}),
        auth=False)])
    with pytest.raises(api.ApiError) as exc:
        api.HostApi(_base(other)).request_access("steamdeck")
    assert exc.value.code == "bad_response"


def test_pair_waits_longer_than_the_host_confirms():
    assert api.PAIR_TIMEOUT > play.PAIR_CONFIRM_S


def test_stop_and_create_sandbox(client, monkeypatch):
    monkeypatch.setattr(play, "stop", lambda sandbox, cfg=None: True)
    host = _paired(client)
    created = host.create_sandbox("deck")
    assert created["name"] == "deck"
    assert client.app.jobs.wait(host.stop("deck"), 5).state == "done"


def test_preview_revalidates_by_etag(client, tmp_path, monkeypatch):
    from podstage.core import monitor
    thumb = tmp_path / "deck/.cache/podstage/thumb.png"
    thumb.parent.mkdir(parents=True)
    thumb.write_bytes(b"\x89PNG frame")
    host = _paired(client)
    assert host.preview("deck") == (None, "")
    client.app.sampler.snap = monitor.Snapshot(True, client_profile="deck", backend="sunshine")
    monkeypatch.setattr(play, "preview", lambda s, cfg=None: play.Preview(thumb, 5.0, False, ""))
    body, etag = host.preview("deck")
    assert body == b"\x89PNG frame" and etag
    assert host.preview("deck", etag) == (None, etag)


def test_preview_of_a_host_without_the_route_is_an_error(web_server):
    with pytest.raises(api.ApiError) as exc:
        api.HostApi(_base(web_server([])), "t").preview("deck")
    assert (exc.value.status, exc.value.code) == (404, "not_found")


def test_host_api_normalizes_its_base():
    assert api.HostApi("192.0.2.10").base == "http://192.0.2.10:47800"
    for bad in ("ftp://192.0.2.10", "http://u:p@192.0.2.10", "http://192.0.2.10/x"):
        with pytest.raises(ValueError):
            api.HostApi(bad)


def test_segments_are_quoted(client):
    with pytest.raises(api.ApiError) as exc:
        _paired(client).job("../state")
    assert exc.value.status == 404


@pytest.fixture
def blob_server(web_server):
    payload = os.urandom(200_000)
    queries = []

    def handler(req):
        queries.append(req.query)
        return router.Response(body=payload, ctype="application/octet-stream")
    running = web_server(server.default_routes() + [router.Route("GET", "/client/blob", handler)])
    running.queries = queries
    token = auth.redeem(auth.create_invite()["code"], "deck")
    return running, token, payload


def test_download_writes_the_exact_bytes_and_reports_progress(blob_server, tmp_path):
    running, token, payload = blob_server
    dest = tmp_path / "out/new/client.bin"          # dest.parent is created
    progress = []
    api.HostApi(_base(running), token).download("/client/blob", dest,
                                                on_progress=lambda d, t: progress.append((d, t)))
    assert dest.read_bytes() == payload
    assert progress and progress[-1] == (len(payload), len(payload))
    assert list(dest.parent.iterdir()) == [dest]


@pytest.mark.parametrize("path", ["/client/blob?v=1&arch=x86_64", "/client/bl%6Fb?v=1&arch=x86_64"])
def test_download_keeps_the_query_and_quotes_once(blob_server, tmp_path, path):
    running, token, payload = blob_server
    api.HostApi(_base(running), token).download(path, tmp_path / "client.bin")
    assert (tmp_path / "client.bin").read_bytes() == payload
    assert running.queries == [{"v": "1", "arch": "x86_64"}]


@pytest.mark.parametrize("path", ["/client/blob", "/api/v1/state"])
def test_download_without_a_token_leaves_no_file(blob_server, tmp_path, path):
    # A page answers 302 to /login, an API path 401: both are Unauthorized.
    running, _, _ = blob_server
    dest = tmp_path / "dl/client.bin"
    dest.parent.mkdir()
    with pytest.raises(api.Unauthorized):
        api.HostApi(_base(running)).download(path, dest)
    assert list(dest.parent.iterdir()) == []


def test_download_refuses_a_path_that_leaves_the_host(tmp_path):
    host = api.HostApi("http://192.0.2.10:47800", "t")
    for path in ("@evil.example/x", "//evil.example/x", "http://evil.example/x"):
        with pytest.raises(ValueError):
            host.download(path, tmp_path / "x")


def test_a_foreign_host_name_is_an_api_error(srv, monkeypatch):
    monkeypatch.setattr(server, "host_ok", lambda header: False)
    with pytest.raises(api.ApiError) as exc:
        api.HostApi(_base(srv)).hello()
    assert (exc.value.status, exc.value.code) == (421, "wrong_host")


def test_a_non_podstage_answer_is_an_api_error():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        s.listen()

        def answer():
            conn, _ = s.accept()
            with conn:
                conn.recv(4096)
                conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n"
                             b"Content-Length: 5\r\nConnection: close\r\n\r\n<html")
        t = threading.Thread(target=answer, daemon=True)
        t.start()
        with pytest.raises(api.ApiError) as exc:
            api.HostApi(f"http://127.0.0.1:{s.getsockname()[1]}").hello()
        t.join(5)
    assert exc.value.code == "bad_response"


def test_a_redirect_is_not_followed():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        s.listen()
        seen = []

        def answer():
            conn, _ = s.accept()
            with conn:
                seen.append(conn.recv(4096))
                conn.sendall(b"HTTP/1.1 302 Found\r\nLocation: http://192.0.2.99/steal\r\n"
                             b"Content-Length: 0\r\nConnection: close\r\n\r\n")
        t = threading.Thread(target=answer, daemon=True)
        t.start()
        with pytest.raises(api.ApiError) as exc:
            api.HostApi(f"http://127.0.0.1:{s.getsockname()[1]}", "secret").state()
        t.join(5)
    assert exc.value.status == 302 and len(seen) == 1


# -- normalize_host ----------------------------------------------------------------

@pytest.mark.parametrize("text,want", [
    ("192.0.2.10", "http://192.0.2.10:47800"),
    ("192.0.2.10:47800", "http://192.0.2.10:47800"),
    (" living-room-pc.local ", "http://living-room-pc.local:47800"),
    ("living-room-pc.local:47801", "http://living-room-pc.local:47801"),
    ("http://192.0.2.10", "http://192.0.2.10:47800"),
    ("HTTP://Living-Room-PC.local:47801/", "http://living-room-pc.local:47801"),
    ("[2001:db8::1]", "http://[2001:db8::1]:47800"),
])
def test_normalize_host(text, want):
    assert api.normalize_host(text) == want


@pytest.mark.parametrize("text", ["", "ftp://x", "https://x", "http://a/b", "http://u:p@a", "u@a",
                                  "a?x=1", "a#f", "a:0", "a:99999", "a:x", "a b", "http://"])
def test_normalize_host_rejects(text):
    with pytest.raises(ValueError):
        api.normalize_host(text)


# -- ClientState -------------------------------------------------------------------

def test_state_paths_are_tmp():
    assert state.FILE.is_relative_to(state.CONFIG_DIR)
    assert ".config/podstage-client" not in str(state.CONFIG_DIR.resolve())


def test_state_round_trip_with_private_modes():
    st = state.ClientState(host="http://192.0.2.10:47800", token="t", device="deck",
                           paired={"deck": True})
    st.save()
    assert state.ClientState.load() == st
    assert stat.S_IMODE(state.FILE.stat().st_mode) == 0o600
    assert stat.S_IMODE(state.FILE.parent.stat().st_mode) == 0o700


def test_state_repr_carries_no_token():
    st = state.ClientState(host="http://192.0.2.10:47800", token="SECRET-TOKEN", device="deck")
    assert "SECRET-TOKEN" not in repr(st) and "SECRET-TOKEN" not in str(st)
    assert "deck" in repr(st)


def test_state_defaults_are_independent():
    a, b = state.ClientState(), state.ClientState()
    a.paired["deck"] = True
    assert b.paired == {}


def test_state_missing_or_corrupt_gives_defaults():
    assert state.ClientState.load() == state.ClientState()
    state.FILE.parent.mkdir(parents=True)
    for text in ("{not json", "[1]", json.dumps({"token": 5, "paired": {"deck": "yes"}})):
        state.FILE.write_text(text)
        assert state.ClientState.load() == state.ClientState()


def test_state_ignores_unknown_keys_and_keeps_known_ones():
    state.FILE.parent.mkdir(parents=True)
    state.FILE.write_text(json.dumps({"host": "http://192.0.2.10:47800", "future": 1,
                                      "paired": {"deck": True, "tv": 3}}))
    st = state.ClientState.load()
    assert st.host == "http://192.0.2.10:47800" and st.paired == {"deck": True}


def test_state_takes_over_the_single_declined_version_of_0_9_0():
    state.FILE.parent.mkdir(parents=True)
    state.FILE.write_text(json.dumps({"host": "http://192.0.2.10:47800", "token": "t",
                                      "declined_version": "0.9.1"}))
    st = state.ClientState.load()
    assert st.declined_versions == ["0.9.1"] and st.token == "t"
    st.decline("0.9.2")
    st.save()
    saved = json.loads(state.FILE.read_text())
    assert saved["declined_versions"] == ["0.9.1", "0.9.2"] and "declined_version" not in saved
    assert state.ClientState.load().declined_versions == ["0.9.1", "0.9.2"]


def test_state_declined_versions_of_the_wrong_type():
    state.FILE.parent.mkdir(parents=True)
    state.FILE.write_text(json.dumps({"host": "h", "declined_versions": "0.9.1"}))
    assert state.ClientState.load() == state.ClientState()
    state.FILE.write_text(json.dumps({"host": "h", "declined_versions": ["0.9.1", 5, ""]}))
    assert state.ClientState.load().declined_versions == ["0.9.1"]


def test_state_round_trip_keeps_the_pointer_modes():
    st = state.ClientState(pointer={"deck": "desktop", "tv": "game"})
    st.save()
    assert state.ClientState.load().pointer == {"deck": "desktop", "tv": "game"}


def test_state_drops_unknown_pointer_modes():
    state.FILE.parent.mkdir(parents=True)
    state.FILE.write_text(json.dumps({"host": "http://192.0.2.10:47800",
                                      "pointer": {"deck": "desktop", "tv": "absolute", "x": 1}}))
    st = state.ClientState.load()
    assert st.host == "http://192.0.2.10:47800" and st.pointer == {"deck": "desktop"}
    state.FILE.write_text(json.dumps({"host": "h", "pointer": ["desktop"]}))
    assert state.ClientState.load() == state.ClientState()


def test_pointer_mode_suggests_desktop_for_an_mo2_window():
    st = state.ClientState()
    assert st.pointer_mode({"name": "deck", "mo2_window": True}) == "desktop"
    assert st.pointer_mode({"name": "deck", "mo2_window": False}) == "game"
    assert st.pointer_mode({"name": "deck"}) == "game"


def test_pointer_mode_prefers_the_saved_choice():
    st = state.ClientState(pointer={"deck": "game", "tv": "desktop"})
    assert st.pointer_mode({"name": "deck", "mo2_window": True}) == "game"
    assert st.pointer_mode({"name": "tv"}) == "desktop"


def test_toggle_pointer_saves_the_other_mode():
    st = state.ClientState()
    assert st.toggle_pointer({"name": "deck", "mo2_window": True}) == "game"
    assert state.ClientState.load().pointer == {"deck": "game"}
    assert st.toggle_pointer({"name": "deck", "mo2_window": True}) == "desktop"
    assert state.ClientState.load().pointer == {"deck": "desktop"}


# -- discover ------------------------------------------------------------------------

def _browse_output(monkeypatch, stdout: str = "", exc: Exception | None = None):
    seen = []

    def run(argv, **kw):
        seen.append(argv)
        if exc is not None:
            raise exc
        return subprocess.CompletedProcess(argv, 0, stdout, "")
    monkeypatch.setattr(discover.subprocess, "run", run)
    return seen


def test_find_hosts_keeps_ipv4_once(monkeypatch):
    out = ("+;eth0;IPv4;living-room-pc;_podstage._tcp;local\n"
           "=;eth0;IPv6;living-room-pc;_podstage._tcp;local;living-room-pc.local;2001:db8::1;47800;\n"
           "=;eth0;IPv4;living-room-pc;_podstage._tcp;local;living-room-pc.local;192.0.2.10;47800;\n"
           "=;wlan0;IPv4;living-room-pc;_podstage._tcp;local;living-room-pc.local;192.0.2.10;47800;\n")
    seen = _browse_output(monkeypatch, out)
    assert discover.find_hosts() == [{"name": "living-room-pc", "address": "192.0.2.10", "port": 47800}]
    assert seen[0][:2] == ["avahi-browse", "-rtp"] and "_podstage._tcp" in seen[0]


def test_a_short_numeric_escape_is_literal():
    assert discover._unescape("a\\5b") == "a5b"
    assert discover._unescape("a\\.b\\\\c\\032d") == "a.b\\c d"


def test_find_hosts_unescapes_the_name(monkeypatch):
    _browse_output(monkeypatch, "=;eth0;IPv4;living\\032room;_podstage._tcp;local;h.local;192.0.2.11;47801;\n")
    assert discover.find_hosts() == [{"name": "living room", "address": "192.0.2.11", "port": 47801}]


def test_find_hosts_skips_malformed_lines(monkeypatch):
    _browse_output(monkeypatch, "=;eth0;IPv4;x;_podstage._tcp;local;h;not-an-ip;47800;\n"
                                "=;eth0;IPv4;x;_podstage._tcp;local;h;192.0.2.12;port;\n"
                                "=;eth0;IPv4;short\n")
    assert discover.find_hosts() == []


@pytest.mark.parametrize("exc", [FileNotFoundError("avahi-browse"),
                                 subprocess.TimeoutExpired("avahi-browse", 4.0)])
def test_find_hosts_is_empty_without_the_tool_or_on_timeout(monkeypatch, exc):
    _browse_output(monkeypatch, exc=exc)
    assert discover.find_hosts() == []


def test_set_backend_patches_the_sandbox(client):
    host = _paired(client)
    host.create_sandbox("deck")
    assert host.set_backend("deck", "moonshine")["backend"] == "moonshine"
    assert next(s for s in host.state()["sandboxes"] if s["name"] == "deck")["backend"] == "moonshine"
    with pytest.raises(api.ApiError) as exc:
        host.set_backend("deck", "other")
    assert exc.value.status == 422 and "backend" in exc.value.fields


def test_the_client_offers_the_host_backends():
    from podstage.core import backends
    assert api.BACKENDS == tuple(backends.names())
