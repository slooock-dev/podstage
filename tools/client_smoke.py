"""Offscreen smoke test of the Deck client window. pytest runs without
PyQt6, so errors in client/ui stay green there; this builds the window
against a fake host, walks tiles, session screens, the name entry, the
overlays and the first-run assistant (stubbed steps) with key events, and
grabs frames.

    QT_QPA_PLATFORM=offscreen PYTHONPATH=src python tools/client_smoke.py

Client state and data go to a throwaway XDG tree; no host is contacted.
PS_SMOKE_SHOTS=<dir> keeps the grabbed frames.
"""

import atexit
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
# Before the podstage imports: the client dirs derive from XDG_* at import.
_HOME = tempfile.mkdtemp(prefix="podstage-client-smoke-")
atexit.register(shutil.rmtree, _HOME, True)
os.environ["XDG_CONFIG_HOME"] = f"{_HOME}/config"
os.environ["XDG_DATA_HOME"] = f"{_HOME}/data"
os.environ["PS_LANG"] = "en"

from PyQt6.QtCore import QBuffer, QByteArray, QEvent, QIODevice, QRect, Qt
from PyQt6.QtGui import QFont, QFontMetrics, QImage, QKeyEvent
from PyQt6.QtWidgets import QApplication, QLabel, QPushButton, QWidget

from podstage import __version__
from podstage.client import flow, setup, state, steaminput
from podstage.client.api import API_LEVEL, ApiError, HostUnreachable, Unauthorized
from podstage.client.state import ClientState
from podstage.client.ui import TEXT_PX, at_once
from podstage.client.ui import app as app_module
from podstage.client.ui.app import MainWindow, status_text
from podstage.client.ui.overlays import (
    Choice,
    Menu,
    Question,
    Unreachable,
    UpdatePrompt,
)
from podstage.client.ui.tiles import NAME_W, TextEntry, wrap_name
from podstage.client.ui.wizard import Assistant, MissingScreen, short_path
from podstage.ui import codes
from podstage.ui.i18n import set_language, tr

SINCE = time.time() - 2520


def _sandboxes(blocked: bool) -> list[dict]:
    other = [{"code": "other_session", "detail": "deck runs", "overridable": False}] if blocked else []
    return [
        {"name": "deck", "backend": "sunshine", "resolution": "1280x800", "dynamic_resolution": True,
         "state": "running", "mo2_window": True, "blockers": []},
        {"name": "tv", "backend": "moonshine", "resolution": "1080p60",
         "state": "blocked" if blocked else "ready", "blockers": list(other)},
        {"name": "guest", "backend": "sunshine", "resolution": "ask", "state": "blocked",
         "blockers": [{"code": "no_login", "detail": "no login", "overridable": False}, *other]},
    ]


RUNNING = {"session": {"running": True, "sandbox": "deck", "backend": "sunshine", "since": SINCE,
                       "game": {"name": "Example Game"}, "perf": {"fps": 60.2},
                       "gpu": {"util_pct": 41}, "host": {"cpu_pct": 18}},
           "sandboxes": _sandboxes(True), "jobs": []}
IDLE = {"session": {"running": False, "sandbox": None}, "sandboxes": _sandboxes(False), "jobs": []}
IDLE["sandboxes"][0]["state"] = "ready"


class FakeApi:
    """The host, for the calls the walk makes; any other call fails."""

    base = "http://192.0.2.10:47800"

    def __init__(self) -> None:
        self.current = RUNNING
        self.down = False
        self.backends: list[tuple[str, str]] = []
        self.refuse = ""
        self.version = __version__         # another one offers its client package
        self.during_stop = None            # runs while a stop job is waited for
        self.stop_error: Exception | None = None

    def hello(self) -> dict:
        if self.down:
            raise HostUnreachable(f"{self.base}: timed out")
        client = None if self.version == __version__ else {"size": 1, "sha256": "0" * 64}
        return {"product": "podstage", "version": self.version, "api": API_LEVEL,
                "auth": "invite", "host": "living-room-pc", "client": client}

    def state(self) -> dict:
        if self.down:
            raise HostUnreachable(f"{self.base}: timed out")
        return self.current

    def preview(self, sandbox: str, etag: str = ""):
        return None, ""

    def set_backend(self, sandbox: str, backend: str) -> dict:
        self.backends.append((sandbox, backend))
        if self.refuse:
            raise ApiError(422, "invalid", self.refuse)
        for s in self.current["sandboxes"]:
            if s["name"] == sandbox:
                s["backend"] = backend
        return {"name": sandbox, "backend": backend}

    def stop(self, sandbox: str) -> str:
        return "stop-job"

    def wait_job(self, job: str, timeout: float | None = None, on_update=None) -> dict:
        if self.during_stop is not None:
            self.during_stop()
        if self.stop_error is not None:
            raise self.stop_error
        return {"state": "done"}

    def __getattr__(self, name):
        raise AssertionError(f"smoke called the host's {name}")


LAYOUT = "/opt/steam/steamapps/common/Steam Controller Configs/12345/config/" + steaminput.CONFIGSET
INSTALL_ERROR = "error: Unable to load summary from remote flathub"
# A session that died right after its start (actions.play._death_detail),
# and a 100-character last log line: four rows in German at 1280 px.
DIED = ("the session container exited right after its start: 2026-12-15T22:01:02.123456Z ERROR "
        "moonshine::webserver: Failed to bind to address '0.0.0.0:48284': Address already in use")
DIED_LOG = ("[podstage] starting podstage-runtime with backend moonshine on ports 48284-48309 "
            "(sandbox stream-a)")[:100]
# A start job's log as the host writes it (core.runtime): English, long.
JOB_LOG = [("[podstage] provisioned: 71 games, 10 steam tools, 18 custom compat tools, "
            "compat default set"),
           ("[podstage] host compat mappings skipped, not installed: Proton-A-10-10, "
            "Proton-A-9-27, Proton-B-10"),
           "[podstage] 8 compat mapping(s) kept, host value not applied"]


class FakeOps:
    """The assistant's steps without effect: no file is placed, no flatpak,
    avahi, host or Steam is reached. ``fail`` names steps that fail."""

    def __init__(self, fail: tuple[str, ...] = ()) -> None:
        self.fail = fail
        self.moonlight: list[str] | None = None
        self.calls: list[str] = []
        self.signed: tuple[str, str, str] | None = None
        self.delay = 0.0
        self.requests = False            # the host's hello announces access requests
        self.request_answer: str | None = None   # a SetupError code, None: allowed
        self.during = None               # runs while a request waits, with the cancel event

    def menu_entry(self):
        return "menu" in self.fail

    def steamos(self):
        return "menu" not in self.fail

    def place_self(self):
        self.calls.append("place")
        if "place" in self.fail:
            raise setup.SetupError("not_appimage")
        return "/opt/podstage-client/launch.sh"

    def find_moonlight(self):
        self.calls.append("find")
        return self.moonlight

    def ensure_moonlight(self, on_line=None, cancel=None):
        self.calls.append("install")
        if on_line is not None:
            on_line("Installing 1/2 com.moonlight_stream.Moonlight")
        if "no_flatpak" in self.fail:
            raise setup.SetupError("no_flatpak")
        if "install" in self.fail:
            raise setup.SetupError("failed", INSTALL_ERROR)
        self.moonlight = ["moonlight"]
        return self.moonlight

    def find_hosts(self):
        self.calls.append("hosts")
        time.sleep(self.delay)
        return [{"name": "living-room-pc", "address": "192.0.2.10", "port": 47800}]

    def sign_in(self, host, code, device):
        self.calls.append("sign_in")
        if "sign_in" in self.fail:
            raise ApiError(403, "bad_code", "wrong code")
        self.signed = (host, code, device)
        return ClientState(host=f"http://{host}", token="smoke-token", device=device)

    def takes_requests(self, address):
        self.calls.append("probe")
        return self.requests

    def request_access(self, address, device, on_check, cancel):
        self.calls.append("request")
        on_check(42)
        if self.during is not None:
            self.during(cancel)
        if cancel.is_set():
            raise setup.SetupError("cancelled")
        if self.request_answer is not None:
            raise setup.SetupError(self.request_answer)
        self.signed = (address, "", device)
        return ClientState(host=f"http://{address}", token="smoke-token", device=device)

    def create_shortcut(self, ask):
        self.calls.append("shortcut")
        if "flatpak" in self.fail:
            raise setup.SetupError("steam_flatpak")
        if not ask():
            return {}
        if "shortcut" in self.fail:
            return {}
        out = {"/opt/steam/userdata/12345": "added"}
        if "vdf" in self.fail:
            out["/opt/steam/userdata/67890"] = (
                "/opt/steam/userdata/67890/config/shortcuts.vdf: does not round-trip "
                "byte-identically, left untouched")
        if "fallback" in self.fail:
            return {"fallback": ""}
        if "layout" in self.fail:
            out[LAYOUT] = "Steam is running; it would overwrite the layout on exit"
        if "kept" in self.fail:
            out[LAYOUT] = "kept"
        return out

    def steam_present(self):
        return "nosteam" not in self.fail

    def flatpak_steam(self):
        return "flatpak" in self.fail

    def start_steam(self):
        self.calls.append("steam")


def press(win: MainWindow, key: Qt.Key) -> None:
    target = QApplication.focusWidget() or win
    for kind in (QEvent.Type.KeyPress, QEvent.Type.KeyRelease):
        QApplication.sendEvent(target, QKeyEvent(kind, key, Qt.KeyboardModifier.NoModifier))
    QApplication.processEvents()


def pad(win: MainWindow, name: str) -> None:
    """A key as the pad delivers it: posted, then dispatched."""
    win.post_key(name)
    QApplication.processEvents()


def fail(text: str) -> bool:
    print(f"client smoke: FAILED ({text})")
    return False


def check_layout(root: QWidget, where: str) -> bool:
    """Text at least 24 px, no single-line text cut off, no buttons on
    top of each other."""
    QApplication.processEvents()
    ok = True
    for w in root.findChildren(QWidget):
        if not w.isVisible() or not isinstance(w, QLabel | QPushButton):
            continue
        if w is getattr(root, "version_label", None):
            continue    # small by design, checked in check_version_label
        text = w.text()
        if not text:
            continue
        px = w.font().pixelSize()
        if 0 < px < 24:
            ok = fail(f"{where}: {text!r} at {px} px")
        if isinstance(w, QLabel) and w.wordWrap():
            continue
        if w.sizeHint().width() > w.width() + 1:
            ok = fail(f"{where}: {text!r} clipped ({w.sizeHint().width()} > {w.width()})")
    buttons = [(b, b.geometry().translated(b.mapTo(root, b.rect().topLeft()) - b.pos()))
               for b in root.findChildren(QPushButton) if b.isVisible()]
    for i, (a, ra) in enumerate(buttons):
        for b, rb in buttons[i + 1:]:
            if ra.intersects(rb):
                ok = fail(f"{where}: {a.text()!r} overlaps {b.text()!r}")
    return ok


def check_version_label(win: MainWindow) -> bool:
    """The client's version sits bottom left, takes no focus and covers no
    control."""
    QApplication.processEvents()
    lab = win.version_label
    if lab.text() != f"v{__version__}" or not lab.isVisible():
        return fail(f"version label: {lab.text()!r}, visible {lab.isVisible()}")
    if lab.focusPolicy() != Qt.FocusPolicy.NoFocus:
        return fail("version label takes focus")
    box = QRect(lab.mapTo(win, lab.rect().topLeft()), lab.size())
    if box.left() > 64 or box.bottom() < win.height() - 40:
        return fail(f"version label not bottom left: {box}")
    ok = True
    for w in win.findChildren(QWidget):
        if w is lab or not w.isVisible() or w.focusPolicy() == Qt.FocusPolicy.NoFocus:
            continue
        if QRect(w.mapTo(win, w.rect().topLeft()), w.size()).intersects(box):
            ok = fail(f"version label covers {w!r}")
    return ok


def grab(win: MainWindow, name: str) -> bool:
    QApplication.processEvents()
    image = win.grab()
    if image.isNull() or (image.width(), image.height()) != (1280, 800):
        return fail(f"{name}: frame {image.width()}x{image.height()}, not 1280x800")
    shots = os.environ.get("PS_SMOKE_SHOTS")
    if shots:
        image.save(os.path.join(shots, f"client-{name}.png"))
    return True


def pointer_shown(win: MainWindow, mode: str) -> bool:
    """The pointer switch names ``mode``; only Desktop has a hint line."""
    want = tr("Pointer: {mode}", mode=tr(mode))
    hint = tr("Taps hit windows.") if mode == "Desktop" else ""
    s = win.session
    if not s.pointer_button.isVisible() or s.pointer_button.text() != want:
        return fail(f"{s.name}: pointer switch {s.pointer_button.text()!r}, not {want!r}")
    if s.pointer_hint.isVisible() != bool(hint) or s.pointer_hint.text() != hint:
        return fail(f"{s.name}: pointer hint {s.pointer_hint.text()!r}, "
                    f"shown {s.pointer_hint.isVisible()}")
    return True


def check_pointer(win: MainWindow) -> bool:
    """deck has an MO2 window game: Desktop is suggested. Up from the main
    action reaches the switch; A toggles and saves the mode."""
    ok = pointer_shown(win, "Desktop")
    pad(win, "Up")
    if QApplication.focusWidget() is not win.session.pointer_button:
        return fail(f"Up from the main action focused {QApplication.focusWidget()}")
    pad(win, "Return")
    ok = pointer_shown(win, "Games") and ok
    if win.st.pointer != {"deck": "game"} or ClientState.load().pointer != {"deck": "game"}:
        ok = fail(f"toggle saved {ClientState.load().pointer}")
    if QApplication.focusWidget() is not win.session.pointer_button:
        ok = fail("the toggle moved the focus")
    pad(win, "Return")
    ok = pointer_shown(win, "Desktop") and ok
    pad(win, "Down")
    if QApplication.focusWidget() is not win.session.main_button:
        ok = fail("Down from the switch did not return to the main action")
    return ok


LONG_NAMES = ("sandbox-steamdeck", "living-room-sandbox-for-guests-1",
              "abcdefghijklmnopqrstuvwxyz012345", "W" * 64)


def check_long_names(win: MainWindow, api: FakeApi) -> bool:
    """A tile shows the whole name, smaller or on two lines, never cut off;
    the session screen's title fits as well. Two lines hold a name of up to
    32 characters only in a narrow enough font: the limit is checked where
    the smallest step's two lines can hold it."""
    ok = True
    saved = api.current
    api.current = dict(IDLE, sandboxes=[dict(IDLE["sandboxes"][1], name=n) for n in LONG_NAMES])
    win.refresh()
    QApplication.processEvents()
    for name in LONG_NAMES:
        tile = win.tiles.tile(name)
        if tile is None:
            ok = fail(f"no tile for {name}")
            continue
        shown = tile.title.text()
        font = QFont(tile.font())
        font.setWeight(QFont.Weight.DemiBold)
        font.setPixelSize(TEXT_PX)
        two_lines = len(wrap_name(name, QFontMetrics(font), NAME_W)) <= 2
        if shown.replace("\n", "") != name or (two_lines and shown.count("\n") > 1):
            ok = fail(f"tile {name}: title {shown!r}")
        if tile.title.height() < tile.title.sizeHint().height():
            ok = fail(f"tile {name}: title squeezed to {tile.title.height()} px")
    ok = check_layout(win, "long names") and grab(win, "tiles-long-names") and ok
    win.open_session(LONG_NAMES[1])
    ok = check_layout(win, "long name session") and grab(win, "session-long-name") and ok
    api.current = saved
    win.refresh()
    win.show_tiles()
    return ok


def check_backend(win: MainWindow, api: FakeApi) -> bool:
    """Two Ups from the main action reach the backend switch; A sets the
    other backend on the host and the focus stays. The host's refusal shows;
    a running session locks the switch with the reason."""
    ok = True
    win.open_session("tv")
    QApplication.processEvents()
    s = win.session
    pad(win, "Up")
    if QApplication.focusWidget() is not s.pointer_button:
        ok = fail("Up from the main action did not reach the pointer switch")
    pad(win, "Up")
    if QApplication.focusWidget() is not s.backend_button:
        focused = QApplication.focusWidget()
        return fail(f"two Ups from the main action focused "
                    f"{focused.text() if isinstance(focused, QPushButton) else focused!r}")
    if s.backend_button.text() != tr("Backend: {name}", name="moonshine"):
        ok = fail(f"backend switch reads {s.backend_button.text()!r}")
    pad(win, "Return")
    if api.backends != [("tv", "sunshine")]:
        ok = fail(f"the switch set {api.backends}")
    if s.backend_button.text() != tr("Backend: {name}", name="sunshine"):
        ok = fail(f"after the switch it reads {s.backend_button.text()!r}")
    if QApplication.focusWidget() is not s.backend_button:
        ok = fail("the switch moved the focus")
    ok = check_layout(win, "session backend") and grab(win, "session-backend") and ok
    api.refuse = "backend: one of sunshine, moonshine"
    pad(win, "Return")
    want = tr("The host refused: {detail}", detail=api.refuse)
    if s.message.text() != want or not s.message.isVisible():
        ok = fail(f"a refused switch says {s.message.text()!r}")
    api.refuse = ""
    pad(win, "Return")                       # back to moonshine
    if api.backends[-1] != ("tv", "moonshine") or s.message.text():
        ok = fail(f"switching back gave {api.backends[-1]}, message {s.message.text()!r}")
    pad(win, "Escape")
    return ok


def check_backend_locked(win: MainWindow) -> bool:
    """deck streams: its switch names the running backend and is locked."""
    s = win.session
    want = tr("Locked while running.")
    if s.backend_button.isEnabled() or s.backend_hint.text() != want:
        return fail(f"running deck: switch enabled {s.backend_button.isEnabled()}, "
                    f"hint {s.backend_hint.text()!r}")
    return True


def check_resolutions(win: MainWindow) -> bool:
    """A sandbox that follows its client shows Auto, not its canvas."""
    ok = True
    for name, want in (("deck", tr("Auto")), ("tv", "1080p60"), ("guest", tr("chosen at start"))):
        tile = win.tiles.tile(name)
        if tile is None or tile.resolution.text() != want:
            ok = fail(f"{name} tile resolution {tile and tile.resolution.text()!r}, not {want!r}")
    win.open_session("deck")
    want = tr("Resolution: {value}", value=tr("Auto"))
    if win.session.info[1].text() != want:
        ok = fail(f"deck session resolution {win.session.info[1].text()!r}, not {want!r}")
    win.show_tiles()
    return ok


def walk(win: MainWindow, api: FakeApi) -> bool:
    ok = True
    if win.stack.currentWidget() is not win.tiles:
        return fail("start did not show the tiles")
    deck, tv = win.tiles.tile("deck"), win.tiles.tile("tv")
    if deck is None or tv is None or win.tiles.tile("guest") is None:
        return fail("tiles missing")
    if QApplication.focusWidget() is not deck:
        ok = fail(f"first tile not focused: {QApplication.focusWidget()}")
    ok = check_layout(win, "tiles") and grab(win, "tiles") and ok
    ok = check_version_label(win) and ok

    pad(win, "Right")
    if QApplication.focusWidget() is not tv:
        ok = fail("Right did not move the focus to the next tile")
    press(win, Qt.Key.Key_Left)
    pad(win, "Return")
    if win.stack.currentWidget() is not win.session or win.session.name != "deck":
        return fail("Return did not open the session screen of deck")
    if win.session.kind != "running" or win.session.main_button.text() != "Connect":
        ok = fail(f"deck: {win.session.kind} / {win.session.main_button.text()}")
    if QApplication.focusWidget() is win.session.stop_button:
        ok = fail("the hold button has the focus on entry")
    if QApplication.focusWidget() is not win.session.main_button:
        ok = fail("the main action is not the focus on entry")
    if not win.session.stop_button.isVisible():
        ok = fail("no hold button on a running session")
    # The footer names the hold (Y); the button does not say it again.
    if win.session.stop_button.text() != tr("Stop {name}", name="deck"):
        ok = fail(f"hold button reads {win.session.stop_button.text()!r}")
    pad(win, "HoldDown")
    if not win.session.stop_button.holding:
        ok = fail("Y did not start the hold")
    pad(win, "HoldUp")
    if win.session.stop_button.holding:
        ok = fail("releasing Y did not reset the hold")
    ok = check_pointer(win) and ok
    ok = check_backend_locked(win) and ok
    ok = check_layout(win, "session running") and grab(win, "session-running") and ok
    ok = check_version_label(win) and ok

    pad(win, "Escape")
    if win.stack.currentWidget() is not win.tiles or QApplication.focusWidget() is not deck:
        ok = fail("Escape did not return to the deck tile")

    # Nothing runs from here on.
    api.current = IDLE
    win.refresh()
    ok = check_resolutions(win) and ok
    ok = check_long_names(win, api) and ok
    ok = check_backend(win, api) and ok
    for name, kind, main in (("tv", "ready", "Start"), ("guest", "blocked", "Steam login")):
        win.open_session(name)
        QApplication.processEvents()
        if win.session.kind != kind or win.session.main_button.text() != main:
            ok = fail(f"{name}: {win.session.kind} / {win.session.main_button.text()}")
        if QApplication.focusWidget() is win.session.stop_button:
            ok = fail(f"{name}: hold button focused")
        if win.session.stop_button.isVisible():
            ok = fail(f"{name}: hold button on a stopped sandbox")
        if name == "tv":
            ok = pointer_shown(win, "Games") and ok
        ok = check_layout(win, f"session {name}") and grab(win, f"session-{name}") and ok
        pad(win, "Escape")
    win.open_session("guest")
    QApplication.processEvents()
    # The shared sentence; the Steam login button beside it is the fix.
    if win.session.state_text.text() != codes.blocker_text("no_login"):
        ok = fail(f"guest text {win.session.state_text.text()!r}")
    if QApplication.focusWidget() is not win.session.main_button:
        ok = fail("guest: Steam login is not the default focus")
    if not any(b.isVisible() and b.text() == "Check again" for b in win.session.secondary):
        ok = fail("guest offers no Check again")
    before = QApplication.focusWidget()
    press(win, Qt.Key.Key_Right)
    if QApplication.focusWidget() is before:
        ok = fail("Right on the guest screen did not move the focus")
    pad(win, "Escape")

    # New sandbox: arrows and A type a name.
    win.tiles.new_tile.setFocus()
    pad(win, "Return")
    if win.stack.currentWidget() is not win.name_entry:
        return fail("the new tile did not open the name entry")
    pad(win, "Right")
    pad(win, "Return")
    pad(win, "Down")
    pad(win, "Return")
    if win.name_entry.name != "bo":
        ok = fail(f"name entry typed {win.name_entry.name!r}, not 'bo'")
    ok = check_layout(win, "name entry") and grab(win, "name-entry") and ok
    pad(win, "Escape")
    if win.stack.currentWidget() is not win.tiles:
        ok = fail("Escape did not leave the name entry")

    # Overlays.
    pad(win, "Menu")
    menu = win._top()
    if not isinstance(menu, Menu):
        ok = fail("Menu did not open the menu")
    else:
        ok = check_layout(menu, "menu") and grab(win, "menu") and ok
        pad(win, "Escape")
        if win._top() is menu:
            ok = fail("Escape did not close the menu")
    api.down = True
    win.show_unreachable()
    over = win._top()
    if not isinstance(over, Unreachable) or QApplication.focusWidget() is not over.try_now:
        ok = fail("unreachable overlay without focus on Try now")
    else:
        ok = check_layout(over, "unreachable") and grab(win, "unreachable") and ok
        over.retry()                       # fails: the host stays down
        QApplication.processEvents()
        if win._top() is not over or QApplication.focusWidget() is not over.try_now:
            ok = fail(f"a failed retry moved the focus to {QApplication.focusWidget()}")
        api.down = False
        over.retry()
        QApplication.processEvents()
        if win._unreachable is not None:
            ok = fail("a retry that reached the host kept the overlay")
    win.check_version({"version": "9.9.9", "api": API_LEVEL + 1,
                       "client": {"size": 1, "sha256": "0" * 64}})
    prompt = win._top()
    if not isinstance(prompt, UpdatePrompt) or prompt.later is not None:
        ok = fail("a required update offers Later or no prompt")
    elif win.focusWidget() is not prompt.update_now:
        ok = fail("the update prompt does not focus Update now")
    else:
        ok = check_layout(prompt, "update") and grab(win, "update") and ok
        win.close_overlay(prompt)
    return more_screens(win, api) and ok


def question_buttons(win: MainWindow, key: str, count: int) -> bool:
    """Only the desktop Steam question offers Always close."""
    win._ask("tv", key, {}, lambda _answer: None)
    top = win._top()
    found = len(top.findChildren(QPushButton)) if isinstance(top, Question) else -1
    win.close_overlay(top)
    if found != count:
        return fail(f"{key} question has {found} buttons, not {count}")
    return True


def more_screens(win: MainWindow, api: FakeApi) -> bool:
    """Question, choice, PIN panel and the starting, error and returned
    states: layout only."""
    win.activateWindow()                   # offscreen drops it; frames show focus only when active
    QApplication.processEvents()
    ok = True
    answers: list = []
    win._ask("tv", "desktop_steam", {}, answers.append)
    question = win._top()
    if not isinstance(question, Question) or win.focusWidget() is not question.default_focus():
        ok = fail("the question does not focus its no-answer")
    ok = check_layout(win._top(), "question") and grab(win, "question") and ok
    ok = question_buttons(win, "desktop_steam", 3) and ok
    ok = question_buttons(win, "desktop_steam_account", 2) and ok
    win._pick(["1280x800@60", "1920x1080@60", "3840x2160@60"], answers.append)
    choice = win._top()
    if not isinstance(choice, Choice) or win.focusWidget() is not choice.default_focus():
        ok = fail("the choice does not focus its first option")
    ok = check_layout(choice, "choice") and grab(win, "choice") and ok
    for ov in list(win._overlays):
        win.close_overlay(ov)
    if answers != [False, None]:
        ok = fail(f"overlays closed unanswered gave {answers}, not [False, None]")

    starting = dict(IDLE, jobs=[{"id": "j1", "lane": "session", "kind": "start", "sandbox": "tv",
                                 "state": "running"}])
    api.current = starting
    win.refresh()
    win.open_session("tv")
    win.session.set_job({"state": "running", "log": JOB_LOG})
    if win.session.kind != "starting" or win.session.main_button.isVisible():
        ok = fail(f"tv starting: {win.session.kind}")
    ok = check_step_line(win) and ok
    ok = check_layout(win, "starting") and grab(win, "session-starting") and ok

    api.current = IDLE
    win.refresh()
    win.local["tv"] = {"error": tr("The stream did not start.")}
    win.open_session("tv")
    if win.session.kind != "error" or win.session.main_button.text() != "Try again":
        ok = fail(f"tv error: {win.session.kind} / {win.session.main_button.text()}")
    ok = check_layout(win, "error") and grab(win, "session-error") and ok
    win.local["tv"] = {}

    api.current = RUNNING
    win.refresh()
    win.local["deck"] = {"returned": True}
    win.open_session("deck")
    if win.session.kind != "returned" or win.session.main_button.text() != "Continue playing":
        ok = fail(f"deck returned: {win.session.kind} / {win.session.main_button.text()}")
    win.session.show_pin("4817")
    ok = check_layout(win, "returned + PIN") and grab(win, "session-returned-pin") and ok
    win.session.show_pin("")

    # The flow's wait for the session's first frame: Cancel ends it.
    win.local["deck"] = {"busy": True}
    win._flow_status("deck", "getting_ready", {})
    if (win.session.kind != "getting_ready" or win.session.main_button.text() != "Cancel"
            or "first start" not in win.session.message.text()):
        ok = fail(f"deck getting ready: {win.session.kind} / {win.session.main_button.text()}")
    ok = check_layout(win, "getting ready") and grab(win, "session-getting-ready") and ok
    cancel = threading.Event()
    win._flow_cancel = cancel
    win.act("deck", "cancel_wait")
    if not cancel.is_set():
        ok = fail("Cancel did not end the wait for the first frame")
    win._flow_cancel = None
    win._flow_status("deck", "connecting", {})
    if win.session.kind != "busy":
        ok = fail(f"deck after the wait: {win.session.kind}")
    win.local["deck"] = {}
    win.show_tiles()
    return ok


def check_session_questions(win: MainWindow) -> bool:
    """The desktop Steam questions on the session screen: the account
    question closes desktop Steam or starts without the taken-over games,
    the plain one starts or cancels; the seat rule offers no streamed login;
    the running session shows the desktop warning as one line. The window
    routes "leave_out" to a flow with leave_out_taken_over."""
    from podstage.client.ui.session import SessionScreen, question_code, screen_for

    scr = SessionScreen(lambda name, action: None, lambda: None)
    scr.show_sandbox("tv")

    def state(blockers=(), session=None) -> dict:
        return {"session": session or {"running": False, "sandbox": None}, "jobs": [],
                "sandboxes": [{"name": "tv", "backend": "sunshine", "resolution": "1080p60",
                               "state": "blocked", "blockers": list(blockers)}]}

    def shown() -> list:
        return [(b.property("action"), b.text()) for b in scr.secondary if not b.isHidden()]

    ok = True
    for code, main, secondary in (
            ("desktop_steam_account", "Close desktop Steam and start",
             [("leave_out", "Start without the taken-over games"), ("cancel", "Cancel")]),
            ("desktop_steam", "Close desktop Steam and start",
             [("always", "Always close"), ("cancel", "Cancel")])):
        st = state([{"code": code, "detail": "x", "overridable": True}])
        scr.update_state(st, {})
        if question_code(st["sandboxes"][0]) != code or scr.kind != "question":
            ok = fail(f"{code}: no question screen ({scr.kind})")
        if scr.main_button.text() != main or shown() != secondary:
            ok = fail(f"{code}: buttons {scr.main_button.text()!r} {shown()}")
    st = state([{"code": "seat_rule", "detail": "x", "overridable": False},
                {"code": "no_login", "detail": "x", "overridable": False}])
    if screen_for(st, st["sandboxes"][0], {}) != ("blocked", "check_again", ()):
        ok = fail(f"seat rule offers {screen_for(st, st['sandboxes'][0], {})}")
    st = state(session={"running": True, "sandbox": "tv", "since": SINCE,
                        "desktop_steam": True, "desktop_games": ["Example Game"]})
    scr.update_state(st, {})
    text = scr.state_text.text()
    if ("same account" not in text or "Example Game also runs on the desktop" not in text
            or "\n" in text):
        ok = fail(f"desktop warning {text!r}")
    scr.deleteLater()

    seen: list = []
    original = win.connect
    win.connect = lambda name, **kw: seen.append((name, kw))   # type: ignore[method-assign]
    try:
        win.act("tv", "leave_out")
    finally:
        win.connect = original   # type: ignore[method-assign]
    if seen != [("tv", {"answers": {"leave_out_taken_over": True}})]:
        ok = fail(f"leave_out routed as {seen}")
    return ok


def check_deliberate_answers(win: MainWindow, api: FakeApi) -> bool:
    """An answer that closes the desktop Steam needs a deliberate press:
    the flow's question and the session screen's question start on Cancel,
    and their yes takes no press within the settle time after it appeared
    and no key repeat. Without this, the press that opened the question (a
    second A, a double tap, a held Enter) closes the desktop Steam unasked."""
    real = time.monotonic
    later = [0.0]
    time.monotonic = lambda: real() + later[0]  # type: ignore[assignment]

    def settle() -> None:
        later[0] += 5.0

    def repeat_return() -> None:
        target = QApplication.focusWidget() or win
        QApplication.sendEvent(target, QKeyEvent(QEvent.Type.KeyPress, Qt.Key.Key_Return,
                                                 Qt.KeyboardModifier.NoModifier, "", True))
        QApplication.processEvents()

    ok = True
    try:
        answers: list = []
        win._ask("tv", "desktop_steam", {}, answers.append)
        question = win._top()
        focused = win.focusWidget()
        if not isinstance(question, Question) or not isinstance(focused, QPushButton) \
                or focused.text() != "Cancel":
            ok = fail(f"the flow's question focuses {getattr(focused, 'text', lambda: '')()!r}")
        pad(win, "Left")
        always = win.focusWidget()
        if not isinstance(always, QPushButton) or always.text() != "Always close":
            ok = fail(f"the flow's third answer reads {getattr(always, 'text', lambda: '')()!r}")
        pad(win, "Left")
        yes = win.focusWidget()
        if not isinstance(yes, QPushButton) or yes.text() != "Close desktop Steam and start":
            ok = fail(f"the flow's yes reads {getattr(yes, 'text', lambda: '')()!r}")
        pad(win, "Return")
        if answers:
            ok = fail(f"a press right after the question opened answered {answers}")
        settle()
        repeat_return()
        if answers:
            ok = fail(f"a key repeat answered the question {answers}")
        pad(win, "Return")
        if answers != [True]:
            ok = fail(f"a fresh press after the settle time answered {answers}")
        for ov in list(win._overlays):
            win.close_overlay(ov)

        seen: list = []
        original = win.connect
        win.connect = lambda name, **kw: seen.append((name, kw))   # type: ignore[method-assign]
        blocked = {"session": {"running": False, "sandbox": None}, "jobs": [],
                   "sandboxes": [dict(IDLE["sandboxes"][1], state="blocked", blockers=[
                       {"code": "desktop_steam", "detail": "x", "overridable": True}])]}
        api.current = blocked
        try:
            win.refresh()
            win.open_session("tv")
            focused = win.focusWidget()
            if win.session.kind != "question" or not isinstance(focused, QPushButton) \
                    or focused.text() != "Cancel":
                ok = fail(f"the question screen focuses {getattr(focused, 'text', lambda: '')()!r}")
            if win.session.main_button.text() != "Close desktop Steam and start":
                ok = fail(f"the question screen's yes reads {win.session.main_button.text()!r}")
            win.session.main_button.click()          # the second tap of a double tap
            pad(win, "Left")
            pad(win, "Left")                         # Always close sits between
            pad(win, "Return")
            if seen:
                ok = fail(f"the question screen started within the settle time: {seen}")
            settle()
            if win.focusWidget() is win.session.main_button:
                repeat_return()
            if seen:
                ok = fail(f"a key repeat started from the question screen: {seen}")
            pad(win, "Return")
            if seen != [("tv", {"confirmed": {"desktop_steam"}})]:
                ok = fail(f"a fresh press on the question screen gave {seen}")

            # "Always close" confirms and makes the flow's ask answer ALWAYS.
            seen.clear()
            always = next((b for b in win.session.secondary
                           if b.isVisible() and b.text() == "Always close"), None)
            if always is None:
                ok = fail("the question screen offers no Always close")
            else:
                settle()
                always.click()
                if seen != [("tv", {"confirmed": {"desktop_steam", flow.ALWAYS}})]:
                    ok = fail(f"Always close on the question screen gave {seen}")
                win._confirmed = seen[0][1]["confirmed"] if seen else set()
                asked = []
                asked.append(win._flow_ui("tv", threading.Event()).ask("desktop_steam", sandbox="tv", detail=""))
                if asked != [flow.ALWAYS]:
                    ok = fail(f"ask after Always close answered {asked}")

            # "Start anyway" forces past a Steam open on the desktop.
            seen.clear()
            api.current = dict(blocked, sandboxes=[dict(IDLE["sandboxes"][1], state="blocked", blockers=[
                {"code": "sandbox_steam_open", "detail": "x", "overridable": True}])])
            win.show_tiles()
            win.refresh()
            win.open_session("tv")
            anyway = next((b for b in win.session.secondary
                           if b.isVisible() and b.text() == "Start anyway"), None)
            if anyway is None:
                ok = fail("the blocked screen offers no Start anyway")
            else:
                anyway.click()
                anyway.setFocus()
                pad(win, "Return")
                if seen:
                    ok = fail(f"Start anyway started within the settle time: {seen}")
                settle()
                repeat_return()
                if seen:
                    ok = fail(f"a key repeat on Start anyway started: {seen}")
                pad(win, "Return")
                if seen != [("tv", {"confirmed": {"sandbox_steam_open"}})]:
                    ok = fail(f"a fresh press on Start anyway gave {seen}")
        finally:
            win.connect = original   # type: ignore[method-assign]
            api.current = IDLE
            win.refresh()
            win.show_tiles()
    finally:
        time.monotonic = real  # type: ignore[assignment]
    return ok


def check_question_released() -> bool:
    """A flow question closed by the window (the host revoked the token)
    answers no: the flow ends and Quit closes the window."""
    seen: list = []

    def connect(api, sandbox, ui, **kw):
        seen.append(ui.ask("desktop_steam", sandbox=sandbox, detail=""))
        return flow.CANCELLED

    real = flow.connect
    flow.connect = connect
    try:
        api = FakeApi()
        api.current = IDLE
        st = ClientState(host=api.base, token="smoke-token", device="steamdeck")
        win = MainWindow(st, api, background=at_once, find=lambda: ["m"])  # type: ignore[arg-type]
        win.show()
        win.start()
        QApplication.processEvents()
        win.connect("tv")
        if not wait_for(lambda: isinstance(win._top(), Question)):
            return fail("the flow's question did not show")
        win.failed(Unauthorized("sign in again with an invite code"))
        if not wait_for(lambda: win._flow is None):
            return fail("the flow still waits on a closed question")
        if seen != [False]:
            return fail(f"the closed question answered {seen}")
        win.close()
        if win.isVisible():
            return fail("Quit refused after the flow ended")
        return True
    finally:
        flow.connect = real


FAKE_MOONLIGHT = """#!/bin/sh
case "$1" in
  list) echo "Steam Big Picture"; exit 0;;
  stream)
    echo "00:00:01 - SDL Info (0): Starting input stream..."
    case "$(cat "$0.mode")" in
      linger)
        sleep 0.3
        echo "00:00:02 - Qt Critical: Connection terminated"
        echo "00:00:02 - SDL Info (0): Cleaning up platform...";;
      not_started)
        echo "00:00:01 - SDL Error (0): RTSP handshake failed: Error 110"
        echo "00:00:01 - Qt Critical: Unable to open audio device"
        echo "00:00:01 - SDL Info (0): Cleaning up platform...";;
      quit)
        sleep 1.5
        echo "00:00:03 - SDL Info (0): Cleaning up platform..."
        date +%s.%N > "$0.exited"
        exit 0;;
      slow_quit)
        sleep 1.5
        echo "00:00:03 - SDL Info (0): Cleaning up platform...";;
    esac
    exec sleep 600;;
esac
exit 2
"""


class StreamApi(FakeApi):
    """A host whose session of ``deck`` runs until ``running`` is False."""

    def __init__(self) -> None:
        super().__init__()
        self.running = True

    def state(self) -> dict:
        return RUNNING if self.running else IDLE

    def connect(self, sandbox: str) -> dict:
        return {"addresses": ["127.0.0.1"], "port": 47989, "backend": "sunshine"}


def check_stream_end() -> bool:
    """A real Moonlight child (a script) under the real flow: the window
    hides while it streams and comes back with a status however it ends:
    the host's session ended, Moonlight left behind its torn-down stream
    (its error dialog never gets the focus in Gaming Mode), with a
    termination line or one that never started, Moonlight killed. A quit
    after a long stream, also one past the grace, says nothing. A host that
    says "not running" for less than the snapshot age keeps the stream."""
    script = os.path.join(_HOME, "moonlight")
    with open(script, "w") as f:
        f.write(FAKE_MOONLIGHT)
    os.chmod(script, 0o755)
    saved = flow.STREAM_POLL_S, flow.END_GRACE_S, flow.HOST_MAX_AGE_S, flow.SHORT_RUN_S
    flow.STREAM_POLL_S, flow.END_GRACE_S, flow.HOST_MAX_AGE_S, flow.SHORT_RUN_S = 0.2, 0.5, 1.0, 1.0
    ok = True
    try:
        for mode, expect in (("host", tr("The session ended on the host.")),
                             ("linger", tr("The stream ended with an error.") + "\nConnection terminated"),
                             ("not_started", tr("The stream did not start.")
                              + "\nRTSP handshake failed: Error 110"),
                             ("quit", ""), ("slow_quit", ""), ("killed", ""), ("flaky", "")):
            ok = stream_end(script, mode, expect) and ok
    finally:
        flow.STREAM_POLL_S, flow.END_GRACE_S, flow.HOST_MAX_AGE_S, flow.SHORT_RUN_S = saved
        subprocess.run(["pkill", "-P", str(os.getpid()), "-x", "sleep"], check=False)
    return ok


def stream_end(script: str, mode: str, expect: str) -> bool:
    with open(script + ".mode", "w") as f:
        f.write(mode)
    api = StreamApi()
    st = ClientState(host=api.base, token="smoke-token", device="steamdeck")
    win = MainWindow(st, api, background=at_once, find=lambda: [script])  # type: ignore[arg-type]
    keys: list[str] = []
    shown_status = win._flow_status

    def record(name: str, key: str, v: dict) -> None:
        keys.append(key)
        shown_status(name, key, v)

    win._flow_status = record               # type: ignore[method-assign]
    win.show()
    win.start()
    win.open_session("deck")
    win.connect("deck")
    ok = True
    if not wait_for(lambda: win._flow is not None and not win.isVisible()):
        ok = fail(f"{mode}: the window did not hide for the stream")
    time.sleep(0.5)
    if mode == "flaky":
        api.running = False                 # shorter than HOST_MAX_AGE_S
        time.sleep(0.5)
        api.running = True
        if wait_for(lambda: win._flow is None or win.isVisible(), 1.5):
            ok = fail("flaky: one not-running answer stopped the stream")
    if mode == "host":
        api.running = False
    elif mode in ("killed", "flaky"):
        # The script exec'd sleep: a child of this process.
        found = subprocess.run(["pgrep", "-P", str(os.getpid()), "-x", "sleep"],
                               capture_output=True, text=True, check=False).stdout.split()
        for pid in found:
            os.kill(int(pid), signal.SIGKILL)
    if not wait_for(lambda: win._flow is None and win.isVisible(), 10.0):
        ok = fail(f"{mode}: the window did not come back after the stream")
    else:
        # A failed stream shows as the error state, an ended one as the status.
        shown = win.session.message.text() or (
            win.session.state_text.text() if win.session.kind == "error" else "")
        if shown != expect:
            ok = fail(f"{mode}: status {shown!r}, not {expect!r}")
    if mode in ("quit", "slow_quit") and "checking" in keys:
        ok = fail(f"{mode}: a long quit asked the host")
    if mode == "quit":
        # Back at once: no host check after a long quit.
        with open(script + ".exited") as f:
            elapsed = time.time() - float(f.read())
        if elapsed > 0.5:
            ok = fail(f"quit: the window came back {elapsed:.2f} s after Moonlight's exit")
    win.close()
    return ok


def wait_for(cond, seconds: float = 5.0) -> bool:
    end = time.monotonic() + seconds
    while time.monotonic() < end and not cond():
        QApplication.processEvents()
        time.sleep(0.01)
    return bool(cond())


def check_update_later() -> bool:
    """"Later" postpones the host's version for the running client only:
    nothing is stored, a restart offers it again, and the menu's "Update
    to …" runs the update in the prompt. A version whose update failed
    (``declined_versions``) gets neither the prompt nor the menu entry, and
    the menu entry says so on the tiles when the fresh hello offers nothing."""
    ok = True
    api = FakeApi()
    api.version = "9.9.9"
    st = ClientState(host=api.base, token="smoke-token", device="steamdeck")
    applied: list[str] = []

    def fake_apply(api_, hello, st_, on_progress=None, **kw):
        applied.append(str(hello.get("version")))
        raise RuntimeError("smoke stops before the install")
    real_apply, app_module.selfupdate.apply = app_module.selfupdate.apply, fake_apply
    try:
        win = new_window(st, api)
        win.start()
        QApplication.processEvents()
        prompt = win._top()
        if not isinstance(prompt, UpdatePrompt) or prompt.later is None:
            return fail("the offered update shows no prompt with Later")
        prompt.later.setFocus()
        pad(win, "Return")
        if win._top() is prompt:
            ok = fail("Later did not close the prompt")
        if st.declined_versions or ClientState.load().declined_versions:
            ok = fail(f"Later stored the version: {ClientState.load().declined_versions!r}")
        win.check_version(api.hello())
        if isinstance(win._top(), UpdatePrompt):
            ok = fail("a postponed version was offered again in the same run")

        pad(win, "Menu")
        menu = win._top()
        if not isinstance(menu, Menu) or menu.update_button is None:
            ok = fail("the menu offers no update after Later")
        else:
            if menu.update_button.text() != tr("Update to {version}", version="9.9.9"):
                ok = fail(f"menu update entry {menu.update_button.text()!r}")
            ok = check_layout(menu, "menu with update") and grab(win, "menu-update") and ok
            pad(win, "Down")
            if win.focusWidget() is not menu.update_button:
                ok = fail(f"Down from Close reached {win.focusWidget()!r}, not the update")
            pad(win, "Return")
            prompt = win._top()
            if not isinstance(prompt, UpdatePrompt) or applied != ["9.9.9"]:
                ok = fail(f"the menu entry did not run the update (applied {applied})")
            elif not prompt.note.isVisible() or "smoke stops" not in prompt.note.text():
                ok = fail(f"the failed update shows {prompt.note.text()!r}")
            else:
                win.close_overlay(prompt)
        win.close()

        restarted = new_window(st, api)
        restarted.start()
        QApplication.processEvents()
        if not isinstance(restarted._top(), UpdatePrompt):
            ok = fail("a restart did not offer the postponed version again")
        restarted.close()

        # The host went back to this version between menu and press.
        gone = new_window(st, api)
        gone.start()
        QApplication.processEvents()
        gone.close_overlay(gone._top())
        gone.open_menu()
        menu = gone._top()
        if not isinstance(menu, Menu) or menu.update_button is None:
            ok = fail("the menu offers no update before the host goes back")
        else:
            api.version = __version__
            menu.update_button.click()
            QApplication.processEvents()
            note = tr("The host has no update for this client now.")
            if gone.tiles.note.text() != note or not gone.tiles.note.isVisible():
                ok = fail(f"nothing to update shows {gone.tiles.note.text()!r}")
            api.version = "9.9.9"
        gone.close()

        st.declined_versions = ["9.9.9"]
        blocked = new_window(st, api)
        blocked.start()
        QApplication.processEvents()
        if isinstance(blocked._top(), UpdatePrompt):
            ok = fail("a failed version was offered again")
        blocked.open_menu()
        menu = blocked._top()
        if not isinstance(menu, Menu) or menu.update_button is not None:
            ok = fail("the menu offers a failed version")
        blocked.close()

        set_language("de")
        try:
            st.declined_versions = []
            de = new_window(st, api)
            de.start()
            de.close_overlay(de._top())
            de.open_menu()
            menu = de._top()
            if not isinstance(menu, Menu) or menu.update_button is None:
                ok = fail("de menu offers no update")
            else:
                if menu.update_button.text() != "Auf 9.9.9 aktualisieren":
                    ok = fail(f"de menu update entry {menu.update_button.text()!r}")
                ok = check_layout(menu, "de menu with update") and grab(de, "de-menu-update") and ok
            de.close()
        finally:
            set_language("en")
    finally:
        app_module.selfupdate.apply = real_apply
    return ok


def check_step_line(win: MainWindow) -> bool:
    """A start shows one worded step, never the host's raw log lines, and
    none once its job ended."""
    s = win.session
    want = tr("Library ready: {n} games", n=71)
    ok = True
    if not s.step_line.isVisible() or s.step_line.text() != want:
        ok = fail(f"step line {s.step_line.text()!r}, not {want!r}")
    shown = " ".join(w.text() for w in s.findChildren(QLabel) if w.isVisible())
    if "[podstage]" in shown:
        ok = fail("the session screen shows raw job log lines")
    s.set_job({"state": "running", "log": JOB_LOG[1:]})
    if s.step_line.isVisible():
        ok = fail(f"an unknown log line shows as a step: {s.step_line.text()!r}")
    s.set_job({"state": "done", "log": JOB_LOG})
    if s.step_line.isVisible():
        ok = fail("the step line outlived its job")
    s.set_job({"state": "running", "log": JOB_LOG})
    return ok


def _box(w: QWidget, root: QWidget) -> QRect:
    return QRect(w.mapTo(root, w.rect().topLeft()), w.size())


def _png() -> bytes:
    """A small valid PNG: a frame the session screen can show."""
    img = QImage(64, 40, QImage.Format.Format_RGB32)
    img.fill(0x335577)
    buf = QByteArray()
    dev = QBuffer(buf)
    dev.open(QIODevice.OpenModeFlag.WriteOnly)
    img.save(dev, "PNG")
    return bytes(buf)


def texts_below_frame(win: MainWindow, where: str) -> bool:
    """:func:`texts_below_preview` with a frame shown, the case the overlap
    guard exists for; the hidden preview has nothing to overlap."""
    s = win.session
    s.set_preview(_png())
    s._fit_texts()
    ok = True
    if not s.preview.isVisible():
        ok = fail(f"{where}: the frame did not show the preview")
    return texts_below_preview(win, where) and ok


def texts_below_preview(win: MainWindow, where: str) -> bool:
    """State text, message and step line sit below the preview (when one is
    shown), whole, in a 1280x800 frame."""
    QApplication.processEvents()
    s = win.session
    ok = grab(win, where)
    preview = _box(s.preview, win)
    for w in (s.state_text, s.message, s.step_line):
        if not w.isVisible():
            continue
        box = _box(w, win)
        if s.preview.isVisible() and (
                box.intersects(preview) or box.top() < preview.bottom()):
            ok = fail(f"{where}: {w.text()[:40]!r} at {box} meets the preview at {preview}")
        if w.height() < w.heightForWidth(w.width()):
            ok = fail(f"{where}: {w.text()[:40]!r} cut ({w.height()} < "
                      f"{w.heightForWidth(w.width())} px)")
    return ok


def check_stop_after_early_end(win: MainWindow, api: FakeApi) -> bool:
    """A start flow that ended while its status was still "starting" (a
    timeout, a lost host) leaves no settle text: a later stop keeps
    "Stopping …" through the poll, and a stop timeout says it is still
    stopping."""
    ok = True
    win.open_session("tv")
    win.local["tv"] = {"status": "starting", "message": (tr("Starting the session …"), "muted")}
    api.current = dict(IDLE, session={"running": True, "sandbox": "tv", "backend": "moonshine",
                                      "since": SINCE})
    seen: list[str] = []

    def poll() -> None:
        win.refresh()
        seen.append(win.session.message.text())
    api.during_stop = poll
    api.stop_error = TimeoutError()
    win.stop("tv")
    api.during_stop, api.stop_error = None, None
    if seen != [tr("Stopping …")]:
        ok = fail(f"a poll during the stop showed {seen}")
    want = tr("The session did not stop.") + "\n" + tr("Still stopping on the host.")
    if win.session.message.text() != want:
        ok = fail(f"stop timeout says {win.session.message.text()!r}")
    settle = tr("Checking that the session runs …")
    if (win.local["tv"].get("message") or ("",))[0] == settle:
        ok = fail("the settle text stuck in the sandbox's message")
    win.local["tv"] = {}
    win.session.set_message("")
    api.current = IDLE
    win.refresh()
    return ok


def check_session_texts(win: MainWindow, api: FakeApi) -> bool:
    """CT1: in German, a start (worded step) and a failed start (sentence,
    error, last raw log line) keep their texts off the preview."""
    starting = dict(IDLE, jobs=[{"id": "j1", "lane": "session", "kind": "start",
                                 "sandbox": "tv", "state": "running", "log": JOB_LOG}])
    api.current = starting
    win.refresh()
    win.open_session("tv")
    win._flow_status("tv", "starting", {})
    win.session.set_job(starting["jobs"][0])
    ok = texts_below_frame(win, "de-session-starting-step")
    # CT4: the host reports the session running while the start job still
    # watches it; the message follows the state label "running".
    win.local["tv"]["busy"] = True
    win._flow = SimpleNamespace(sandbox="tv")    # type: ignore[assignment]  # its live flow
    settling = dict(starting, session={"running": True, "sandbox": "tv", "backend": "moonshine",
                                       "since": SINCE})
    api.current = settling
    win.refresh()
    if (win.session.message.text() != tr("Checking that the session runs …")
            or win.session.state_label.text() != tr("running")):
        ok = fail(f"settling: {win.session.state_label.text()!r} / "
                  f"{win.session.message.text()!r}")
    ok = texts_below_frame(win, "de-session-settling") and ok
    win.local["tv"]["busy"] = False
    win._flow = None
    api.current = IDLE
    win.refresh()
    win.session.set_job(None)
    win._flow_status("tv", "start_failed", {"error": "podman run exited with status 125",
                                            "log": JOB_LOG[1][:100]})
    if win.session.kind != "ready" or not win.session.main_button.isVisible():
        ok = fail(f"tv after a failed start: {win.session.kind}")
    ok = texts_below_frame(win, "de-session-start-failed") and ok
    s = win.session
    if not s.pointer_button.isVisible() or not s.backend_button.isVisible():
        ok = fail("a three-row failure hid a switch it had room for")
    # The session died: four rows. The reason reads whole (a switch may
    # make room), the main action stays.
    win._flow_status("tv", "start_failed", {"error": DIED, "log": DIED_LOG})
    if not s.main_button.isVisible() or s.texts.height() < s._texts_need():
        ok = fail(f"died: main {s.main_button.isVisible()}, pointer {s.pointer_button.isVisible()}")
    ok = texts_below_frame(win, "de-session-start-died") and ok
    ok = check_layout(win, "de session died") and ok
    win.local["tv"] = {}
    win.session.set_message("")
    if not s.pointer_button.isVisible() or not s.backend_button.isVisible():
        ok = fail("the switches stayed hidden after the failure text went")
    return ok


def german_layout() -> bool:
    """Every screen and overlay in German: the longer texts still fit."""
    set_language("de")
    try:
        api = FakeApi()
        st = ClientState(host=api.base, token="smoke-token", device="steamdeck")
        win = MainWindow(st, api, background=at_once)   # type: ignore[arg-type]
        win.show()
        win.activateWindow()
        win.start()
        QApplication.processEvents()
        ok = check_layout(win, "de tiles") and grab(win, "de-tiles")
        win.open_session("deck")
        ok = check_layout(win, "de session") and grab(win, "de-session-running") and ok
        if win.session.pointer_button.text() != "Zeiger: Desktop":
            ok = fail(f"de pointer switch {win.session.pointer_button.text()!r}")
        ok = pointer_shown(win, "Desktop") and ok
        win.act("deck", "pointer")
        if win.session.pointer_button.text() != "Zeiger: Spiele":
            ok = fail(f"de pointer switch after the toggle {win.session.pointer_button.text()!r}")
        ok = pointer_shown(win, "Games") and ok
        ok = check_layout(win, "de session games pointer") and ok
        api.current = IDLE
        win.refresh()
        for name in ("tv", "guest"):
            win.open_session(name)
            ok = check_layout(win, f"de session {name}") and grab(win, f"de-session-{name}") and ok
        ok = check_session_texts(win, api) and ok
        ok = check_stop_after_early_end(win, api) and ok
        ok = check_layout(win, "de session texts") and ok
        win.open_name_entry()
        ok = check_layout(win, "de name entry") and grab(win, "de-name-entry") and ok
        win.show_tiles()
        win.open_menu()
        ok = check_layout(win._top(), "de menu") and grab(win, "de-menu") and ok
        win.close_overlay(win._top())
        win.check_version({"version": "9.9.9", "api": API_LEVEL,
                           "client": {"size": 1, "sha256": "0" * 64}})
        ok = check_layout(win._top(), "de update") and grab(win, "de-update") and ok
        win.close_overlay(win._top())
        win.show_unreachable()
        ok = check_layout(win._top(), "de unreachable") and grab(win, "de-unreachable") and ok
        win.close_overlay(win._top())
        win.close()
        return ok
    finally:
        set_language("en")


def check_status_texts() -> bool:
    ok = True
    for key in flow.STATUS_KEYS:
        text, _ = status_text(key, {"code": "busy", "pin": "1234", "error": "x"})
        if not text or text == key:
            ok = fail(f"status {key!r} has no text")
    return ok


def type_text(win: MainWindow, text: str) -> None:
    """Keys with text, as a keyboard or Steam's on-screen keyboard sends them."""
    for ch in text:
        target = QApplication.focusWidget() or win
        for kind in (QEvent.Type.KeyPress, QEvent.Type.KeyRelease):
            QApplication.sendEvent(target, QKeyEvent(kind, Qt.Key.Key_A, Qt.KeyboardModifier.NoModifier, ch))
    QApplication.processEvents()


def new_window(st: ClientState, api=None, ops: FakeOps | None = None) -> MainWindow:
    win = MainWindow(st, api, background=at_once, find=lambda: ["moonlight"],  # type: ignore[arg-type]
                     ops=ops)
    win.show()
    win.activateWindow()
    QApplication.processEvents()
    return win


def check_assistant(lang: str = "en") -> bool:
    """The five steps with stubbed setup: host picked from the search, code
    typed by pad and keyboard, then Moonlight installed, shortcut created.
    The sign-in comes before Moonlight (setup.STEPS)."""
    ok = True
    ops = FakeOps()
    visited: list[str] = []
    activate = Assistant._activate

    def record(self, step, panel, focus):
        if not visited or visited[-1] != step:
            visited.append(step)
        activate(self, step, panel, focus)

    Assistant._activate = record
    try:
        ok = _walk_assistant(lang, ops) and ok
    finally:
        Assistant._activate = activate
    if tuple(visited) != setup.STEPS:
        ok = fail(f"the assistant walked {tuple(visited)}, not {setup.STEPS}")
    return ok


def _walk_assistant(lang: str, ops: FakeOps) -> bool:
    ok = True
    win = new_window(ClientState(), ops=ops)
    win.start("assistant")
    QApplication.processEvents()
    a = win._top()
    if not isinstance(a, Assistant) or not a.full:
        return fail("start in assistant mode did not show the full assistant")
    if tuple(a.rows) != setup.STEPS:
        ok = fail(f"rows {tuple(a.rows)}, not {setup.STEPS}")
    if a.step != "host" or ops.calls != ["place", "hosts"]:
        return fail(f"assistant stopped at {a.step!r} after {ops.calls}")
    if QApplication.focusWidget() is not a.host_buttons[0] or not a.host_buttons[0].isVisible():
        ok = fail("the found host is not the focus")
    ok = check_layout(win, f"{lang} assistant host") and grab(win, f"{lang}-assistant-host") and ok
    pad(win, "Return")
    if a.values["address"] != "192.0.2.10:47800" or QApplication.focusWidget() is not a.field_buttons["code"]:
        ok = fail(f"picking the host gave {a.values['address']!r}, focus {QApplication.focusWidget()}")
    a.sign_in_button.click()
    if a.host_note.text() != tr("Enter the code.") or ops.signed is not None:
        ok = fail(f"sign in without a code: {a.host_note.text()!r}")
    a.field_buttons["code"].setFocus()
    pad(win, "Return")
    entry = a.pages.currentWidget()
    if not isinstance(entry, TextEntry) or QApplication.focusWidget() is not entry.first_key:
        return fail("the code field did not open its picker")
    pad(win, "Return")                     # A on the first key types "A"
    type_text(win, "bc-def")               # lower case and a dash: upper case, dash dropped
    if entry.value != "ABCDEF":
        ok = fail(f"code picker holds {entry.value!r}, not 'ABCDEF'")
    ok = check_layout(win, f"{lang} code picker") and grab(win, f"{lang}-assistant-code") and ok
    entry.done_button.click()
    if a.pages.currentWidget() is not a.main or QApplication.focusWidget() is not a.field_buttons["code"]:
        ok = fail("OK did not return to the code field")
    a.sign_in_button.click()
    if ops.signed != ("192.0.2.10:47800", "ABCDEF", setup.default_device_name()):
        ok = fail(f"signed in with {ops.signed}")
    if win.api is None or win.st.token != "smoke-token":
        ok = fail("the window did not take the new sign-in")
    if a.step != "moonlight" or ops.calls[-2:] != ["sign_in", "find"]:
        return fail(f"after sign-in: step {a.step!r} after {ops.calls}")
    if QApplication.focusWidget() is not a.work_main or a.work_main.text() != tr("Install Moonlight"):
        ok = fail("Install Moonlight is not the focus")
    ok = check_layout(win, f"{lang} assistant moonlight") and grab(win, f"{lang}-assistant-moonlight") and ok
    pad(win, "Return")
    if "install" not in ops.calls:
        ok = fail(f"Install Moonlight did not install ({ops.calls})")
    if a.step != "shortcut" or QApplication.focusWidget() is not a.create_button:
        ok = fail(f"after Moonlight: step {a.step!r}, focus {QApplication.focusWidget()}")
    ok = check_layout(win, f"{lang} assistant shortcut") and grab(win, f"{lang}-assistant-shortcut") and ok
    pad(win, "Return")
    if a.step != "done" or not a.steam_button.isVisible():
        ok = fail(f"after Create: step {a.step!r}, Start Steam again shown {a.steam_button.isVisible()}")
    if QApplication.focusWidget() is not a.close_button:
        ok = fail("Close is not the focus on the last step")
    if any(r.mark.text() != "✓" for r in a.rows.values()):
        ok = fail(f"marks {[r.mark.text() for r in a.rows.values()]}")
    if a.finish_text.text() != tr("Switch to Gaming Mode and start {name} from the library.",
                                  name="podstage"):
        ok = fail(f"finish line {a.finish_text.text()!r}")
    if not a.finish_keys.isVisible() or a.finish_keys.text() != tr("Leave a stream: L1+R1+Select+Start."):
        ok = fail(f"done step: leave line {a.finish_keys.text()!r}")
    ok = check_layout(win, f"{lang} assistant done") and grab(win, f"{lang}-assistant-done") and ok
    a.steam_button.click()
    if ops.calls[-1] != "steam" or a.steam_button.isVisible():
        ok = fail("Start Steam again did not start Steam")
    win.close()
    return ok


def check_request_access(lang: str = "en") -> bool:
    """Request access shows for a host that announces it; the waiting state
    names the number to compare and Cancel returns to the host step; a
    denial is said; an allow signs in like a code."""
    ok = True
    ops = FakeOps()
    win = new_window(ClientState(), ops=ops)
    win.start("assistant")
    a = win._top()
    if not isinstance(a, Assistant) or a.step != "host":
        return fail("the assistant did not reach the host step")
    a.host_buttons[0].click()
    if a.request_button.isVisible():
        ok = fail("Request access shown for a host that does not announce it")
    ops.requests = True
    a.host_buttons[0].click()
    if not a.request_button.isVisible() or ops.calls[-1] != "probe":
        return fail(f"Request access hidden for an announcing host ({ops.calls})")
    seen: dict = {}

    def waiting(cancel) -> None:
        QApplication.processEvents()          # the number arrives through the bridge
        seen["note"] = a.host_note.text()
        seen["check"] = a.check_note.text() if a.check_note.isVisible() else ""
        seen["buttons"] = (a.sign_in_button.isVisible(), a.request_button.isVisible(),
                           a.cancel_request_button.isVisible())
        seen["focus"] = QApplication.focusWidget() is a.cancel_request_button
        seen["layout"] = (check_layout(win, f"{lang} request waiting")
                          and grab(win, f"{lang}-assistant-request"))
        a.cancel_request_button.click()
        seen["cancelled"] = cancel.is_set()

    ops.during = waiting
    a.request_button.click()
    if seen.get("note") != tr("Waiting for approval on the host …"):
        ok = fail(f"waiting note {seen.get('note')!r}")
    if seen.get("check") != tr("Compare on the host: {check}", check=42):
        ok = fail(f"waiting state shows {seen.get('check')!r}, not the number")
    if seen.get("buttons") != (False, False, True) or not seen.get("focus"):
        ok = fail(f"waiting buttons {seen.get('buttons')}, Cancel focused {seen.get('focus')}")
    ok = bool(seen.get("layout")) and ok
    if not seen.get("cancelled"):
        ok = fail("Cancel did not end the request")
    if (a.step != "host" or not a.sign_in_button.isVisible() or not a.request_button.isVisible()
            or a.cancel_request_button.isVisible() or a.check_note.isVisible() or a.host_note.text()):
        ok = fail(f"after Cancel: step {a.step!r}, note {a.host_note.text()!r}")
    ops.during = None
    ops.request_answer = "denied"
    a.request_button.click()
    if a.host_note.text() != tr("Access denied on the host.") or a.step != "host":
        ok = fail(f"denial shows {a.host_note.text()!r}")
    ops.request_answer = None
    a.request_button.click()
    if ops.signed != ("192.0.2.10:47800", "", setup.default_device_name()):
        ok = fail(f"request signed in with {ops.signed}")
    if a.step != "moonlight" or win.st.token != "smoke-token":
        ok = fail(f"after the allow: step {a.step!r}, token {win.st.token!r}")
    win.close()
    return ok


def check_assistant_errors() -> bool:
    ok = True
    win = new_window(ClientState(), ops=FakeOps(fail=("place",)))
    win.start("assistant")
    a = win._top()
    if not isinstance(a, Assistant) or a.step != "place" or a.work_main.text() != tr("Try again"):
        return fail("a failed placing shows no Try again")
    ok = check_layout(win, "assistant place error") and grab(win, "assistant-place-error") and ok
    win.close()

    ops = FakeOps(fail=("sign_in", "shortcut"))
    ops.moonlight = ["moonlight"]
    win = new_window(ClientState(), ops=ops)
    win.start("assistant", [], "192.0.2.10:47800", "abcdef")
    a = win._top()
    if not isinstance(a, Assistant) or a.step != "host" or a.values["code"] != "ABCDEF":
        return fail("install.sh's host and code did not prefill the host step")
    if QApplication.focusWidget() is not a.sign_in_button:
        ok = fail("address, code and device filled: the focus is not on Sign in")
    a.sign_in_button.click()
    if a.host_note.text() != tr("Wrong code.") or a.step != "host":
        ok = fail(f"wrong code note {a.host_note.text()!r}")
    ok = check_layout(win, "assistant wrong code") and grab(win, "assistant-wrong-code") and ok
    ops.fail = ("shortcut",)
    a.sign_in_button.click()
    a.create_button.click()
    if a.step != "shortcut" or not a.shortcut_note.isVisible() or not a.steam_button.isVisible():
        ok = fail("no Steam account: no note or no Start Steam again")
    ok = check_layout(win, "assistant no account") and grab(win, "assistant-no-account") and ok
    ops.fail = ("layout",)
    a.create_button.click()
    hint = tr("Steam Input: set {name}'s right trackpad to As mouse.", name="podstage")
    if a.step != "done" or not a.finish_note.isVisible() or hint not in a.finish_note.text():
        ok = fail(f"a failed layout: step {a.step!r}, note {a.finish_note.text()!r}")
    ok = check_layout(win, "assistant layout hint") and grab(win, "assistant-layout-hint") and ok
    for fail_, want in (
            ("kept", tr("Your Steam Input layout was kept: set its right trackpad to As mouse.")),
            # One account's shortcuts.vdf failed: a short sentence, the path to stderr.
            ("vdf", tr("Steam account {account}: shortcuts.vdf left untouched.",
                       account="67890")),
            # steamos-add-to-steam: no layout, the entry is named after launch.sh.
            ("fallback", tr("Steam lists the shortcut as {name}.", name="launch.sh") + "\n"
             + tr("Steam Input: set {name}'s right trackpad to As mouse.", name="launch.sh"))):
        ops.fail = (fail_,)
        a.enter_shortcut()
        a.create_button.click()
        if a.step != "done" or a.finish_note.text() != want or not a.finish_note.isVisible():
            ok = fail(f"{fail_}: step {a.step!r}, note {a.finish_note.text()!r}")
        # SteamOS. Only the fallback's entry is not named podstage.
        line = tr("Switch to Gaming Mode and start {name} from the library.",
                  name="launch.sh" if fail_ == "fallback" else "podstage")
        if a.finish_text.text() != line:
            ok = fail(f"{fail_}: finish line {a.finish_text.text()!r}")
        ok = check_layout(win, f"assistant {fail_} note") and grab(win, f"assistant-{fail_}") and ok
    # Off SteamOS: the menu entry, and the Steam flatpak skips the shortcut.
    ops.fail = ("menu", "flatpak")
    a.enter_shortcut()
    a.create_button.click()
    want = tr("Start podstage client from the application menu.")
    if a.step != "done" or a.finish_text.text() != want or a.finish_note.isVisible():
        ok = fail(f"flatpak: step {a.step!r}, finish {a.finish_text.text()!r}")
    if a.rows["shortcut"].text.text() != tr("Steam shortcut skipped: Steam runs as a flatpak"):
        ok = fail(f"flatpak: shortcut row {a.rows['shortcut'].text.text()!r}")
    ok = check_layout(win, "assistant flatpak") and grab(win, "assistant-flatpak") and ok
    ops.fail = ("menu",)
    a.enter_shortcut()
    a.create_button.click()
    want = tr("{name} is in Steam's library and the application menu.", name="podstage")
    if a.step != "done" or a.finish_text.text() != want:
        ok = fail(f"menu entry: finish {a.finish_text.text()!r}")
    ops.fail = ("menu", "fallback")
    a.enter_shortcut()
    a.create_button.click()
    want = tr("{name} is in Steam's library under Non-Steam.", name="launch.sh")
    if a.step != "done" or a.finish_text.text() != want:
        ok = fail(f"fallback off SteamOS: finish {a.finish_text.text()!r}")
    ok = check_layout(win, "assistant menu entry") and grab(win, "assistant-menu-entry") and ok
    win.close()

    win = new_window(ClientState(), ops=FakeOps(fail=("menu",)))
    win.start("assistant")
    a = win._top()
    want = tr("Client placed in {dir}, with a menu entry", dir=short_path(state.DATA_DIR))
    if not isinstance(a, Assistant) or a.rows["place"].text.text() != want:
        ok = fail("off SteamOS the place step does not name the menu entry")
    win.close()
    return ok


def _at_host(ops: FakeOps) -> tuple[MainWindow, Assistant]:
    """The full assistant at its host step, host and code filled."""
    win = new_window(ClientState(), ops=ops)
    win.start("assistant", [], "192.0.2.10:47800", "abcdef")
    a = win._top()
    assert isinstance(a, Assistant) and a.step == "host"
    return win, a


def check_enter_confirms_text_entry() -> bool:
    """A keyboard's Enter confirms a picker whatever key has the focus;
    pad A, the same key posted with PAD_KEY, types the focused key."""
    ok = True
    win, a = _at_host(FakeOps())
    a.open_entry("address")
    entry = a.entries["address"]
    entry.reset("")
    type_text(win, "192.168.1.50")
    if QApplication.focusWidget() is not entry.first_key:
        ok = fail(f"address picker focus {QApplication.focusWidget()}")
    pad(win, "Return")
    if entry.value != "192.168.1.501":
        ok = fail(f"pad A on the first key gave {entry.value!r}")
    press(win, Qt.Key.Key_Backspace)
    press(win, Qt.Key.Key_Return)
    if a.values["address"] != "192.168.1.50" or a.pages.currentWidget() is not a.main:
        ok = fail(f"Enter gave {a.values['address']!r}, picker open "
                  f"{a.pages.currentWidget() is not a.main}")
    if QApplication.focusWidget() is not a.field_buttons["address"]:
        ok = fail("Enter did not return to the address field")
    # The Enter is held: its repeats do not press the field button again.
    held = QKeyEvent(QEvent.Type.KeyPress, Qt.Key.Key_Return, Qt.KeyboardModifier.NoModifier,
                     "\r", True)
    QApplication.sendEvent(QApplication.focusWidget() or win, held)
    QApplication.processEvents()
    if a.pages.currentWidget() is not a.main:
        ok = fail("a held Enter reopened the address picker")
    # Steam's desktop layout sends pad A as an unmarked Return: without
    # keyboard typing since the entry opened, or after an arrow move, it
    # types the focused key.
    a.open_entry("address")
    entry.reset("")
    press(win, Qt.Key.Key_Return)
    if entry.value != "1" or a.pages.currentWidget() is not entry:
        ok = fail(f"unmarked Return without typing gave {entry.value!r}, picker open "
                  f"{a.pages.currentWidget() is entry}")
    type_text(win, "9")
    press(win, Qt.Key.Key_Right)
    press(win, Qt.Key.Key_Return)
    if entry.value != "192" or a.pages.currentWidget() is not entry:
        ok = fail(f"unmarked Return after an arrow gave {entry.value!r}")
    win.close()
    return ok


def check_paste_into_text_entry() -> bool:
    """Ctrl+V and the context menu paste the clipboard, cleaned like
    typed keys."""
    ok = True
    win, a = _at_host(FakeOps())
    a.open_entry("code")
    entry = a.entries["code"]
    entry.reset("")
    board = QApplication.clipboard()
    assert board is not None
    board.setText(" abc-234\n")
    target = QApplication.focusWidget() or win
    for kind in (QEvent.Type.KeyPress, QEvent.Type.KeyRelease):
        QApplication.sendEvent(target, QKeyEvent(kind, Qt.Key.Key_V,
                                                 Qt.KeyboardModifier.ControlModifier, "\x16"))
    QApplication.processEvents()
    if entry.value != "ABC234":
        ok = fail(f"Ctrl+V gave {entry.value!r}, not 'ABC234'")
    menu = entry.paste_menu()
    actions = menu.actions()
    if [x.text() for x in actions] != [tr("Paste")]:
        ok = fail(f"context menu {[x.text() for x in actions]}")
    entry.reset("XY")
    board.setText("z-789 more")
    actions[0].trigger()
    if entry.value != "XYZ789":
        ok = fail(f"menu paste after XY gave {entry.value!r}, not 'XYZ789'")
    menu.deleteLater()
    # A URL pasted into the address keeps host and port only.
    a.back()
    a.open_entry("address")
    address = a.entries["address"]
    address.reset("")
    board.setText("http://192.168.1.50:47800/client")
    address.paste()
    if address.value != "192.168.1.50:47800":
        ok = fail(f"URL paste gave {address.value!r}")
    win.close()
    return ok


def check_start_steam_hidden_without_steam(lang: str = "en") -> bool:
    """No Steam at all: the shortcut step says so and offers no *Start
    Steam again*; a Steam that appears is taken on the next press."""
    ok = True
    ops = FakeOps(fail=("nosteam",))
    ops.moonlight = ["moonlight"]
    win, a = _at_host(ops)
    a.sign_in_button.click()
    if a.step != "shortcut":
        return fail(f"no Steam: step {a.step!r}")
    if (a.shortcut_text.text() != tr("No Steam found. Install Steam, then try again.")
            or a.create_button.text() != tr("Try again") or a.steam_button.isVisible()):
        ok = fail(f"no Steam: {a.shortcut_text.text()!r} / {a.create_button.text()!r} / "
                  f"Start Steam again {a.steam_button.isVisible()}")
    ok = check_layout(win, f"{lang} assistant no Steam") and grab(win, f"{lang}-assistant-no-steam") and ok
    a.create_button.click()
    if "shortcut" in ops.calls or a.create_button.text() != tr("Try again"):
        ok = fail("Try again without Steam wrote a shortcut")
    ops.fail = ()
    a.create_button.click()
    if (a.shortcut_text.text() != tr("Steam is closed briefly for this.")
            or a.create_button.text() != tr("Create") or "shortcut" in ops.calls):
        ok = fail(f"Steam found: {a.shortcut_text.text()!r} / {a.create_button.text()!r}")
    # Steam gone again before Create, no account written: still no button.
    ops.fail = ("shortcut", "nosteam")
    a.create_button.click()
    if not a.shortcut_note.isVisible() or a.steam_button.isVisible():
        ok = fail(f"failed write without Steam: Start Steam again {a.steam_button.isVisible()}")
    win.close()
    return ok


def check_install_errors() -> bool:
    """A missing flatpak says so and looks again; a failed install names
    flatpak's last line."""
    ok = True
    ops = FakeOps(fail=("no_flatpak",))
    win, a = _at_host(ops)
    a.sign_in_button.click()
    a.work_main.click()
    if (a.work_text.text() != tr("flatpak is missing: install Moonlight by hand.")
            or a.work_main.text() != tr("Try again")):
        ok = fail(f"no flatpak: {a.work_text.text()!r} / {a.work_main.text()!r}")
    ok = check_layout(win, "assistant no flatpak") and ok
    ops.fail = ("install",)
    a.work_main.click()                    # Try again: looks, then offers the install
    a.work_main.click()
    if a.work_text.text() != tr("Install failed: {line}", line=INSTALL_ERROR):
        ok = fail(f"failed install: {a.work_text.text()!r}")
    ok = check_layout(win, "assistant install failed") and grab(win, "assistant-install-failed") and ok
    win.close()
    return ok


def check_prefilled_download() -> bool:
    """A client started from an invite download (the host names the file
    after host, port and code): the host step shows both, the focus is on
    Sign in, Moonlight waits until the code is spent. A second start of the
    same file after the sign-in opens no assistant."""
    ok = True
    path = "/home/deck/Downloads/podstage-client_192.168.1.50_47800_ABC234 (1).AppImage"
    host, code = setup.prefill(ClientState(), path)
    if (host, code) != ("192.168.1.50:47800", "ABC234"):
        return fail(f"prefill from {path!r} gave {(host, code)}")
    ops = FakeOps()
    win = new_window(ClientState(), ops=ops)
    win.start(*setup.start_mode(ClientState(), host, code), host, code)
    a = win._top()
    if not isinstance(a, Assistant) or not a.full or a.step != "host":
        return fail("a prefilled download did not open the assistant's host step")
    shown = (a.field_buttons["address"].text(), a.field_buttons["code"].text())
    if shown != ("192.168.1.50:47800", "ABC234"):
        ok = fail(f"host step shows {shown}")
    if QApplication.focusWidget() is not a.sign_in_button:
        ok = fail(f"prefilled download: focus {QApplication.focusWidget()}, not Sign in")
    if "find" in ops.calls:
        ok = fail(f"Moonlight looked up before the sign-in: {ops.calls}")
    rows = [a.rows[k].mapTo(a, a.rows[k].rect().topLeft()).y() for k in ("host", "moonlight")]
    if not rows[0] < rows[1]:
        ok = fail(f"host row at {rows[0]}, Moonlight row at {rows[1]}")
    ok = check_layout(win, "assistant prefilled") and grab(win, "assistant-prefilled") and ok
    pad(win, "Return")
    if ops.signed != ("192.168.1.50:47800", "ABC234", setup.default_device_name()):
        ok = fail(f"one press signed in with {ops.signed}")
    if a.step != "moonlight":
        ok = fail(f"after the prefilled sign-in: step {a.step!r}")
    win.close()
    signed = ClientState(host="http://192.168.1.50:47800", token="smoke-token", device="steamdeck")
    if setup.prefill(signed, path) != ("", ""):
        ok = fail("a signed-in client prefills the spent code again")
    return ok


def check_sign_in_and_missing() -> bool:
    """Gaming Mode: the missing screen, its sign-in, and the sign-in step
    alone opened for a revoked token."""
    ok = True
    api = FakeApi()
    api.current = IDLE
    ops = FakeOps()
    real = app_module.HostApi
    app_module.HostApi = lambda base, token="": api        # type: ignore[assignment,misc]
    try:
        win = new_window(ClientState(), ops=ops)
        win.start("missing", ["token", "moonlight"])
        screen = win._top()
        if not isinstance(screen, MissingScreen) or QApplication.focusWidget() is not screen.sign_in_button:
            return fail("the missing screen does not focus Sign in")
        ok = check_layout(win, "missing") and grab(win, "missing") and ok
        pad(win, "Return")
        a = win._top()
        if not isinstance(a, Assistant) or a.full or a.rows:
            return fail("Sign in did not open the sign-in step alone")
        ok = check_layout(win, "sign-in step") and grab(win, "sign-in") and ok
        a.values.update(address="192.0.2.10:47800", code="ABCDEF")
        a.sign_in_button.click()
        if win.stack.currentWidget() is not win.tiles or win.tiles.tile("tv") is None:
            ok = fail("a sign-in from Gaming Mode did not lead to the tiles")
        win.failed(Unauthorized("sign in again with an invite code"))
        a = win._top()
        if not isinstance(a, Assistant) or a.full:
            ok = fail("a revoked token did not open the sign-in step")
        elif QApplication.focusWidget() is not a.field_buttons["code"]:
            ok = fail("the sign-in after a revoke does not start at the code")
        pad(win, "Escape")
        if win.stack.currentWidget() is not win.tiles:
            ok = fail("Cancel on the sign-in step did not return to the tiles")
        win.close()
    finally:
        app_module.HostApi = real                            # type: ignore[assignment]
    return ok


def check_replaced_during_search() -> bool:
    """The sign-in step replaced while its host search runs on a thread
    (revoke, B, revoke again within 4 s): the late answer must not reach the
    deleted widget. Then the client's excepthook: an exception in a slot is
    reported without the token and the window stays."""
    import io
    caught: list[BaseException] = []
    before = sys.excepthook
    sys.excepthook = lambda _t, exc, _tb: caught.append(exc)
    try:
        ops = FakeOps()
        ops.delay = 0.3
        win = MainWindow(ClientState(), None, find=lambda: ["moonlight"],  # type: ignore[arg-type]
                         ops=ops)                                         # threaded background
        win.show()
        win.open_wizard("host")
        win.open_assistant()
        # processEvents() leaves deferred deletes alone; the event loop would run them.
        QApplication.sendPostedEvents(None, QEvent.Type.DeferredDelete)
        QApplication.processEvents()
        end = time.monotonic() + 1.0
        while time.monotonic() < end:
            QApplication.processEvents()
            time.sleep(0.01)
        a = win.assistant
        if caught:
            return fail(f"a replaced assistant got its answer: {caught[0]!r}")
        if a is None or a.step != "host":
            return fail("the new assistant did not go on after the old one was replaced")

        err = io.StringIO()
        real_err, sys.stderr = sys.stderr, err
        sys.excepthook = app_module.excepthook(lambda: "smoke-token-secret")

        def boom() -> None:
            raise RuntimeError("failed with smoke-token-secret")
        win.bridge.call.emit(boom)
        QApplication.processEvents()
        sys.stderr = real_err
        if "RuntimeError" not in err.getvalue() or "smoke-token-secret" in err.getvalue():
            return fail(f"excepthook report: {err.getvalue()[-200:]!r}")
        if not win.isVisible():
            return fail("an exception in a slot closed the window")
        win.close()
        return True
    finally:
        sys.excepthook = before


def german_assistant() -> bool:
    set_language("de")
    try:
        ok = check_assistant("de")
        ok = check_assistant_errors() and ok      # fallback and kept notes in German
        ok = check_request_access("de") and ok
        ok = check_start_steam_hidden_without_steam("de") and ok
        win = new_window(ClientState(), ops=FakeOps())
        win.start("missing", ["launcher", "token", "moonlight"])
        ok = check_layout(win, "de missing") and grab(win, "de-missing") and ok
        win.open_wizard("host")
        ok = check_layout(win, "de sign-in") and grab(win, "de-sign-in") and ok
        win.close()
        return ok
    finally:
        set_language("en")


def main() -> int:
    set_language("en")
    app = QApplication(sys.argv)
    api = FakeApi()
    st = ClientState(host=api.base, token="smoke-token", device="steamdeck")
    win = MainWindow(st, api, background=at_once)   # type: ignore[arg-type]
    win.show()
    win.activateWindow()
    win.start()
    app.processEvents()
    ok = walk(win, api)
    ok = check_session_questions(win) and ok
    ok = check_deliberate_answers(win, api) and ok
    ok = check_status_texts() and ok
    win.close()
    ok = check_update_later() and ok
    ok = check_question_released() and ok
    ok = check_stream_end() and ok
    ok = german_layout() and ok
    ok = check_assistant() and ok
    ok = check_assistant_errors() and ok
    ok = check_request_access() and ok
    ok = check_prefilled_download() and ok
    ok = check_sign_in_and_missing() and ok
    ok = check_replaced_during_search() and ok
    ok = check_enter_confirms_text_entry() and ok
    ok = check_paste_into_text_entry() and ok
    ok = check_start_steam_hidden_without_steam() and ok
    ok = check_install_errors() and ok
    ok = german_assistant() and ok
    if not ok:
        return 1
    print("client smoke: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
