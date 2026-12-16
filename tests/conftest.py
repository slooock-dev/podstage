"""Shared fixtures: keep tests away from the real per-install state."""

import http.client
import json
import threading
import zlib
from pathlib import Path

import pytest

from podstage import config
from podstage.core import desktop, doctor, games, locks, log, runtime, steam, udev
from podstage.core.actions import Blocked, Blocker, FieldErrors, NotFound

# The real lookup, for the tests that exercise it over a patched home.
_REAL_HOME_LINK = games.home_link


@pytest.fixture(autouse=True)
def _outside_a_unit(monkeypatch):
    """A test run from a systemd unit (a CI runner, an agent) inherits its
    INVOCATION_ID, which wraps every spawned session process in
    ``systemd-run --scope``. A test that wants the unit path sets it."""
    monkeypatch.delenv("INVOCATION_ID", raising=False)


@pytest.fixture(autouse=True)
def _free_session_ports(monkeypatch):
    """A start probes the stream ports on this host, where the developer's
    own session may hold them. test_runtime keeps the real probe for its
    own sockets."""
    monkeypatch.setattr(runtime, "busy_ports", lambda ports: [])


@pytest.fixture(autouse=True)
def _no_session_container(monkeypatch):
    """No session container runs unless a test says so. The real probe asks
    podman, which takes seconds on a cold CI runner (a client request then
    times out) and sees the developer's own running session."""
    monkeypatch.setattr(runtime, "_container_running", lambda: False)
    monkeypatch.setattr(runtime, "_container_state", lambda: "gone")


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
    # The move target: a test moving an AppImage must not write ~/Applications.
    monkeypatch.setattr(desktop, "APPLICATIONS", tmp_path / "Applications")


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


@pytest.fixture(autouse=True)
def _tmp_x11_sockets(tmp_path, monkeypatch) -> Path:
    """The host login reads the X socket of DISPLAY; the developer's real
    /tmp/.X11-unix would make a test pass or fail by host. Absent by
    default; a test that needs a display creates it with ``X0`` in it."""
    from podstage.core.actions import sandboxes
    path = tmp_path / "x11-unix"
    monkeypatch.setattr(sandboxes, "X11_SOCKET_DIR", path)
    return path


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
def _tmp_session_state(tmp_path, monkeypatch):
    """The session lock and state file live in the user's data dir. A start
    or stop under test takes the lock and clears the state, which kills the
    publisher pids it names: both must be tmp paths."""
    monkeypatch.setattr(locks, "SESSION_LOCK", tmp_path / "runtime" / "session.lock")
    monkeypatch.setattr(locks, "JOBS_LOCK", tmp_path / "runtime" / "jobs.lock")
    monkeypatch.setattr(runtime, "STATE_FILE", tmp_path / "runtime" / "state.json")


@pytest.fixture(autouse=True)
def _tmp_web_auth(tmp_path, monkeypatch):
    """Invite and device stores in a tmp dir: a test pairing a device must
    not add it to, or revoke one from, the user's real web service."""
    from podstage.web import auth
    monkeypatch.setattr(auth, "WEB_DIR", tmp_path / "web")


@pytest.fixture(autouse=True)
def _tmp_client_state(tmp_path, monkeypatch):
    """The Deck client's config and data dirs in a tmp dir: a test saving
    the client state must not overwrite a paired client's token."""
    from podstage.client import setup, state
    monkeypatch.setattr(state, "CONFIG_DIR", tmp_path / "client-config")
    monkeypatch.setattr(state, "DATA_DIR", tmp_path / "client-data")
    monkeypatch.setattr(state, "FILE", tmp_path / "client-config" / "client.json")
    # Off SteamOS whatever the machine runs; tests that need SteamOS write one.
    monkeypatch.setattr(setup, "OS_RELEASE", tmp_path / "no-os-release")


@pytest.fixture(autouse=True)
def _tmp_client_package(tmp_path, monkeypatch):
    """The client package lookup sees tmp dirs only: a built AppImage in the
    checkout's ``dist/``, a fetched release in the user's data dir or a
    ``$APPIMAGE`` of the calling process would change what hello, the
    download route and the doctor report."""
    from podstage.web import clientpkg
    monkeypatch.setattr(clientpkg, "FETCH_DIR", tmp_path / "client-fetch")
    monkeypatch.setattr(clientpkg, "DIST_DIR", tmp_path / "client-dist")
    monkeypatch.delenv("APPIMAGE", raising=False)
    clientpkg._cache_clear()


@pytest.fixture(autouse=True)
def _no_real_steam(tmp_path, monkeypatch):
    """Steam often runs on the developer's machine: no test may see it, read
    or write its real install, or shut it down (``shutdown_steam`` returns
    before ``steam -shutdown`` while ``steam_running`` is False)."""
    from podstage.client import shortcut
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: False)
    monkeypatch.setattr(shortcut, "steam_roots", lambda: [tmp_path])
    monkeypatch.setattr(shortcut, "FLATPAK_ROOTS", (str(tmp_path / "flatpak-steam"),))


class CommandRecorder:
    """Stands in for ``service._run`` and ``service._spawn``: records each
    argv. ``reply(argv)`` answers ``_run`` (default ``(0, "")``)."""

    def __init__(self) -> None:
        self.calls: list[list[str]] = []
        self.spawned: list[list[str]] = []
        self.reply = lambda argv: (0, "")

    def run(self, cmd, timeout=15):
        self.calls.append(list(cmd))
        return self.reply(list(cmd))

    def spawn(self, argv) -> int:
        self.spawned.append(list(argv))
        return 4242


@pytest.fixture(autouse=True)
def web_service_calls(tmp_path, monkeypatch) -> CommandRecorder:
    """The user unit lives under ``tmp_path`` and systemctl, loginctl and
    avahi are recorded, never run: a test enabling the web service must not
    create, start or announce one on the developer's machine."""
    from podstage.web import service
    rec = CommandRecorder()
    monkeypatch.setattr(service, "UNIT_FILE", tmp_path / "systemd-user" / service.UNIT_NAME)
    monkeypatch.setattr(service, "SERVED_FILE", tmp_path / "web-served.json")
    monkeypatch.setattr(service, "_run", rec.run)
    monkeypatch.setattr(service, "_spawn", rec.spawn)
    return rec


@pytest.fixture(autouse=True)
def _log_to_stdout():
    """Core progress goes through the logger; attach it so ``capsys``
    assertions see it as they saw the prints. A test that needs it silent
    calls ``log.detach_stdout()``."""
    log.attach_stdout()
    yield
    log.detach_stdout()


# -- web server ----------------------------------------------------------------

class WebServer:
    """A running ``podstage.web.server`` on 127.0.0.1 and a client for it."""

    def __init__(self, httpd) -> None:
        self.httpd = httpd
        self.app = httpd.app
        self.port: int = httpd.server_address[1]

    def set_max_connections(self, n: int) -> None:
        self.httpd.max_connections = n

    def call(self, method: str, path: str, body=None, headers=None, raw: bytes | None = None):
        """``(status, headers, body)``; the body is parsed when it is JSON.
        ``body`` is sent as JSON with its content type, ``raw`` as given."""
        headers = dict(headers or {})
        data = raw
        if body is not None:
            data = json.dumps(body).encode()
            headers.setdefault("Content-Type", "application/json")
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.request(method, path, body=data, headers=headers)
            resp = conn.getresponse()
            payload = resp.read()
            got = dict(resp.getheaders())
        finally:
            conn.close()
        if got.get("Content-Type", "").startswith("application/json") and payload:
            return resp.status, got, json.loads(payload)
        return resp.status, got, payload


def _start_web(routes=None):
    from podstage.web import server
    app = server.App(routes=routes) if routes is not None else None
    httpd = server.make_server("127.0.0.1", 0, app)
    thread = threading.Thread(target=httpd.serve_forever, kwargs={"poll_interval": 0.05},
                              daemon=True)
    thread.start()
    return httpd, thread


@pytest.fixture
def web_server():
    """Factory: ``web_server(routes)`` starts a server with these routes
    (default: the server's own table) and stops it after the test."""
    from podstage.web import server
    server._hosts_cache_clear()
    running = []

    def start(routes=None) -> WebServer:
        httpd, thread = _start_web(routes)
        running.append((httpd, thread))
        return WebServer(httpd)

    yield start
    for httpd, thread in running:
        httpd.shutdown()
        httpd.server_close()
        thread.join(timeout=5)
    server._hosts_cache_clear()


@pytest.fixture
def srv(web_server):
    return web_server()


@pytest.fixture
def srv_with_echo(web_server):
    """The default routes plus ``POST /api/v1/_echo`` (no auth), which
    answers with the request's JSON object."""
    from podstage.web import router, server
    echo = router.Route("POST", "/api/v1/_echo",
                        lambda req: router.json_response(req.json()), auth=False)
    return web_server(server.default_routes() + [echo])


@pytest.fixture
def srv_with_raisers(web_server):
    """Routes raising each error type the router maps: ``/nf`` NotFound,
    ``/fe`` FieldErrors, ``/bl`` Blocked, ``/ci`` ConfigInvalid, ``/boom``
    an unexpected exception."""
    from podstage.web import router

    def raiser(exc):
        def handler(_req):
            raise exc() if callable(exc) else exc
        return handler

    table = {
        "/nf": NotFound(),
        "/fe": FieldErrors({"pin": "x"}),
        "/bl": Blocked([Blocker("busy")]),
        "/ci": config.ConfigInvalid("unexpected config shape"),
        "/boom": lambda: 1 // 0,
    }
    return web_server([router.Route("GET", path, raiser(exc), auth=False)
                       for path, exc in table.items()])


class FixedSampler:
    """Stands in for ``web.sampler.Sampler``: ``get`` returns ``snap``, no
    podman call. The developer's host may run a real session."""

    def __init__(self) -> None:
        from podstage.core import monitor
        self.snap = monitor.Snapshot(False)

    def get(self):
        return self.snap


class ApiClient(WebServer):
    """A :class:`WebServer` that sends a paired device's token as Bearer."""

    def __init__(self, httpd, token: str) -> None:
        super().__init__(httpd)
        self.token = token

    def _auth(self, headers) -> dict:
        return {"Authorization": f"Bearer {self.token}", **(headers or {})}

    def get(self, path: str, headers=None):
        return self.call("GET", path, headers=self._auth(headers))

    def post(self, path: str, body=None, headers=None):
        return self.call("POST", path, {} if body is None else body, self._auth(headers))

    def patch(self, path: str, body=None, headers=None):
        return self.call("PATCH", path, {} if body is None else body, self._auth(headers))

    def delete(self, path: str, body=None, headers=None):
        return self.call("DELETE", path, {} if body is None else body, self._auth(headers))


@pytest.fixture
def client(web_server, tmp_path, monkeypatch):
    """The default server with a paired device, a :class:`FixedSampler`
    (session not running) and a config whose sandbox root is under
    ``tmp_path``: a route loading the config moves ``SESSIONS_HOME_ROOT``
    to the file's root, which must not be the checkout's ``homes/``."""
    from podstage.web import auth
    homes = tmp_path / "homes"
    monkeypatch.setattr(config, "SESSIONS_HOME_ROOT", homes)
    config.update(lambda c: setattr(c, "sessions_home_root", str(homes)))
    running = web_server()
    running.app.sampler = FixedSampler()
    return ApiClient(running.httpd, auth.redeem(auth.create_invite()["code"], "phone"))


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
def _no_journal(monkeypatch):
    """No test reads the host journal: the developer's own session logs would
    make a pairing or bind probe pass or fail by host. A test that needs
    journal output patches ``play._run_journal`` itself."""
    from podstage.core.actions import play
    monkeypatch.setattr(play, "_run_journal", lambda args: None)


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


@pytest.fixture(autouse=True)
def _tmp_art_and_libraries(tmp_path, monkeypatch):
    """Uploaded artwork goes to a tmp dir, the folders the web may list
    never include the host Steam's real libraries (read from its
    libraryfolders.vdf), and no action reads the host Steam's shortcuts.vdf:
    a test that needs one points ``_steam_root`` at a fake Steam."""
    from podstage.core.actions import games as game_actions
    monkeypatch.setattr(config, "ART_DIR", tmp_path / "art")
    monkeypatch.setattr(game_actions, "_library_roots", list)
    monkeypatch.setattr(game_actions, "_steam_root", lambda: None)


def _png() -> bytes:
    """A 1x1 RGB PNG."""
    def chunk(kind: bytes, data: bytes) -> bytes:
        body = kind + data
        return (len(data).to_bytes(4, "big") + body
                + zlib.crc32(body).to_bytes(4, "big"))
    ihdr = (1).to_bytes(4, "big") * 2 + bytes([8, 2, 0, 0, 0])
    raw = zlib.compress(b"\x00\x00\x00\x00")
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", raw)
            + chunk(b"IEND", b""))


@pytest.fixture
def png() -> bytes:
    """A valid 1x1 PNG for artwork tests."""
    return _png()
