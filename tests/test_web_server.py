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
