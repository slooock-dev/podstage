"""The web server's guards, router and static files, over a real socket."""

import contextlib
import io
import json
import os
import signal
import socket
import subprocess
import sys
import time

import pytest

from podstage.web import auth, server, static


def test_hello(srv):
    st, _, body = srv.call("GET", "/api/v1/hello")
    assert st == 200 and body["product"] == "podstage" and body["api"] == 1 and body["client"] is None


def test_unknown_path_404_wrong_method_405(srv):
    assert srv.call("GET", "/api/v1/nope")[0] == 404
    assert srv.call("POST", "/api/v1/hello", body={})[0] == 405


@pytest.mark.parametrize("host,ok", [("127.0.0.1", True), ("LOCALHOST:47800", True), ("[::1]:47800", True),
                                     ("192.0.2.10:47800", True), ("living-room-pc.local", True),
                                     ("evil.example", False), ("", False)])
def test_host_header_gate(srv, monkeypatch, host, ok):
    monkeypatch.setattr(server.runtime, "lan_ips", lambda: ["192.0.2.10"])
    monkeypatch.setattr(server.socket, "gethostname", lambda: "living-room-pc")
    server._hosts_cache_clear()
    assert (srv.call("GET", "/api/v1/hello", headers={"Host": host})[0] == 200) is ok


def test_a_new_lan_address_is_accepted_without_restart(srv, monkeypatch):
    ips = ["192.0.2.10"]
    monkeypatch.setattr(server.runtime, "lan_ips", lambda: ips)
    clock = [1000.0]
    monkeypatch.setattr(server.time, "monotonic", lambda: clock[0])
    server._hosts_cache_clear()
    assert srv.call("GET", "/api/v1/hello", headers={"Host": "192.0.2.77"})[0] == 421
    ips[:] = ["192.0.2.77"]
    clock[0] += 31
    assert srv.call("GET", "/api/v1/hello", headers={"Host": "192.0.2.77"})[0] == 200


def test_control_image_has_the_tool_behind_the_host_allow_list():
    """lan_ips() runs ``ip``; without it the control container answers 421
    to every request on a LAN address."""
    import inspect

    from podstage import resources
    from podstage.core import runtime
    assert '"ip"' in inspect.getsource(runtime.lan_ips)
    text = (resources.ROOT / "containers/control/Containerfile").read_text()
    assert "iproute2" in text


def test_body_and_content_type_guards(srv_with_echo):
    c = srv_with_echo.call
    assert c("POST", "/api/v1/_echo", raw=b"x" * (1048576 + 1), headers={"Content-Type": "application/json"})[0] == 413
    assert c("POST", "/api/v1/_echo", raw=b"a=1", headers={"Content-Type": "application/x-www-form-urlencoded"})[0] == 415
    assert c("POST", "/api/v1/_echo", raw=b"[1]", headers={"Content-Type": "application/json"})[0] == 400
    assert c("POST", "/api/v1/_echo", body={"a": 1}, headers={"Origin": "http://evil.example"})[0] == 403
    assert c("POST", "/api/v1/_echo", body={"a": 1},
             headers={"Origin": f"http://127.0.0.1:{srv_with_echo.port}"})[0] == 200


def test_state_changing_methods_need_a_length(srv_with_echo):
    s = socket.create_connection(("127.0.0.1", srv_with_echo.port))
    s.sendall(b"POST /api/v1/_echo HTTP/1.1\r\nHost: 127.0.0.1\r\n"
              b"Content-Type: application/json\r\n\r\n")
    s.settimeout(3)
    assert s.recv(64).startswith(b"HTTP/1.1 411 ")
    s.close()


def test_no_cors_header_and_nosniff(srv):
    _, h, _ = srv.call("GET", "/api/v1/hello", headers={"Origin": "http://evil.example"})
    assert not [k for k in h if k.lower().startswith("access-control-")] and h["X-Content-Type-Options"] == "nosniff"
    assert h["Cache-Control"] == "no-store"


def test_static_serves_manifest_names_only(srv):
    assert srv.call("GET", "/static/../../pyproject.toml")[0] == 404
    assert srv.call("GET", "/static/%2e%2e/pyproject.toml")[0] == 404
    assert srv.call("GET", "/static/js/login.mjs")[0] == 200


def test_index_needs_a_device_token(srv):
    st, h, _ = srv.call("GET", "/")
    assert st == 302 and h["Location"] == "/login"
    tok = auth.redeem(auth.create_invite()["code"], "phone")
    assert srv.call("GET", "/", headers={"Authorization": f"Bearer {tok}"})[0] == 200


def test_static_etag_revalidates(srv):
    st, h, _ = srv.call("GET", "/login")
    assert st == 200 and h["Content-Type"].startswith("text/html")
    assert srv.call("GET", "/login", headers={"If-None-Match": h["ETag"]})[0] == 304


def test_manifest_skips_symlinks(tmp_path):
    (tmp_path / "a.css").write_text("x")
    (tmp_path / "leak.css").symlink_to("/etc/hostname")
    m = static.Manifest(tmp_path)
    assert m.get("a.css") and m.get("leak.css") is None


def test_manifest_names_nested_files_and_types(tmp_path):
    (tmp_path / "js/pages").mkdir(parents=True)
    (tmp_path / "js/pages/play.mjs").write_text("export {}")
    (tmp_path / "notes.txt").write_text("x")
    m = static.Manifest(tmp_path)
    hit = m.get("js/pages/play.mjs")
    assert hit and hit[1] == "text/javascript" and m.get("notes.txt") is None


def test_action_errors_map_to_statuses(srv_with_raisers):
    c = srv_with_raisers.call
    assert [c("GET", p)[0] for p in ("/nf", "/fe", "/bl", "/ci", "/boom")] == [404, 422, 409, 500, 500]
    assert c("GET", "/fe")[2]["error"]["fields"] == {"pin": "x"}
    assert c("GET", "/bl")[2]["error"]["blockers"][0]["code"] == "busy"
    assert c("GET", "/ci")[2]["error"]["code"] == "config_invalid"
    assert "division" not in json.dumps(c("GET", "/boom")[2])


def test_slow_client_is_dropped_after_the_socket_timeout(srv, monkeypatch):
    monkeypatch.setattr(server, "SOCKET_TIMEOUT", 0.3)
    s = socket.create_connection(("127.0.0.1", srv.port))
    s.sendall(b"GET /api/v1/hello HTTP/1.1\r\n")
    s.settimeout(3)
    assert s.recv(1) == b""


def test_connection_cap_answers_503(srv, monkeypatch):
    srv.set_max_connections(1)
    held = socket.create_connection(("127.0.0.1", srv.port))
    held.sendall(b"GET /api/v1/hello HTTP/1.1\r\n")
    assert srv.call("GET", "/api/v1/hello")[0] == 503
    held.close()


def test_over_cap_connection_is_released_within_the_drain_deadline(srv, monkeypatch):
    monkeypatch.setattr(server, "_DRAIN_SECONDS", 0.3)
    srv.set_max_connections(0)
    s = socket.create_connection(("127.0.0.1", srv.port))
    s.settimeout(3)
    assert s.recv(64).startswith(b"HTTP/1.1 503 ")   # answered before any request byte
    start = time.monotonic()
    while srv.httpd.active and time.monotonic() - start < 3:
        with contextlib.suppress(OSError):
            s.send(b"x")                              # a client trickling its request
        time.sleep(0.05)
    assert srv.httpd.active == 0 and time.monotonic() - start < 2
    s.close()


def test_connections_past_the_ceiling_get_no_thread(srv, monkeypatch):
    monkeypatch.setattr(server, "_OVER_CAP_THREADS", 0)
    srv.set_max_connections(0)
    s = socket.create_connection(("127.0.0.1", srv.port))
    s.settimeout(3)
    assert s.recv(64) == b""
    assert srv.httpd.active == 0
    s.close()


def test_a_connection_slot_is_released_once(srv):
    srv.httpd.active = 1
    slot = server._Slot(srv.httpd)
    slot.release()
    slot.release()
    assert srv.httpd.active == 0


def test_malformed_origin_is_refused_with_an_answer(srv_with_echo):
    assert srv_with_echo.call("POST", "/api/v1/_echo", body={"a": 1},
                              headers={"Origin": "http://[::1"})[0] == 403


def test_sigterm_while_accepting_is_not_swallowed(monkeypatch):
    httpd = server.make_server("127.0.0.1", 0)
    monkeypatch.setattr(httpd, "process_request", lambda *_a: server._stop(signal.SIGTERM, None))
    httpd.timeout = 3
    c = socket.create_connection(("127.0.0.1", httpd.server_address[1]))
    try:
        with pytest.raises(server._Stop):
            httpd.handle_request()
    finally:
        c.close()
        httpd.server_close()


def test_serve_reports_a_taken_port(capsys):
    held = socket.socket()
    held.bind(("127.0.0.1", 0))
    held.listen()
    assert server.serve("127.0.0.1", held.getsockname()[1]) == 1
    assert "is in use" in capsys.readouterr().err
    held.close()


@pytest.mark.parametrize("value,addr", [("lan", "0.0.0.0"), ("127.0.0.1", "127.0.0.1")])
def test_resolve_bind(value, addr):
    assert server.resolve_bind(value) == addr


def test_resolve_bind_refuses_other_addresses():
    with pytest.raises(ValueError):
        server.resolve_bind("0.0.0.0")


def test_cli_serve_passes_bind_and_port(capsys):
    from podstage import cli
    held = socket.socket()
    held.bind(("127.0.0.1", 0))
    held.listen()
    port = held.getsockname()[1]
    assert cli.main(["serve", "--bind", "127.0.0.1", "--port", str(port)]) == 1
    assert f"port {port} is in use" in capsys.readouterr().err
    held.close()


def test_serve_ends_cleanly_on_sigterm(tmp_path):
    probe = socket.socket()
    probe.bind(("127.0.0.1", 0))
    port = probe.getsockname()[1]
    probe.close()
    env = dict(os.environ, XDG_CONFIG_HOME=str(tmp_path / "c"), XDG_DATA_HOME=str(tmp_path / "d"),
               XDG_RUNTIME_DIR=str(tmp_path / "r"))
    proc = subprocess.Popen([sys.executable, "-m", "podstage.cli", "serve", "--bind", "127.0.0.1",
                             "--port", str(port)], env=env, stdout=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 10
        while True:
            try:
                socket.create_connection(("127.0.0.1", port), timeout=1).close()
                break
            except OSError:
                assert proc.poll() is None and time.monotonic() < deadline
                time.sleep(0.05)
        proc.send_signal(signal.SIGTERM)
        assert proc.wait(timeout=10) == 0
    finally:
        proc.kill()
        proc.wait()


class _Writes(list):
    def write(self, chunk):
        self.append(chunk)


def test_file_body_is_exactly_content_length_in_chunks():
    """A file that grew after the fstat sends only the announced bytes; one
    that shrank closes the connection. Both in chunks, never read whole."""
    from types import SimpleNamespace
    data = os.urandom(3 * server.FILE_CHUNK + 5)
    h = SimpleNamespace(wfile=_Writes(), close_connection=False)
    server._Handler._send_file(h, io.BytesIO(data + b"grown"), len(data))
    assert b"".join(h.wfile) == data and not h.close_connection
    assert max(map(len, h.wfile)) == server.FILE_CHUNK
    h = SimpleNamespace(wfile=_Writes(), close_connection=False)
    server._Handler._send_file(h, io.BytesIO(data[:10]), len(data))
    assert b"".join(h.wfile) == data[:10] and h.close_connection


# -- client download, install script, bootstrap contract ----------------------

def _package(data: bytes = b"\x7fELF client package") -> bytes:
    from podstage import __version__
    from podstage.web import clientpkg
    path = clientpkg.DIST_DIR / clientpkg.asset_name(__version__)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return data


def _lan(monkeypatch, *ips: str) -> None:
    monkeypatch.setattr(server.runtime, "lan_ips", lambda: list(ips))
    server._hosts_cache_clear()


def test_invite_client_download_names_host_and_code(srv, monkeypatch):
    _lan(monkeypatch, "192.168.1.50")
    data = _package()
    code = auth.create_invite()["code"]
    st, h, body = srv.call("GET", f"/i/{code.lower()}/client", headers={"Host": "192.168.1.50:47800"})
    assert st == 200 and body == data
    assert h["Content-Disposition"] == f'attachment; filename="podstage-client_192.168.1.50_47800_{code}.AppImage"'
    assert h["Cache-Control"] == "no-store" and h["Content-Type"] == "application/octet-stream"
    # The download spends nothing: the client signs in with the code.
    assert auth.redeem(code, "steamdeck")


def test_invite_client_download_refuses_a_dead_code(srv):
    _package()
    assert srv.call("GET", "/i/ABCDEF/client")[0] == 404           # no invite
    for bad in ("abc", "ABCDEFG", "ABC-EF"):
        auth.create_invite()
        assert srv.call("GET", f"/i/{bad}/client")[0] == 404
    expired = auth.create_invite(now=1000)["code"]
    assert srv.call("GET", f"/i/{expired}/client")[0] == 404
    code = auth.create_invite()["code"]
    wrong = "ZZZZZZ" if code != "ZZZZZZ" else "YYYYYY"
    for _ in range(auth.MAX_TRIES):
        assert srv.call("GET", f"/i/{wrong}/client")[0] == 404
    # Each wrong code spent a try: the live code is burned.
    assert srv.call("GET", f"/i/{code}/client")[0] == 404
    with pytest.raises(auth.AuthError):
        auth.redeem(code, "steamdeck")


def test_invite_client_download_without_a_package_keeps_the_invite(srv):
    code = auth.create_invite()["code"]
    st, _, body = srv.call("GET", f"/i/{code}/client")
    assert st == 404 and body["error"]["code"] == "no_client_package"
    assert auth.redeem(code, "steamdeck")


def test_plain_client_route(srv):
    assert srv.call("GET", "/client")[2]["error"]["code"] == "no_client_package"
    data = _package()
    st, h, body = srv.call("GET", "/client")
    assert st == 200 and body == data
    assert h["Content-Disposition"] == 'attachment; filename="podstage-client.AppImage"'


@pytest.mark.parametrize("make", ["none", "expired", "malformed", "used"])
def test_install_script_for_a_dead_code_exits_1(srv, tmp_path, make):
    code = "ABCDEF"
    if make == "expired":
        code = auth.create_invite(now=1000)["code"]
    elif make == "malformed":
        code = "abc"
    elif make == "used":
        code = auth.create_invite()["code"]
        auth.redeem(code, "steamdeck")
    st, h, body = srv.call("GET", f"/i/{code}/install.sh")
    text = body.decode()
    assert st == 200 and h["Content-Type"].startswith("text/x-shellscript")
    assert h["Cache-Control"] == "no-store"
    assert "exit 1" in text and code not in text and "curl" not in text
    script = tmp_path / "install.sh"
    script.write_text(text)
    run = subprocess.run(["sh", str(script)], capture_output=True, text=True, check=False, timeout=10)
    assert run.returncode == 1 and run.stdout == ""
    assert run.stderr.strip() == ("podstage: this invite code expired or was used. "
                                  "Create a new invite on the host (Add device).")


def test_bootstrap_contract_for_09_clients(srv):
    """What every 0.9.x client reads to update itself, without a token:
    ``hello`` with ``product``, ``version``, ``api`` and
    ``client{version, sha256, size}`` (``selfupdate.decide``), and the
    package at ``/client/podstage.AppImage`` (``selfupdate.PACKAGE_PATH``)
    whose size and sha256 match. The 0.10 API break must keep both, or
    installed clients can never update to it."""
    import hashlib

    from podstage import __version__
    from podstage.client import selfupdate
    data = _package(os.urandom(4096))
    st, _, hello = srv.call("GET", "/api/v1/hello")
    assert st == 200 and hello["product"] == "podstage" and hello["version"] == __version__
    assert isinstance(hello["api"], int)
    assert hello["client"] == {"version": __version__, "sha256": hashlib.sha256(data).hexdigest(),
                               "size": len(data)}
    assert selfupdate.PACKAGE_PATH == "/client/podstage.AppImage"
    st, _, body = srv.call("GET", selfupdate.PACKAGE_PATH)
    assert st == 200 and len(body) == hello["client"]["size"]
    assert hashlib.sha256(body).hexdigest() == hello["client"]["sha256"]
    # 0.9.3 clients ask for access without a code when hello announces it;
    # both request routes answer without a token.
    assert hello["access_requests"] is True
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    assert st == 200 and set(req) >= {"id", "poll", "check"}
    st, _, got = srv.call("POST", "/api/v1/auth/request/poll", body={"id": req["id"], "poll": req["poll"]})
    assert st == 200 and got == {"state": "pending"}
    st, _, got = srv.call("POST", "/api/v1/auth/request/cancel", body={"id": req["id"], "poll": req["poll"]})
    assert st == 200 and got == {}


# -- access requests -----------------------------------------------------------

def _device_token(name: str = "phone") -> str:
    return auth.redeem(auth.create_invite()["code"], name)


def _bearer(tok: str) -> dict:
    return {"Authorization": f"Bearer {tok}"}


def test_access_request_routes_open_and_authenticated(srv):
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    assert st == 200 and set(req) == {"id", "poll", "check"}
    st, _, got = srv.call("POST", "/api/v1/auth/request/poll", body={"id": req["id"], "poll": "x"})
    assert st == 200 and got == {"state": "unknown"}
    for method, path in [("GET", "/api/v1/auth/requests"),
                         ("POST", f"/api/v1/auth/requests/{req['id']}/allow"),
                         ("POST", f"/api/v1/auth/requests/{req['id']}/deny")]:
        st, _, body = srv.call(method, path, body={} if method == "POST" else None)
        assert st == 401 and body["error"]["code"] == "unauthorized"
    assert [r["id"] for r in auth.pending_requests()] == [req["id"]]


def test_access_request_route_refusals(srv):
    st, _, body = srv.call("POST", "/api/v1/auth/request", body={"device": 7})
    assert st == 403 and body["error"]["code"] == "bad_device"
    other = auth.request_access("notebook", "192.0.2.21")
    st, _, body = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    assert st == 409 and body["error"]["code"] == "request_pending"
    auth.deny_request(other["id"])
    assert srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})[0] == 200
    auth.deny_request(auth.pending_requests()[0]["id"])
    st, _, body = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    assert st == 429 and body["error"]["code"] == "too_many"      # same address, 127.0.0.1
    st, _, body = srv.call("POST", "/api/v1/auth/request/poll", body={"id": 1, "poll": []})
    assert st == 200 and body == {"state": "unknown"}


def test_access_request_routes_full_round_trip(srv, monkeypatch):
    import logging
    lines: list[str] = []

    class _List(logging.Handler):
        def emit(self, record):
            lines.append(record.getMessage())

    logger = logging.getLogger("podstage.web")
    handler = _List(logging.DEBUG)
    monkeypatch.setattr(logger, "level", logging.DEBUG)
    logger.addHandler(handler)
    try:
        host = _bearer(_device_token("phone"))
        st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
        assert st == 200
        st, _, listed = srv.call("GET", "/api/v1/auth/requests", headers=host)
        assert st == 200 and listed == {"enabled": True, "requests": [
            {"id": req["id"], "name": "steamdeck", "address": "127.0.0.1",
             "created": listed["requests"][0]["created"], "check": req["check"]}]}
        st, _, _ = srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})
        assert st == 200
        poll = {"id": req["id"], "poll": req["poll"]}
        st, h, got = srv.call("POST", "/api/v1/auth/request/poll", body=poll)
        assert st == 200 and got["state"] == "allowed" and "Location" not in h
        assert srv.call("GET", "/api/v1/state", headers=_bearer(got["token"]))[0] == 200
        assert srv.call("POST", "/api/v1/auth/request/poll", body=poll)[2] == {"state": "unknown"}
        st, _, _ = srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})
        assert st == 404
    finally:
        logger.removeHandler(handler)
    assert lines and not [x for x in lines if req["poll"] in x or got["token"] in x]


def test_access_request_poll_with_cookie_keeps_the_token_out_of_the_body(srv):
    """A browser polls with ``cookie: true``: the token leaves in the
    HttpOnly cookie only, once; a second poll answers as without it."""
    host = _bearer(_device_token("phone"))
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    poll = {"id": req["id"], "poll": req["poll"], "cookie": True}
    st, h, got = srv.call("POST", "/api/v1/auth/request/poll", body=poll)
    assert st == 200 and got == {"state": "pending"} and "Set-Cookie" not in h
    assert srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})[0] == 200
    st, h, got = srv.call("POST", "/api/v1/auth/request/poll", body=poll)
    assert st == 200 and got == {"state": "allowed"} and "Location" not in h
    cookie = h["Set-Cookie"]
    assert cookie.startswith(f"{auth.COOKIE}=") and "HttpOnly" in cookie
    token = cookie.split(";", 1)[0].split("=", 1)[1]
    assert srv.call("GET", "/api/v1/state", headers={"Cookie": f"{auth.COOKIE}={token}"})[0] == 200
    st, h, got = srv.call("POST", "/api/v1/auth/request/poll", body=poll)
    assert st == 200 and got == {"state": "unknown"} and "Set-Cookie" not in h


def test_cookie_poll_is_refused_cross_site_and_logs_no_secret(srv, monkeypatch):
    """The cookie-setting poll rests on the generic body guard: a foreign
    Origin answers 403, a form type 415, neither sets a cookie or uses up
    the pickup. No log line carries the poll secret or the token."""
    import logging
    lines: list[str] = []

    class _List(logging.Handler):
        def emit(self, record):
            lines.append(record.getMessage())

    logger = logging.getLogger("podstage.web")
    handler = _List(logging.DEBUG)
    monkeypatch.setattr(logger, "level", logging.DEBUG)
    logger.addHandler(handler)
    try:
        host = _bearer(_device_token("phone"))
        st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
        srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})
        poll = {"id": req["id"], "poll": req["poll"], "cookie": True}
        st, h, _ = srv.call("POST", "/api/v1/auth/request/poll", body=poll,
                            headers={"Origin": "http://evil.example"})
        assert st == 403 and "Set-Cookie" not in h
        st, h, _ = srv.call("POST", "/api/v1/auth/request/poll",
                            raw=json.dumps(poll).encode(), headers={"Content-Type": "text/plain"})
        assert st == 415 and "Set-Cookie" not in h
        st, h, got = srv.call("POST", "/api/v1/auth/request/poll", body=poll)
        assert st == 200 and got == {"state": "allowed"}
        token = h["Set-Cookie"].split(";", 1)[0].split("=", 1)[1]
    finally:
        logger.removeHandler(handler)
    assert lines and not [x for x in lines if req["poll"] in x or token in x]


def test_access_request_poll_without_cookie_flag_sets_no_cookie(srv):
    host = _bearer(_device_token("phone"))
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})
    for flag in ({}, {"cookie": False}, {"cookie": "yes"}):
        st, h, got = srv.call("POST", "/api/v1/auth/request/poll",
                              body={"id": req["id"], "poll": "x", **flag})
        assert got == {"state": "unknown"} and "Set-Cookie" not in h
    st, h, got = srv.call("POST", "/api/v1/auth/request/poll",
                          body={"id": req["id"], "poll": req["poll"], "cookie": "yes"})
    assert st == 200 and set(got) == {"state", "token"} and "Set-Cookie" not in h


def test_access_request_denied_poll_with_cookie_sets_no_cookie(srv):
    host = _bearer(_device_token("phone"))
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    srv.call("POST", f"/api/v1/auth/requests/{req['id']}/deny", headers=host, body={})
    st, h, got = srv.call("POST", "/api/v1/auth/request/poll",
                          body={"id": req["id"], "poll": req["poll"], "cookie": True})
    assert st == 200 and got == {"state": "denied"} and "Set-Cookie" not in h


def test_access_request_deny_route(srv):
    host = _bearer(_device_token("phone"))
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    assert srv.call("POST", f"/api/v1/auth/requests/{req['id']}/deny", headers=host, body={})[0] == 200
    assert srv.call("POST", f"/api/v1/auth/requests/{req['id']}/deny", headers=host, body={})[0] == 404
    st, _, got = srv.call("POST", "/api/v1/auth/request/poll", body={"id": req["id"], "poll": req["poll"]})
    assert st == 200 and got == {"state": "denied"} and [d["name"] for d in auth.devices()] == ["phone"]


def test_access_request_refused_when_off(srv):
    from podstage import config
    config.CONFIG_FILE.write_text("[web]\naccess_requests = false\n")
    st, _, body = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    assert (st, body["error"]["code"]) == (403, "requests_off")
    assert not (auth.WEB_DIR / "requests.json").exists()


def test_access_request_listing_hides_requests_when_off(srv):
    """Switched off, no surface offers a request filed before: the listing
    is empty and says so; allow by id still works (CLI)."""
    from podstage import config
    host = _bearer(_device_token("phone"))
    req = auth.request_access("steamdeck", "192.0.2.20")
    config.CONFIG_FILE.write_text("[web]\naccess_requests = false\n")
    st, _, listed = srv.call("GET", "/api/v1/auth/requests", headers=host)
    assert st == 200 and listed == {"enabled": False, "requests": []}
    assert [r["id"] for r in auth.pending_requests()] == [req["id"]]


def test_access_request_cancel_route(srv):
    """Open; the poll secret proves the caller made the request. A wrong
    secret, an unknown id and a malformed body answer the same and remove
    nothing."""
    host = _bearer(_device_token("phone"))
    st, _, req = srv.call("POST", "/api/v1/auth/request", body={"device": "steamdeck"})
    for body in ({"id": req["id"], "poll": "wrong"}, {"id": "nope", "poll": req["poll"]},
                 {"id": 1, "poll": None}):
        st, _, got = srv.call("POST", "/api/v1/auth/request/cancel", body=body)
        assert st == 200 and got == {}
    assert srv.call("GET", "/api/v1/auth/requests", headers=host)[2]["requests"] != []
    st, _, got = srv.call("POST", "/api/v1/auth/request/cancel", body={"id": req["id"], "poll": req["poll"]})
    assert st == 200 and got == {}
    assert srv.call("GET", "/api/v1/auth/requests", headers=host)[2]["requests"] == []
    assert srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})[0] == 404


def test_allow_route_refused_when_off(srv):
    from podstage import config
    host = _bearer(_device_token("phone"))
    req = auth.request_access("steamdeck", "192.0.2.20")
    config.CONFIG_FILE.write_text("[web]\naccess_requests = false\n")
    st, _, body = srv.call("POST", f"/api/v1/auth/requests/{req['id']}/allow", headers=host, body={})
    assert (st, body["error"]["code"]) == (403, "requests_off")
    assert auth.poll_access(req["id"], req["poll"]) == {"state": "pending"}
    assert srv.call("POST", f"/api/v1/auth/requests/{req['id']}/deny", headers=host, body={})[0] == 200


def test_hello_announces_access_requests_per_setting(srv):
    from podstage import config
    assert srv.call("GET", "/api/v1/hello")[2]["access_requests"] is True
    config.CONFIG_FILE.write_text("[web]\naccess_requests = false\n")
    assert srv.call("GET", "/api/v1/hello")[2]["access_requests"] is False
    config.CONFIG_FILE.write_text("[web]\naccess_requests = \"no\"\n")
    st, _, body = srv.call("GET", "/api/v1/hello")
    assert st == 200 and body["access_requests"] is False
