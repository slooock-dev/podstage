"""The Deck client's first-run steps (client.setup). Client dirs and the
Steam tree live under tmp_path (conftest); no test runs flatpak, steam or
steamos-add-to-steam, and the only host reached is the loopback fixture."""

import socket
import stat
import subprocess
from pathlib import Path

import pytest

from podstage import resources
from podstage.client import moonlight, setup, shortcut, state, steaminput
from podstage.client.api import ApiError, HostApi
from podstage.web import auth, router


@pytest.fixture
def appimage(tmp_path):
    f = tmp_path / "Downloads" / "podstage-0.9.0-x86_64.AppImage"
    f.parent.mkdir()
    f.write_bytes(b"\x7fELF fake appimage")
    return f


@pytest.fixture
def account(tmp_path):
    acc = tmp_path / "userdata" / "12345"
    (acc / "config").mkdir(parents=True)
    return acc


class Recorder:
    """``run`` stand-in: records argv, answers with ``out``."""

    def __init__(self, out: str = "") -> None:
        self.argvs: list[list[str]] = []
        self.out = out

    def run(self, argv, **kw):
        self.argvs.append(list(argv))
        return subprocess.CompletedProcess(argv, 0, self.out, "")


# -- place_self ----------------------------------------------------------------

def test_place_self_copies_the_appimage_and_writes_an_executable_launcher(appimage):
    launcher = setup.place_self(appimage)
    target = state.DATA_DIR / "podstage.AppImage"
    assert launcher == state.DATA_DIR / "launch.sh"
    assert target.read_bytes() == appimage.read_bytes()
    assert stat.S_IMODE(target.stat().st_mode) == 0o755
    assert stat.S_IMODE(launcher.stat().st_mode) == 0o755
    assert launcher.read_text().startswith("#!/bin/sh")
    before = {p.name: p.stat().st_ino for p in (target, launcher)}
    assert setup.place_self(appimage) == launcher
    assert {p.name: p.stat().st_ino for p in (target, launcher)} == before


def test_place_self_takes_appimage_from_the_environment(appimage, monkeypatch):
    monkeypatch.setenv("APPIMAGE", str(appimage))
    assert setup.place_self() == state.DATA_DIR / "launch.sh"


def test_place_self_from_the_placed_file_is_a_no_op(appimage):
    setup.place_self(appimage)
    target = state.DATA_DIR / "podstage.AppImage"
    ino = target.stat().st_ino
    setup.place_self(target)
    assert target.stat().st_ino == ino


def test_place_self_without_an_appimage_raises():
    with pytest.raises(setup.SetupError) as exc:
        setup.place_self()
    assert exc.value.code == "not_appimage"
    assert not state.DATA_DIR.exists()


def test_place_self_drops_a_pending_update_marker(appimage):
    state.DATA_DIR.mkdir(parents=True)
    (state.DATA_DIR / "podstage.AppImage").write_bytes(b"older client")
    (state.DATA_DIR / "update-pending").write_text("1\n")
    setup.place_self(appimage)
    # launch.sh would otherwise put .prev back over the client just placed.
    assert not (state.DATA_DIR / "update-pending").exists()


def _steamos(tmp_path, monkeypatch):
    f = tmp_path / "os-release"
    f.write_text('ID=steamos\n')
    monkeypatch.setattr(setup, "OS_RELEASE", f)


def test_place_self_off_steamos_writes_the_menu_entry(appimage, tmp_path):
    launcher = setup.place_self(appimage)
    entry = setup.menu_entry_path()
    assert entry == state.DATA_DIR.parent / "applications" / "podstage-client.desktop"
    lines = entry.read_text().splitlines()
    assert lines[0] == "[Desktop Entry]"
    assert f'Exec="{launcher}"' in lines
    icon = state.DATA_DIR / "icon.png"
    assert f"Icon={icon}" in lines
    assert icon.read_bytes() == (resources.ROOT / "assets" / "client" / "icon.png").read_bytes()
    assert stat.S_IMODE(entry.stat().st_mode) == 0o644
    ino = entry.stat().st_ino
    setup.place_self(appimage)
    assert entry.stat().st_ino == ino


def test_place_self_on_steamos_writes_no_menu_entry(appimage, tmp_path, monkeypatch):
    _steamos(tmp_path, monkeypatch)
    setup.place_self(appimage)
    assert not setup.menu_entry_path().exists()
    assert not (state.DATA_DIR / "icon.png").exists()


@pytest.mark.parametrize("path,exec_", [
    ("/home/u/my apps/launch.sh", '"/home/u/my apps/launch.sh"'),
    ('/home/u/a"b$c`d/launch.sh', '"/home/u/a\\\\"b\\\\$c\\\\`d/launch.sh"'),
    ("/home/u/a\\b%/launch.sh", '"/home/u/a\\\\\\\\b%%/launch.sh"'),
])
def test_menu_entry_exec_quotes_the_path(path, exec_):
    assert setup._exec_arg(Path(path)) == exec_


def test_refresh_placed_replaces_the_placed_client_quietly(appimage, monkeypatch):
    setup.refresh_placed()                       # no $APPIMAGE: nothing to place
    assert not state.DATA_DIR.exists()
    setup.place_self(appimage)
    appimage.write_bytes(b"\x7fELF newer download")
    monkeypatch.setenv("APPIMAGE", str(appimage))
    setup.refresh_placed()
    assert (state.DATA_DIR / "podstage.AppImage").read_bytes() == b"\x7fELF newer download"


# -- moonlight -----------------------------------------------------------------

def test_ensure_moonlight_finds_without_installing(monkeypatch):
    monkeypatch.setattr(moonlight, "find", lambda: ["moonlight"])
    monkeypatch.setattr(moonlight, "install", lambda *a, **k: pytest.fail("installed"))
    assert setup.ensure_moonlight() == ["moonlight"]


def test_ensure_moonlight_installs_then_finds(monkeypatch):
    found = iter([None, ["flatpak", "run", moonlight.FLATPAK_ID]])
    lines: list[str] = []
    monkeypatch.setattr(moonlight, "find", lambda: next(found))

    def install(on_line=None, cancel=None):
        assert on_line is not None
        on_line("Installing 1/1")
        return moonlight.InstallResult(True, "", "Installing 1/1")
    monkeypatch.setattr(moonlight, "install", install)
    assert setup.ensure_moonlight(lines.append) == ["flatpak", "run", moonlight.FLATPAK_ID]
    assert lines == ["Installing 1/1"]


def test_ensure_moonlight_raises_when_still_missing(monkeypatch):
    monkeypatch.setattr(moonlight, "find", lambda: None)
    monkeypatch.setattr(moonlight, "install",
                        lambda on_line=None, cancel=None: moonlight.InstallResult(True, "", ""))
    with pytest.raises(setup.SetupError) as exc:
        setup.ensure_moonlight()
    assert exc.value.code == "no_moonlight"


@pytest.mark.parametrize("reason, line", [("no_flatpak", ""), ("failed", "error: no network"),
                                          ("cancelled", "Downloading 1/2")])
def test_ensure_moonlight_raises_the_install_reason(monkeypatch, reason, line):
    monkeypatch.setattr(moonlight, "find", lambda: None)
    monkeypatch.setattr(moonlight, "install",
                        lambda on_line=None, cancel=None: moonlight.InstallResult(False, reason, line))
    with pytest.raises(setup.SetupError) as exc:
        setup.ensure_moonlight()
    assert (exc.value.code, exc.value.detail) == (reason, line)


# -- paste ---------------------------------------------------------------------

def test_clean_paste_keeps_only_entry_characters():
    address = "1234567890.:-abcdefghijklmnopqrstuvwxyz"
    assert setup.clean_paste(" 192.168.1.50\n", address, 64, upper=False) == "192.168.1.50"
    assert setup.clean_paste("Steamdeck-Host", address, 64, upper=False) == "steamdeck-host"
    code = "ABCDEFGHJKMNPQRSTUVWXYZ23456789"
    assert setup.clean_paste("abc-234", code, 6, upper=True) == "ABC234"
    assert setup.clean_paste("ABCDEFGHJK", code, 6, upper=True) == "ABCDEF"
    assert setup.clean_paste("", code, 6, upper=True) == ""


@pytest.mark.parametrize("text, want", [
    ("http://192.168.1.50:47800/client", "192.168.1.50:47800"),
    (" https://steamdeck-host.local:47800/i/ABC234?x=1\n", "steamdeck-host.local:47800"),
    ("192.168.1.50:47800", "192.168.1.50:47800"),
    ("192.168.1.50", "192.168.1.50"),
    ("192.168.1.50/", "192.168.1.50"),
])
def test_address_from_paste_drops_scheme_and_path(text, want):
    assert setup.address_from_paste(text) == want


# -- sign_in -------------------------------------------------------------------

def test_sign_in_stores_host_and_a_working_token(client):
    code = auth.create_invite()["code"]
    st = setup.sign_in(f"127.0.0.1:{client.port}", code.lower(), "steamdeck")
    assert st.host == f"http://127.0.0.1:{client.port}" and st.device == "steamdeck"
    loaded = state.ClientState.load()
    assert (loaded.host, loaded.token, loaded.device) == (st.host, st.token, "steamdeck")
    assert isinstance(HostApi(st.host, st.token).state(), dict)


def test_sign_in_to_another_host_forgets_the_pairings(client):
    state.ClientState(host="http://192.0.2.10:47800", token="old", paired={"deck": True}).save()
    st = setup.sign_in(f"127.0.0.1:{client.port}", auth.create_invite()["code"], "steamdeck")
    assert st.paired == {}


def test_sign_in_refuses_a_server_that_is_not_podstage(web_server):
    other = web_server([router.Route(
        "GET", "/api/v1/hello", lambda _req: router.json_response({"product": "other"}),
        auth=False)])
    with pytest.raises(setup.SetupError) as exc:
        setup.sign_in(f"127.0.0.1:{other.port}", "ABCDEF", "steamdeck")
    assert exc.value.code == "not_podstage"
    assert state.ClientState.load().token == ""


def test_sign_in_with_a_wrong_code_raises_the_host_error(srv):
    auth.create_invite()
    with pytest.raises(ApiError) as exc:
        setup.sign_in(f"127.0.0.1:{srv.port}", "ZZZZZZ", "steamdeck")
    assert exc.value.code in ("bad_code", "no_invite")
    assert state.ClientState.load().token == ""


# -- request_access ------------------------------------------------------------

class FakeRequestApi:
    """``HostApi`` stand-in for :func:`setup.request_access`: ``polls`` are
    answered in order; an exception in it is raised."""

    def __init__(self, polls, hello=None) -> None:
        self.base = "http://192.168.1.50:47800"
        self.polls = list(polls)
        self.hello_answer = {"product": "podstage", "access_requests": True} if hello is None else hello
        self.calls: list[tuple] = []
        self.cancel_error: Exception | None = None

    def hello(self):
        return self.hello_answer

    def request_access(self, device):
        self.calls.append(("request", device))
        return {"id": "ab12cd34", "poll": "secret", "check": 42}

    def cancel_access(self, req_id, poll):
        self.calls.append(("cancel", req_id, poll))
        if self.cancel_error is not None:
            raise self.cancel_error

    def poll_access(self, req_id, poll):
        self.calls.append(("poll", req_id, poll))
        answer = self.polls.pop(0)
        if isinstance(answer, Exception):
            raise answer
        return answer


@pytest.fixture
def fake_host(monkeypatch):
    def install(*polls, hello=None):
        fake = FakeRequestApi(polls, hello)
        monkeypatch.setattr(setup, "HostApi", lambda base: fake)
        return fake
    return install


def test_request_access_polls_until_allowed(fake_host):
    fake = fake_host({"state": "pending"}, {"state": "pending"},
                     {"state": "allowed", "token": "tok-1"})
    state.ClientState(host="http://192.0.2.10:47800", token="old", paired={"deck": True}).save()
    sleeps: list[float] = []
    st = setup.request_access("192.168.1.50", " steamdeck ", sleep=sleeps.append)
    assert sleeps == [2, 2]
    assert fake.calls[0] == ("request", "steamdeck")
    assert fake.calls[1:] == [("poll", "ab12cd34", "secret")] * 3
    loaded = state.ClientState.load()
    assert (loaded.host, loaded.token, loaded.device, loaded.paired) == (
        "http://192.168.1.50:47800", "tok-1", "steamdeck", {})
    assert (st.host, st.token) == (loaded.host, loaded.token)


def test_request_access_reports_the_check_number(fake_host):
    fake = fake_host({"state": "allowed", "token": "tok-1"})
    seen: list = []
    setup.request_access("192.168.1.50", "steamdeck", sleep=lambda _s: None,
                         on_check=lambda n: seen.append((n, len(fake.calls))))
    assert seen == [(42, 1)]                  # after the request, before the first poll


@pytest.mark.parametrize(("answer", "code"), [
    ({"state": "denied"}, "denied"),
    ({"state": "expired"}, "expired"),
    ({"state": "unknown"}, "unknown"),
    ({"state": "allowed"}, "unknown"),         # no token: nothing to keep
    ({"state": "odd"}, "unknown"),
])
def test_request_access_denied_raises(fake_host, answer, code):
    fake_host({"state": "pending"}, answer)
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck", sleep=lambda _s: None)
    assert exc.value.code == code
    assert state.ClientState.load().token == ""


@pytest.mark.parametrize("hello", [
    {"product": "podstage"},
    {"product": "podstage", "access_requests": False},
    {"product": "podstage", "access_requests": "yes"},
])
def test_request_access_needs_announcement(fake_host, hello):
    fake = fake_host(hello=hello)
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck", sleep=lambda _s: None)
    assert exc.value.code == "unsupported" and fake.calls == []


def test_request_access_refuses_a_server_that_is_not_podstage(fake_host):
    fake = fake_host(hello={"product": "other", "access_requests": True})
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck")
    assert exc.value.code == "not_podstage" and fake.calls == []


def test_request_access_cancelled(fake_host):
    import threading
    cancel = threading.Event()
    fake = fake_host({"state": "pending"}, {"state": "allowed", "token": "tok-1"})
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck", cancel=cancel,
                             sleep=lambda _s: cancel.set())
    assert exc.value.code == "cancelled"
    assert fake.calls[1:] == [("poll", "ab12cd34", "secret"), ("cancel", "ab12cd34", "secret")]
    assert state.ClientState.load().token == ""


def test_request_access_cancel_is_best_effort(fake_host):
    import threading

    from podstage.client.api import HostUnreachable
    cancel = threading.Event()
    fake = fake_host({"state": "pending"})
    fake.cancel_error = HostUnreachable("gone")
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck", cancel=cancel,
                             sleep=lambda _s: cancel.set())
    assert exc.value.code == "cancelled"


def test_cancelled_request_leaves_the_host_listing(srv):
    """The real routes: Cancel removes the request on the host."""
    import threading
    cancel = threading.Event()
    seen: list = []

    def pause(_s):
        seen.append([r["name"] for r in auth.pending_requests()])
        cancel.set()
    with pytest.raises(setup.SetupError):
        setup.request_access(f"127.0.0.1:{srv.port}", "steamdeck", cancel=cancel, sleep=pause)
    assert seen == [["steamdeck"]] and auth.pending_requests() == []


def test_request_access_waits_out_a_dropped_poll(fake_host):
    from podstage.client.api import HostUnreachable
    fake_host(HostUnreachable("timed out"), {"state": "allowed", "token": "tok-1"})
    st = setup.request_access("192.168.1.50", "steamdeck", sleep=lambda _s: None)
    assert st.token == "tok-1"


class FakeClock:
    """A monotonic clock that ``sleep`` and ``spend`` move forward."""

    def __init__(self) -> None:
        self.now = 1000.0
        self.sleeps: list[float] = []

    def __call__(self) -> float:
        return self.now

    def sleep(self, seconds: float) -> None:
        self.sleeps.append(seconds)
        self.now += seconds


def test_request_access_gives_up_after_the_wait(fake_host):
    fake = fake_host(*[{"state": "pending"}] * 10)
    clock = FakeClock()
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck", wait=6, interval=2,
                             sleep=clock.sleep, clock=clock)
    assert exc.value.code == "expired" and clock.sleeps == [2, 2, 2] and len(fake.calls) == 5


def test_request_access_wait_counts_slow_polls(fake_host):
    """A poll that hangs until its timeout spends wall time: the wait ends
    by the clock, not after a number of polls."""
    from podstage.client.api import HostUnreachable
    clock = FakeClock()
    fake = fake_host(*[{"state": "pending"}] * 20)

    def slow_poll(req_id, poll):
        fake.calls.append(("poll", req_id, poll))
        clock.now += 10                     # the request timeout
        raise HostUnreachable("timed out")
    fake.poll_access = slow_poll
    with pytest.raises(setup.SetupError) as exc:
        setup.request_access("192.168.1.50", "steamdeck", wait=30, interval=2,
                             sleep=clock.sleep, clock=clock)
    assert exc.value.code == "expired"
    assert len(fake.calls) - 1 == 3                # 3 x (10 s poll + 2 s) passes 30 s


def test_takes_requests_follows_hello(srv, web_server):
    from podstage import config
    assert setup.takes_requests(f"127.0.0.1:{srv.port}") is True
    config.CONFIG_FILE.write_text("[web]\naccess_requests = false\n")
    assert setup.takes_requests(f"127.0.0.1:{srv.port}") is False
    other = web_server([router.Route(
        "GET", "/api/v1/hello",
        lambda _req: router.json_response({"product": "other", "access_requests": True}),
        auth=False)])
    assert setup.takes_requests(f"127.0.0.1:{other.port}") is False
    assert setup.takes_requests("not a host/") is False
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    assert setup.takes_requests(f"127.0.0.1:{port}") is False


def test_request_access_against_the_host(srv, monkeypatch):
    """The real routes: the host allows while the client polls."""
    def allow(_s):
        for r in auth.pending_requests():
            auth.allow_request(r["id"])
    st = setup.request_access(f"127.0.0.1:{srv.port}", "steamdeck", sleep=allow)
    assert st.token and isinstance(HostApi(st.host, st.token).hello(), dict)
    assert [d["name"] for d in auth.devices()] == ["steamdeck"]


# -- device name ---------------------------------------------------------------

@pytest.mark.parametrize("text,name", [
    ('NAME="SteamOS"\nID=steamos\nID_LIKE=arch\n', "steamdeck"),
    ('ID="steamos"\n', "steamdeck"),
    ("ID=fedora\n", "client"),
    ("", "client"),
])
def test_default_device_name_follows_os_release(tmp_path, monkeypatch, text, name):
    f = tmp_path / "os-release"
    f.write_text(text)
    monkeypatch.setattr(setup, "OS_RELEASE", f)
    assert setup.default_device_name() == name


def test_default_device_name_is_never_the_host_name(tmp_path, monkeypatch):
    monkeypatch.setattr(setup, "OS_RELEASE", tmp_path / "missing")
    assert setup.default_device_name() != socket.gethostname()
    monkeypatch.setattr(socket, "gethostname", lambda: "client-machine")
    assert setup.default_device_name() == "client"


# -- shortcut ------------------------------------------------------------------

def _layout(account):
    return str(steaminput.configset(account.parent.parent, account.name))


def test_create_shortcut_writes_every_account(account):
    out = setup.create_shortcut(lambda: pytest.fail("asked while Steam is closed"))
    assert out[str(account)] == "added"
    assert (account / "config" / "shortcuts.vdf").is_file()
    # The fixture tree has no Valve template: the layout fails.
    assert set(out) == {str(account), _layout(account)}
    assert "not found" in out[_layout(account)]


def test_create_shortcut_sets_the_layout_of_written_accounts(account, tmp_path):
    templates = tmp_path / "controller_base" / "templates"
    templates.mkdir(parents=True)
    (templates / steaminput.SOURCE).write_text(
        '"controller_mappings"\n{\n\t"group"\n\t{\n\t\t"id"\t\t"1"\n'
        '\t\t"mode"\t\t"absolute_mouse"\n'
        '\t\t"binding"\t\t"xinput_button JOYSTICK_RIGHT"\n\t}\n'
        '\t"preset"\n\t{\n\t\t"group_source_bindings"\n\t\t{\n'
        '\t\t\t"1"\t\t"right_trackpad active"\n\t\t}\n\t}\n}\n')
    broken = tmp_path / "userdata" / "222"
    (broken / "config").mkdir(parents=True)
    (broken / "config" / "shortcuts.vdf").write_bytes(b"\x00shortcuts\x00\x01")
    out = setup.create_shortcut(lambda: True)
    assert out[str(account)] == "added" and out[_layout(account)] == "added"
    # No layout for an account whose shortcut was not written.
    assert _layout(broken) not in out


def test_create_shortcut_with_steam_running_and_no_writes_nothing(account, monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: True)
    monkeypatch.setattr(shortcut, "shutdown_steam",
                        lambda *a, **k: pytest.fail("Steam closed without consent"))
    assert setup.create_shortcut(lambda: False) == {}
    assert not (account / "config" / "shortcuts.vdf").exists()
    assert not (account / "config" / "grid").exists()


def test_create_shortcut_falls_back_to_steamos_add_to_steam(account, monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: True)
    monkeypatch.setattr(shortcut, "shutdown_steam", lambda *a, **k: False)
    rec = Recorder(out="added")
    out = setup.create_shortcut(lambda: True, run=rec,
                                which=lambda name: f"/usr/bin/{name}")
    assert out == {"fallback": "added"}
    assert rec.argvs == [["/usr/bin/steamos-add-to-steam", str(state.DATA_DIR / "launch.sh")]]
    assert not (account / "config" / "shortcuts.vdf").exists()


def test_create_shortcut_without_fallback_tool_raises(account, monkeypatch):
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: True)
    monkeypatch.setattr(shortcut, "shutdown_steam", lambda *a, **k: False)
    with pytest.raises(setup.SetupError) as exc:
        setup.create_shortcut(lambda: True, run=Recorder(), which=lambda name: None)
    assert exc.value.code == "steam_running"
    assert not (account / "config" / "shortcuts.vdf").exists()


def test_create_shortcut_skips_the_steam_flatpak_without_closing_it(tmp_path, monkeypatch):
    (tmp_path / "flatpak-steam").mkdir()
    monkeypatch.setattr(shortcut, "steam_roots", list)
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: True)
    monkeypatch.setattr(shortcut, "shutdown_steam",
                        lambda *a, **k: pytest.fail("asked the Steam flatpak to close"))
    with pytest.raises(setup.SetupError) as exc:
        setup.create_shortcut(lambda: pytest.fail("asked to close the Steam flatpak"))
    assert exc.value.code == "steam_flatpak"


def test_create_shortcut_prefers_a_native_steam_next_to_the_flatpak(account, tmp_path):
    (tmp_path / "flatpak-steam").mkdir()
    assert setup.create_shortcut(lambda: True)[str(account)] == "added"


def test_create_shortcut_closes_steam_after_the_yes(account, monkeypatch):
    running = [True]
    monkeypatch.setattr(shortcut, "steam_running", lambda run=None: running[0])

    def shutdown(timeout, run=None):
        assert timeout == setup.STEAM_WAIT
        running[0] = False
        return True
    monkeypatch.setattr(shortcut, "shutdown_steam", shutdown)
    assert setup.create_shortcut(lambda: True)[str(account)] == "added"


def test_steam_present(tmp_path, monkeypatch):
    monkeypatch.setattr(shortcut, "steam_roots", list)
    assert setup.steam_present(which=lambda name: None) is False
    assert setup.steam_present(which=lambda name: "/usr/bin/steam" if name == "steam" else None)
    monkeypatch.setattr(shortcut, "steam_roots", lambda: [tmp_path / "Steam"])
    assert setup.steam_present(which=lambda name: None) is True


def test_start_steam_is_detached():
    seen = {}

    class Fake:
        def Popen(self, argv, **kw):
            seen.update(argv=argv, **kw)

    setup.start_steam(run=Fake())
    assert seen["argv"] == ["steam"] and seen["start_new_session"] is True
    assert seen["stdin"] == subprocess.DEVNULL


# -- verify --------------------------------------------------------------------

def test_verify_lists_what_the_first_gaming_mode_start_misses():
    st = state.ClientState()
    assert setup.verify(st, find=lambda: None, env={}) == ["launcher", "token", "moonlight"]
    st = state.ClientState(host="http://192.0.2.10:47800", token="t")
    assert setup.verify(st, find=lambda: ["moonlight"], env={"PODSTAGE_LAUNCHER": "1"}) == []
    assert setup.verify(st, find=lambda: ["moonlight"], env={}) == ["launcher"]


def test_verify_reads_the_saved_state_and_the_environment(monkeypatch):
    monkeypatch.delenv("PODSTAGE_LAUNCHER", raising=False)
    monkeypatch.setattr(moonlight, "find", lambda: ["moonlight"])
    assert setup.verify() == ["launcher", "token"]
    monkeypatch.setenv("PODSTAGE_LAUNCHER", "1")
    state.ClientState(host="http://192.0.2.10:47800", token="t").save()
    assert setup.verify() == []


@pytest.mark.parametrize("env,gaming", [
    ({"XDG_CURRENT_DESKTOP": "gamescope"}, True),
    ({"XDG_CURRENT_DESKTOP": "KDE"}, False),
    ({}, False),
])
def test_gaming_mode(env, gaming):
    assert setup.gaming_mode(env) is gaming


# -- arguments -----------------------------------------------------------------

def test_parse_args_prefills_host_and_code():
    ns = setup.parse_args(["--host", "192.0.2.10:47800", "--code", "ABCDEF"])
    assert (ns.host, ns.code) == ("192.0.2.10:47800", "ABCDEF")
    ns = setup.parse_args([])
    assert (ns.host, ns.code) == ("", "")



# -- start mode ----------------------------------------------------------------

SIGNED = state.ClientState(host="http://192.0.2.10:47800", token="t", device="steamdeck")
GAMING = {"XDG_CURRENT_DESKTOP": "gamescope", "PODSTAGE_LAUNCHER": "1"}


@pytest.mark.parametrize("st,kw,env,mode", [
    (SIGNED, {"host": "192.0.2.10"}, GAMING, ("assistant", [])),
    (SIGNED, {}, GAMING, ("tiles", [])),
    (state.ClientState(), {}, GAMING, ("missing", ["token"])),
    (SIGNED, {}, {"XDG_CURRENT_DESKTOP": "gamescope"}, ("missing", ["launcher"])),
    (SIGNED, {}, {"XDG_CURRENT_DESKTOP": "KDE", "PODSTAGE_LAUNCHER": "1"}, ("tiles", [])),
    (SIGNED, {}, {"XDG_CURRENT_DESKTOP": "KDE"}, ("assistant", [])),
    # Started through launch.sh: the shortcut exists, and the assistant's
    # step 4 would close the Steam that started the client.
    (state.ClientState(), {}, {"PODSTAGE_LAUNCHER": "1"}, ("missing", ["token"])),
    (state.ClientState(), {}, {"XDG_CURRENT_DESKTOP": "KDE", "PODSTAGE_LAUNCHER": "1"},
     ("missing", ["token"])),
])
def test_start_mode(st, kw, env, mode):
    assert setup.start_mode(st, find=lambda: ["moonlight"], env=env, **kw) == mode


def test_start_mode_by_hand_off_steamos_shows_the_tiles_once_placed(appimage, tmp_path,
                                                                    monkeypatch):
    desktop = {"XDG_CURRENT_DESKTOP": "KDE"}
    find = lambda: ["moonlight"]
    assert setup.start_mode(SIGNED, find=find, env=desktop) == ("assistant", [])
    setup.place_self(appimage)
    assert setup.start_mode(SIGNED, find=find, env=desktop) == ("tiles", [])
    # Something else missing, or a prefilled code: the assistant.
    assert setup.start_mode(SIGNED, find=lambda: None, env=desktop) == ("assistant", [])
    assert setup.start_mode(state.ClientState(), find=find, env=desktop) == ("assistant", [])
    assert setup.start_mode(SIGNED, code="ABCDEF", find=find, env=desktop) == ("assistant", [])
    # On SteamOS a manual start in Desktop Mode is the reinstall path.
    _steamos(tmp_path, monkeypatch)
    assert setup.start_mode(SIGNED, find=find, env=desktop) == ("assistant", [])


def test_start_mode_in_gaming_mode_names_a_missing_moonlight():
    assert setup.start_mode(SIGNED, find=lambda: None, env=GAMING) == ("missing", ["moonlight"])


# -- prefill from the download's name -------------------------------------------

_PREFILLED = ("192.168.1.50:47800", "ABC234")


@pytest.mark.parametrize("name,want", [
    ("podstage-client_192.168.1.50_47800_ABC234.AppImage", _PREFILLED),
    # Browser suffixes for a second download of the same name.
    ("podstage-client_192.168.1.50_47800_ABC234 (1).AppImage", _PREFILLED),
    ("podstage-client_192.168.1.50_47800_ABC234(2).AppImage", _PREFILLED),
    ("podstage-client_192.168.1.50_47800_ABC234-1.AppImage", _PREFILLED),
    ("podstage-client_host.local_8080_ABC234.AppImage", ("host.local:8080", "ABC234")),
    # Lower case is not a code the host names a download with.
    ("podstage-client_192.168.1.50_47800_abc234.AppImage", ("", "")),
    # 0, 1, I, L and O are outside the invite alphabet.
    ("podstage-client_192.168.1.50_47800_ABC230.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_47800_ABC231.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_47800_ABC23I.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_47800_ABC23L.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_47800_ABC23O.AppImage", ("", "")),
    ("podstage-client_my_host_47800_ABC234.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_123456_ABC234.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_0_ABC234.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_70000_ABC234.AppImage", ("", "")),
    ("podstage-client.AppImage", ("", "")),
    ("podstage.AppImage", ("", "")),
    ("podstage-0.9.3-x86_64.AppImage", ("", "")),
    ("podstage-client_192.168.1.50_47800_ABC234.AppImage.part", ("", "")),
    ("", ("", "")),
])
def test_prefill_from_file_name(name, want):
    assert setup.prefill_from_name(f"/home/deck/Downloads/{name}" if name else "") == want


def test_prefill_reads_what_the_host_names_the_download():
    from podstage.web import clientpkg
    name = clientpkg.invite_name("192.168.1.50", 47800, "ABC234")
    assert setup.prefill_from_name(f"/home/deck/Downloads/{name}") == _PREFILLED


def test_prefill_ignored_when_signed_in():
    """The downloaded file keeps its name: once signed in at that host, a
    later start of it must not open the assistant with a spent code."""
    path = "/home/deck/Downloads/podstage-client_192.168.1.50_47800_ABC234.AppImage"
    signed = state.ClientState(host="http://192.168.1.50:47800", token="t", device="steamdeck")
    assert setup.prefill(signed, path) == ("", "")
    other = state.ClientState(host="http://192.168.1.60:47800", token="t", device="steamdeck")
    assert setup.prefill(other, path) == _PREFILLED
    assert setup.prefill(state.ClientState(host="http://192.168.1.50:47800"), path) == _PREFILLED
    assert setup.prefill(state.ClientState(), path) == _PREFILLED
    assert setup.prefill(signed, "/home/deck/Downloads/podstage-client.AppImage") == ("", "")


def test_assistant_step_order():
    """Sign-in comes before Moonlight: the code must be spent before the
    flatpak download, which can outlast its 15 minutes. The wizard walking
    these steps in this order is checked by tools/client_smoke.py
    (check_assistant), where PyQt6 exists."""
    assert setup.STEPS == ("place", "host", "moonlight", "shortcut", "done")

