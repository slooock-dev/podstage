"""The Deck client window: screens, overlays, pad input, host polling, the
connect flow on a worker thread and the version check.

Pad events become Qt key events posted to the focus widget; one event
filter turns arrows, Return, Escape, Menu and Y into focus moves and layer
actions, so the pad and a keyboard drive the same code. One difference:
in a text entry a keyboard's Enter confirms it, while pad A (marked with
:data:`PAD_KEY`) presses the focused key. While the window
is hidden (Moonlight pairs or streams) pad keys are dropped: Moonlight owns
the pad then, and a key reaching the hidden window could start or stop
something.
"""

import os
import sys
import threading
import time
import traceback
from collections.abc import Callable
from pathlib import Path

from PyQt6.QtCore import QEvent, QObject, QSocketNotifier, Qt, QThread, QTimer
from PyQt6.QtGui import QGuiApplication, QKeyEvent
from PyQt6.QtWidgets import (
    QAbstractButton,
    QApplication,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from ... import __version__
from ...ui import codes
from ...ui.i18n import set_language, tr
from .. import flow, moonlight, selfupdate, setup
from ..api import API_LEVEL, BACKENDS, ApiError, HostApi, HostUnreachable, Unauthorized
from ..gamepad import JsPadSource, Mapper, PadSource
from ..state import ClientState
from . import STYLE, Bridge, Layer, in_thread, label, log_detail, move_focus, reveal
from .overlays import Choice, Menu, Overlay, Question, Unreachable, UpdatePrompt
from .session import SessionScreen, question_code, shown_blockers
from .tiles import NameEntry, TextEntry, TilesScreen
from .wizard import Assistant, MissingScreen, bare_host, real_ops

DEFAULT_SCREEN = (1280, 800, 60)
POLL_MS = 2000
PAD_TICK_MS = 50
PAD_REOPEN_MS = 2000
# The PIN and its "confirm with A" stay readable this long before the
# window hides for Moonlight's pairing dialog.
PIN_READ_S = 3.0

_KEYS = {"Up": Qt.Key.Key_Up, "Down": Qt.Key.Key_Down, "Left": Qt.Key.Key_Left,
         "Right": Qt.Key.Key_Right, "Return": Qt.Key.Key_Return,
         "Escape": Qt.Key.Key_Escape, "Menu": Qt.Key.Key_Menu}
_ARROWS = (Qt.Key.Key_Up, Qt.Key.Key_Down, Qt.Key.Key_Left, Qt.Key.Key_Right)
# nativeVirtualKey of the key events the pad posts. Above every X11 and
# xkb keysym (those end at 0x1fffffff), so no keyboard sends it. Return
# tells pad A (presses the focused key) from a keyboard's Enter (confirms
# a text entry) by it alone: without the mark, one of them silently does
# the other's job.
PAD_KEY = 0x50AD0000


def status_text(key: str, v: dict) -> tuple[str, str]:
    """``(text, role)`` for a :data:`flow.STATUS_KEYS` key and its vars, and
    for ``settling``, which only the window sets (:meth:`MainWindow._settling`)."""
    if key == "blocked":
        return codes.blocker_text(str(v.get("code") or ""), str(v.get("detail") or "")), "warn"
    if key == "start_failed":
        # The job's last log line is the only raw host line the client shows.
        lines = [str(v.get(k) or "") for k in ("error", "log")]
        return "\n".join([tr("The session did not start."), *filter(None, lines)]), "error"
    if key == "stream_ended":
        error = str(v.get("error") or "")
        return tr("The stream ended with an error.") + ("\n" + error if error else ""), "error"
    if key == "stream_failed":
        error = str(v.get("error") or "")
        return tr("The stream did not start.") + ("\n" + error if error else ""), "error"
    if key == "stale_host":
        return tr("Moonlight still has the older host {name} at this address. Select it in "
                  "Moonlight, choose 'Delete PC', then try again.",
                  name=str(v.get("name") or "")), "error"
    if key == "pin_at_host":
        return tr("Enter PIN {pin} at the host.", pin=str(v.get("pin") or "")), "warn"
    return {
        "starting": (tr("Starting the session …"), "muted"),
        "settling": (tr("Checking that the session runs …"), "muted"),
        "login": (tr("Starting the Steam login …"), "muted"),
        "connecting": (tr("Connecting to the stream …"), "muted"),
        "no_address": (tr("The host named no network address for the stream."), "error"),
        "stream_unreachable": (tr("Moonlight gets no answer from the host's stream."), "error"),
        "pairing": (tr("Pairing …"), "muted"),
        "confirm_pair": (tr("Then confirm Moonlight's dialog with A."), "muted"),
        "pair_failed": (tr("Pairing did not complete. Try again."), "error"),
        "checking": (tr("Checking the session on the host …"), "muted"),
        "session_ended": (tr("The session ended on the host."), "warn"),
        "login_done": (tr("Signed in. Starting your library …"), "muted"),
        "getting_ready": (tr("Steam is getting ready. The first start can take several "
                             "minutes."), "muted"),
        "not_ready": (tr("Steam is still not ready. Connect when the preview shows Steam."),
                      "warn"),
    }.get(key, (key, "muted"))


def _entry_of(widget: QWidget | None) -> TextEntry | None:
    """The text entry ``widget`` sits in, else None."""
    while widget is not None and not isinstance(widget, TextEntry):
        widget = widget.parentWidget()
    return widget


def error_text(exc: BaseException) -> str:
    if isinstance(exc, ApiError):
        return tr("The host refused: {detail}", detail=exc.detail or exc.code)
    if isinstance(exc, TimeoutError):
        return tr("Still starting on the host.")
    return str(exc) or type(exc).__name__


def screen_mode() -> tuple[int, int, int]:
    """``(width, height, fps)`` of the primary screen in device pixels;
    :data:`DEFAULT_SCREEN` without one."""
    screen = QGuiApplication.primaryScreen()
    if screen is None:
        return DEFAULT_SCREEN
    size, ratio = screen.size(), screen.devicePixelRatio()
    w, h = round(size.width() * ratio), round(size.height() * ratio)
    fps = round(screen.refreshRate())
    if w <= 0 or h <= 0:
        return DEFAULT_SCREEN
    return w, h, fps if fps > 0 else DEFAULT_SCREEN[2]


class FlowWorker(QThread):
    """:func:`flow.connect` off the GUI thread; ``result`` or ``error``
    once ``finished`` fires."""

    def __init__(self, api: HostApi, sandbox: str, ui: flow.Ui, screen: tuple[int, int, int],
                 login: bool, find: Callable[[], list[str] | None],
                 answers: dict | None = None, pointer: str = "game") -> None:
        super().__init__()
        self.api, self.sandbox, self.ui, self.screen = api, sandbox, ui, screen
        self.login, self.find, self.answers, self.pointer = login, find, answers, pointer
        self.result = ""
        self.error: BaseException | None = None

    def run(self) -> None:
        try:
            cmd = self.find()
            if cmd is None:
                self.result = "no_moonlight"
                return
            self.result = flow.connect(self.api, self.sandbox, self.ui, cmd=cmd,
                                       screen=self.screen, login=self.login,
                                       answers=self.answers, pointer=self.pointer)
        except Exception as exc:  # noqa: BLE001 - shown on the session screen
            self.error = exc


VERSION_H = 20


class MainWindow(QWidget):
    """``background(fn, done)`` runs host calls (default: a thread each);
    ``find`` locates Moonlight; ``pad`` is the pad source (None: keys only);
    ``ops`` the assistant's steps (default :func:`wizard.real_ops`)."""

    def __init__(self, st: ClientState, api: HostApi | None, *,
                 screen: tuple[int, int, int] = DEFAULT_SCREEN, pad: PadSource | None = None,
                 background: Callable | None = None,
                 find: Callable[[], list[str] | None] = moonlight.find,
                 ops: object | None = None) -> None:
        super().__init__()
        self.st, self.api, self._screen_mode, self._find_moonlight = st, api, screen, find
        self.ops = ops if ops is not None else real_ops(find)
        self.assistant: Assistant | None = None
        self.missing: MissingScreen | None = None
        self.bridge = Bridge()
        self.background = background or in_thread(self.bridge)
        self.state: dict = {}
        self.local: dict[str, dict] = {}
        self.hello: dict | None = None
        self._overlays: list[Overlay] = []
        self._unreachable: Unreachable | None = None
        self._update_prompt: UpdatePrompt | None = None
        # "Later" holds for this process only: a stored answer would hide the
        # version for good, and the next start offers it again.
        self._postponed = ""
        self._deferred_hello: dict | None = None
        self._flow: FlowWorker | None = None
        # Set to end the running flow's wait for the first frame.
        self._flow_cancel: threading.Event | None = None
        self._waits: list[threading.Event] = []
        self._confirmed: set[str] = set()
        self._enter_confirmed = False     # the held Enter confirmed a text entry
        self._switching: set[str] = set()
        self._polling = False
        self._etag = ""

        self.setObjectName("root")
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        self.setStyleSheet(STYLE)
        self.setWindowTitle("podstage")
        self.resize(*DEFAULT_SCREEN[:2])
        lay = QVBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        self.stack = QStackedWidget()
        lay.addWidget(self.stack)
        # Floats in the screens' 20 px bottom margin: out of the layout, so
        # no screen grows, and below every control and key hint bar.
        self.version_label = label(f"v{__version__}", "version")
        self.version_label.setParent(self)
        self.tiles = TilesScreen(self.open_session, self.open_name_entry, self.open_menu)
        self.session = SessionScreen(self.act, self.show_tiles,
                                     lambda sandbox: self.st.pointer_mode(sandbox))
        self.name_entry = NameEntry(self.create_sandbox, self.show_tiles)
        for screen_ in (self.tiles, self.session, self.name_entry):
            self.stack.addWidget(screen_)

        self._poll = QTimer(self)
        self._poll.setInterval(POLL_MS)
        self._poll.timeout.connect(self.refresh)

        self.pad = pad
        self.mapper = Mapper()
        self._notifier: QSocketNotifier | None = None
        self._pad_tick = QTimer(self)
        self._pad_tick.setInterval(PAD_TICK_MS)
        self._pad_tick.timeout.connect(self._pad_repeat)
        self._pad_reopen = QTimer(self)
        self._pad_reopen.setInterval(PAD_REOPEN_MS)
        self._pad_reopen.timeout.connect(self._attach_pad)

        app = QApplication.instance()
        if app is not None:
            app.installEventFilter(self)

    # -- start -------------------------------------------------------------------

    def start(self, mode: str = "tiles", missing: list[str] | None = None,
              host: str = "", code: str = "") -> None:
        """Once the window shows, by :func:`setup.start_mode`: the assistant
        (``host``/``code`` prefill it), what a Gaming Mode start misses, or
        the first hello, which also confirms a fresh update
        (``selfupdate.confirm_started``), and the tiles."""
        self._attach_pad()
        self._pad_reopen.start()
        if mode == "assistant":
            self.open_assistant(host, code)
            return
        if mode == "missing":
            self.show_missing(missing or [])
            return
        if self.api is None:
            self.open_wizard("host")
            return
        self._show_host()

    def _show_host(self) -> None:
        """The tiles of :attr:`api`'s host, after its first hello."""
        if self.api is None:
            return
        self.show_screen(self.tiles)
        self.tiles.set_host(self.api.base, False)
        api = self.api
        self.background(api.hello, self._first_hello)

    def _first_hello(self, hello, error) -> None:
        # The client came up and asked its host; an absent host must not
        # roll back a working update.
        if error is None or isinstance(error, HostUnreachable | ApiError | Unauthorized):
            selfupdate.confirm_started(self.st)
        self._poll.start()
        if error is not None:
            self.failed(error)
            return
        self._hello_ok(hello)
        self.refresh()
        self.check_version(hello)

    def _hello_ok(self, hello: dict) -> None:
        self.hello = hello
        self.tiles.set_host(str(hello.get("host") or (self.api.base if self.api else "")), True)

    # -- screens -----------------------------------------------------------------

    def show_screen(self, screen: Layer) -> None:
        self.stack.setCurrentWidget(screen)
        if not self._overlays:
            target = screen.default_focus()
            if target is not None:
                target.setFocus()

    def show_tiles(self) -> None:
        back_to = self.session.name if self.stack.currentWidget() is self.session else ""
        self.tiles.update_state(self.state, self.local)
        self.show_screen(self.tiles)
        tile = self.tiles.tile(back_to)
        if tile is not None and not self._overlays:
            tile.setFocus()

    def open_session(self, name: str) -> None:
        loc = self.local.setdefault(name, {})
        self._etag = ""
        self.session.show_sandbox(name)
        message = loc.get("message")
        if message:
            self.session.set_message(*message)
        self.session.update_state(self.state, loc)
        self.show_screen(self.session)
        self._refresh_preview()

    def open_name_entry(self) -> None:
        self.name_entry.reset()
        self.show_screen(self.name_entry)

    def open_wizard(self, step: str) -> None:
        """The assistant's sign-in step alone; ``step`` ``code`` starts at
        the code (the host stays), ``host`` at the host. Closing the overlays
        answers a flow's open question with no, so the worker ends instead
        of waiting for a screen that is gone."""
        for ov in list(self._overlays):
            self.close_overlay(ov)
        self._answer_waits()
        self._poll.stop()
        current = self.stack.currentWidget()
        if isinstance(current, Assistant) and not current.full:
            return
        host = bare_host(self.st.host) if self.st.host else ""
        assistant = Assistant(self.ops, self.background, self.bridge.call.emit, full=False,
                              host=host, device=self.st.device or setup.default_device_name(),
                              on_signed_in=self._signed_in, on_close=self._sign_in_closed)
        self._show_assistant(assistant)
        if step == "code" and host:
            assistant.field_buttons["code"].setFocus()

    def open_assistant(self, host: str = "", code: str = "") -> None:
        """The full first-run assistant. A saved sign-in is kept unless a
        host or code was given."""
        st = self.st
        keep = st.host if st.host and st.token and not (host or code) else ""
        assistant = Assistant(self.ops, self.background, self.bridge.call.emit, full=True,
                              host=host or (bare_host(st.host) if st.host else ""), code=code,
                              device=st.device or setup.default_device_name(), signed_in=keep,
                              on_signed_in=self._signed_in, on_close=self.quit)
        self._show_assistant(assistant)

    def _show_assistant(self, assistant: Assistant) -> None:
        old = self.assistant
        self.assistant = assistant
        self.stack.addWidget(assistant)
        self.show_screen(assistant)
        if old is not None:
            old.stop()
            self.stack.removeWidget(old)
            old.deleteLater()
        assistant.begin()

    def _signed_in(self, st: ClientState) -> None:
        """A sign-in completed; the sign-in step alone returns to the tiles."""
        self.st = st
        self.api = HostApi(st.host, st.token)
        self.hello, self.state, self.local = None, {}, {}
        if self.assistant is not None and not self.assistant.full:
            self._show_host()

    def quit(self) -> None:
        """close() as a ``() -> None`` callback: the stubs type close() as bool."""
        self.close()

    def _sign_in_closed(self) -> None:
        """Cancel on the sign-in step: back to the host when there is one."""
        if self.api is None:
            self.close()
            return
        self._show_host()

    def show_missing(self, missing: list[str]) -> None:
        if self.missing is not None:
            self.stack.removeWidget(self.missing)
            self.missing.deleteLater()
        self.missing = MissingScreen(missing, lambda: self.open_wizard("code"), self.quit)
        self.stack.addWidget(self.missing)
        self.show_screen(self.missing)

    def open_menu(self) -> None:
        if any(isinstance(o, Menu) for o in self._overlays):
            return
        host = str((self.hello or {}).get("host") or "")
        base = self.api.base if self.api else ""
        lines = [tr("Host: {host}", host=f"{host} ({base})" if host else base),
                 tr("Device: {device}", device=self.st.device or "–"),
                 tr("Version: {version}", version=__version__)]
        # Not while a flow runs: Moonlight may be streaming.
        version = ("" if self.hello is None or self._flow is not None else
                   selfupdate.menu_version(__version__, API_LEVEL, self.hello, self.st))
        menu = Menu(lines, lambda: self.open_wizard("host"), self.sign_out, self.quit,
                    version, lambda: self.update_from_menu(version))
        self.open_overlay(menu)

    def update_from_menu(self, version: str) -> None:
        """The menu's "Update to …": a fresh hello, then the prompt with
        "Update now" already running. A host that moved to another version
        meanwhile gets the plain offer: the user asked for ``version``. A
        hello with nothing to update (the host back on this version, no
        package, a blocked version) says so on the tiles."""
        api = self.api
        if api is None:
            return

        def checked(hello, error) -> None:
            if error is not None:
                self.failed(error)
                return
            self._hello_ok(hello)
            if self._flow is not None or self._update_prompt is not None:
                return
            decision = selfupdate.decide(__version__, API_LEVEL, hello, self.st)
            if decision == "none":
                self.tiles.set_note(tr("The host has no update for this client now."))
                return
            self._offer(hello, decision)
            if str(hello.get("version") or "") == version:
                self.run_update(hello)
        self.background(api.hello, checked)

    def sign_out(self) -> None:
        """Forget the token here; the host keeps the device until revoked."""
        self.st.token = ""
        self.st.save()
        self.api = None
        self.open_wizard("code")

    # -- overlays ----------------------------------------------------------------

    def open_overlay(self, ov: Overlay) -> None:
        ov.setParent(self)
        ov.setGeometry(self.rect())
        ov.dismiss = lambda: self.close_overlay(ov)
        ov.before = self.focusWidget()
        self._overlays.append(ov)
        ov.show()
        ov.raise_()
        target = ov.default_focus()
        if target is not None:
            target.setFocus()

    def close_overlay(self, ov: Overlay) -> None:
        if ov not in self._overlays:
            return
        self._overlays.remove(ov)
        if ov is self._unreachable:
            self._unreachable = None
        if ov is self._update_prompt:
            self._update_prompt = None
        ov.cancel()
        before = ov.before
        ov.hide()
        ov.deleteLater()
        top = self._top()
        if before is not None and before.isVisible() and top.isAncestorOf(before):
            before.setFocus()
        else:
            target = top.default_focus()
            if target is not None:
                target.setFocus()

    def _top(self) -> Layer:
        if self._overlays:
            return self._overlays[-1]
        current = self.stack.currentWidget()
        return current if isinstance(current, Layer) else self.tiles

    def resizeEvent(self, e) -> None:
        super().resizeEvent(e)
        self.version_label.setGeometry(32, self.height() - VERSION_H, 240, VERSION_H)
        for ov in self._overlays:
            ov.setGeometry(self.rect())

    # -- host --------------------------------------------------------------------

    def refresh(self) -> None:
        """One ``state`` poll, unless one runs, the window is hidden or the
        host is known to be away (the overlay retries then)."""
        if (self.api is None or self._polling or self._unreachable is not None
                or not self.isVisible()):
            return
        self._polling = True
        self.background(self.api.state, self._state_done)

    def _state_done(self, state, error) -> None:
        self._polling = False
        if error is not None:
            self.failed(error)
            return
        self.state = state if isinstance(state, dict) else {}
        session = self.state.get("session") or {}
        for name, loc in self.local.items():
            if loc.get("returned") and not (session.get("running") and session.get("sandbox") == name):
                loc["returned"] = False
            self._settling(name, loc, session)
        self.tiles.update_state(self.state, self.local)
        if self.stack.currentWidget() is self.session:
            self._update_session()
            self._refresh_preview()

    def _settling(self, name: str, loc: dict, session: dict) -> None:
        """The host reports the session running before its start job ends
        (it watches the container a few seconds): the start message follows
        the state label instead of naming a start that already happened."""
        # Only a live flow of this sandbox: stop() sets busy too, and a
        # leftover status would replace its "Stopping …".
        live = self._flow is not None and self._flow.sandbox == name
        if (live and loc.get("status") in ("starting", "login")
                and session.get("running") and session.get("sandbox") == name):
            self._flow_status(name, "settling", {})

    def _refresh_preview(self) -> None:
        session = self.state.get("session") or {}
        name = self.session.name
        if self.api is None or not (session.get("running") and session.get("sandbox") == name):
            self.session.set_preview(None)
            return
        api, etag = self.api, self._etag

        def done(result, error) -> None:
            if error is not None or self.session.name != name:
                return              # best effort: the state poll reports a lost host
            png, self._etag = result
            if png is not None:
                self.session.set_preview(png)
            elif not self._etag:
                self.session.set_preview(None)
        self.background(lambda: api.preview(name, etag), done)

    def failed(self, error: BaseException) -> None:
        """A host call failed outside the flow. An answer arriving after the
        assistant took over belongs to the host it replaces."""
        if isinstance(self.stack.currentWidget(), Assistant):
            return
        if isinstance(error, HostUnreachable):
            self.show_unreachable()
        elif isinstance(error, Unauthorized):
            self.open_wizard("code")
        else:
            self.tiles.set_note(error_text(error))

    def show_unreachable(self) -> None:
        if self._unreachable is not None:
            self._unreachable.failed()
            return
        host = str((self.hello or {}).get("host") or (self.api.base if self.api else ""))
        self.tiles.set_host(host, False)
        ov = Unreachable(host, self._retry, lambda: self.open_wizard("host"))
        self._unreachable = ov
        self.open_overlay(ov)

    def _retry(self) -> None:
        if self.api is None:
            return
        self.background(self.api.hello, self._retry_done)

    def _retry_done(self, hello, error) -> None:
        if self._unreachable is None:
            return
        if isinstance(error, HostUnreachable):
            self._unreachable.failed()
            return
        self.close_overlay(self._unreachable)
        if error is not None:
            self.failed(error)
            return
        self._hello_ok(hello)
        self.tiles.set_note("")
        self.refresh()

    # -- version -----------------------------------------------------------------

    def check_version(self, hello: dict, then: Callable[[], None] | None = None) -> None:
        """Offer the host's client package when the versions differ. Never
        while a flow runs: Moonlight may be streaming; the offer waits."""
        decision = selfupdate.decide(__version__, API_LEVEL, hello, self.st)
        if decision == "offer" and str(hello.get("version") or "") == self._postponed:
            decision = "none"
        if decision == "none":
            if then is not None:
                then()
            return
        if self._flow is not None:
            self._deferred_hello = hello
            return
        if self._update_prompt is not None:
            return
        self._offer(hello, decision, then)

    def _offer(self, hello: dict, decision: str, then: Callable[[], None] | None = None) -> None:
        """The update prompt for ``hello``; "Later" postpones its version
        until the client restarts, then runs ``then``."""
        version = str(hello.get("version") or "")
        self.tiles.set_note("")

        def later() -> None:
            self._postponed = version
            if prompt is self._update_prompt:
                self.close_overlay(prompt)
            if then is not None:
                then()

        prompt = UpdatePrompt(version, __version__, decision == "required",
                              lambda: self.run_update(hello), later)
        self._update_prompt = prompt
        self.open_overlay(prompt)

    def run_update(self, hello: dict) -> None:
        prompt, api = self._update_prompt, self.api
        if prompt is None or api is None:
            return
        prompt.working(tr("Downloading the update …"))
        shown = [-1]

        def progress(done: int, total: int | None) -> None:
            pct = done * 100 // total if total else -1
            if pct != shown[0]:
                shown[0] = pct
                text = (tr("Downloading the update … {pct} %", pct=pct) if pct >= 0
                        else tr("Downloading the update …"))
                self.bridge.call.emit(lambda: prompt.working(text))

        def done(launcher, error) -> None:
            if error is not None:
                if isinstance(error, HostUnreachable):
                    prompt.failed(tr("The host does not answer."))
                elif isinstance(error, selfupdate.NoLauncher):
                    log_detail(str(error))
                    prompt.failed(tr("The update failed: launch.sh is missing. Start the "
                                     "downloaded client once."))
                else:
                    prompt.failed(tr("The update failed: {error}", error=error_text(error)))
                return
            self._exec(prompt, Path(launcher))

        self.background(lambda: selfupdate.apply(api, hello, self.st, on_progress=progress), done)

    def _exec(self, prompt: UpdatePrompt, launcher: Path) -> None:
        """Start the new client through ``launch.sh``; this process ends."""
        self._release()
        try:
            os.execv(launcher, [str(launcher)])
        except OSError as exc:
            self._resume()
            prompt.failed(tr("The update failed: {error}", error=str(exc)))

    # -- actions -----------------------------------------------------------------

    def act(self, name: str, action: str) -> None:
        loc = self.local.setdefault(name, {})
        if action == "check_again":
            self.refresh()
        elif action == "cancel":
            self.show_tiles()
        elif action == "cancel_wait":
            if self._flow_cancel is not None:
                self._flow_cancel.set()
        elif action == "view_other":
            other = str((self.state.get("session") or {}).get("sandbox") or "")
            if other:
                self.open_session(other)
        elif action == "stop":
            self.stop(name)
        elif action == "pointer":
            self.st.toggle_pointer(self._sandbox(name))
            self._update_session()
        elif action == "backend":
            self.switch_backend(name)
        elif action == "login":
            self.connect(name, login=True)
        elif action == "retry":
            self.connect(name, login=bool(loc.get("login")))
        elif action == "start_anyway":
            sandbox = self._sandbox(name)
            self.connect(name, confirmed={str(b.get("code")) for b in shown_blockers(sandbox)})
        elif action == "start" and self.session.kind == "question":
            self.connect(name, confirmed={question_code(self._sandbox(name))})
        elif action == "always":
            # flow.ALWAYS beside the code makes ask answer with it.
            self.connect(name, confirmed={question_code(self._sandbox(name)), flow.ALWAYS})
        elif action == "leave_out":
            self.connect(name, answers={"leave_out_taken_over": True})
        elif action in ("start", "connect"):
            self.connect(name)

    def switch_backend(self, name: str) -> None:
        """Set the next of :data:`api.BACKENDS` on sandbox ``name``; the
        host's refusal shows on the session screen. What this client kept
        about the sandbox's last stream (its error, a stream it returned
        from) belongs to the old backend and is dropped; pairing is asked of
        Moonlight at every connect, so the next one pairs again."""
        if self.api is None or name in self._switching:
            return
        current = str(self._sandbox(name).get("backend") or "")
        nxt = BACKENDS[(BACKENDS.index(current) + 1) % len(BACKENDS)] if current in BACKENDS \
            else BACKENDS[0]
        api = self.api
        self._switching.add(name)

        def done(result, error) -> None:
            self._switching.discard(name)
            if isinstance(error, HostUnreachable | Unauthorized):
                self.failed(error)
                return
            if error is not None:
                if self.session.name == name:
                    self.session.set_message(error_text(error), "error")
                return
            self.local.setdefault(name, {}).update(error="", message=None, returned=False)
            for s in self.state.get("sandboxes") or []:
                if isinstance(s, dict) and s.get("name") == name:
                    s["backend"] = str((result or {}).get("backend") or nxt)
            if self.session.name == name:
                self.session.set_message("")
            self._redraw()
            self.refresh()

        self.background(lambda: api.set_backend(name, nxt), done)

    def _sandbox(self, name: str) -> dict:
        """``name``'s entry in the host's state; only the name before the first poll."""
        return next((s for s in self.state.get("sandboxes") or []
                     if isinstance(s, dict) and s.get("name") == name), {"name": name})

    def connect(self, name: str, login: bool = False, confirmed: set[str] | None = None,
                answers: dict | None = None) -> None:
        """Version check, then the flow. ``confirmed``: blocker codes the
        user already answered on the screen; the flow does not ask again.
        ``answers``: start fields chosen on the screen."""
        if self._flow is not None or self.api is None:
            return
        loc = self.local.setdefault(name, {})
        loc.update(error="", returned=False, message=None, login=login)
        self.session.set_message("")
        api = self.api

        def checked(hello, error) -> None:
            if error is not None:
                self.failed(error)
                return
            self._hello_ok(hello)
            self.check_version(hello, lambda: self._run_flow(name, login, confirmed or set(),
                                                             answers))
        self.background(api.hello, checked)

    def _run_flow(self, name: str, login: bool, confirmed: set[str],
                  answers: dict | None = None) -> None:
        if self._flow is not None or self.api is None:
            return
        self._confirmed = confirmed
        loc = self.local.setdefault(name, {})
        loc["busy"] = True
        loc["status"] = ""                # a key of the last flow is not this one's
        self._flow_cancel = threading.Event()
        worker = FlowWorker(self.api, name, self._flow_ui(name, self._flow_cancel),
                            self._screen_mode, login,
                            self._find_moonlight,
                            answers, self.st.pointer_mode(self._sandbox(name)))
        # Queued: finished fires on the worker thread, _flow_done touches widgets.
        worker.finished.connect(lambda: self._flow_done(worker),
                                Qt.ConnectionType.QueuedConnection)  # pyright: ignore[reportCallIssue]
        self._flow = worker
        self._redraw()
        worker.start()

    def _flow_done(self, worker: FlowWorker) -> None:
        worker.wait()                     # past run(): dropping it now is safe
        self._flow = None
        self._flow_cancel = None
        name = worker.sandbox
        loc = self.local.setdefault(name, {})
        loc["busy"] = False
        loc["getting_ready"] = False
        loc["status"] = ""
        message = loc.get("message")
        if worker.error is not None:
            if isinstance(worker.error, HostUnreachable | Unauthorized):
                self.failed(worker.error)
            else:
                loc["error"] = error_text(worker.error)
        elif worker.result == flow.RETURNED:
            loc["returned"] = True
            loc["message"] = None
        elif worker.result == "no_moonlight":
            loc["error"] = tr("Moonlight is missing. Set it up in Desktop Mode.")
        elif worker.result in (flow.PAIR_FAILED, flow.STREAM_FAILED):
            loc["error"] = message[0] if message else tr("The stream did not start.")
        elif worker.result == flow.CANCELLED:
            loc["message"] = None
        # flow.ENDED keeps the status the flow set.
        if loc.get("error"):
            loc["message"] = None
        if self.session.name == name:
            self.session.show_pin("")
            self.session.set_job(None)
            self.session.set_message(*(loc.get("message") or ("",)))
        self._redraw()
        self.refresh()
        hello, self._deferred_hello = self._deferred_hello, None
        if hello is not None:
            self.check_version(hello)

    def _redraw(self) -> None:
        self.tiles.update_state(self.state, self.local)
        if self.session.name:
            self._update_session()

    def _update_session(self) -> None:
        """Refill the session screen; a new state moves the focus to its
        main action unless an overlay holds the focus."""
        changed = self.session.update_state(self.state, self.local.setdefault(self.session.name, {}))
        if changed and not self._overlays and self.stack.currentWidget() is self.session:
            target = self.session.default_focus()
            if target is not None:
                target.setFocus()

    def stop(self, name: str) -> None:
        if self.api is None:
            return
        api = self.api
        self.local.setdefault(name, {})["busy"] = True
        self._redraw()
        self.session.set_message(tr("Stopping …"))

        def done(final, error) -> None:
            loc = self.local.setdefault(name, {})
            loc.update(busy=False, returned=False)
            if error is not None and isinstance(error, HostUnreachable | Unauthorized):
                self.failed(error)
            elif error is not None or (final or {}).get("state") != "done":
                detail = (tr("Still stopping on the host.") if isinstance(error, TimeoutError)
                          else error_text(error) if error is not None
                          else str((final or {}).get("error") or ""))
                text = tr("The session did not stop.") + ("\n" + detail if detail else "")
                if self.session.name == name:
                    self.session.set_message(text, "error")
            elif self.session.name == name:
                self.session.set_message("")
            self.refresh()

        self.background(lambda: api.wait_job(api.stop(name), timeout=120), done)

    def create_sandbox(self, name: str) -> None:
        if self.api is None:
            return
        api = self.api

        def done(_result, error) -> None:
            if isinstance(error, ApiError) and error.fields:
                self.name_entry.set_error(str(error.fields.get("name") or error_text(error)))
                return
            if error is not None:
                if isinstance(error, HostUnreachable | Unauthorized):
                    self.failed(error)
                else:
                    self.name_entry.set_error(error_text(error))
                return
            self.local[name] = {"message": (tr("Sandbox {name} created.", name=name), "muted")}
            self.refresh()
            self.open_session(name)

        self.background(lambda: api.create_sandbox(name), done)

    # -- flow callbacks ----------------------------------------------------------

    def _flow_ui(self, name: str, cancel: threading.Event) -> flow.Ui:
        """The flow's callbacks; they run on the worker thread and hand
        everything to the GUI thread. ``cancel`` ends its wait for the
        first frame."""
        post = self.bridge.call.emit
        pin_at = [0.0]

        def status(key: str, **v) -> None:
            post(lambda: self._flow_status(name, key, v))

        def ask(key: str, **v) -> bool | str:
            if key in self._confirmed:
                return flow.ALWAYS if key == "desktop_steam" and flow.ALWAYS in self._confirmed else True
            return self._wait(lambda answer: self._ask(name, key, v, answer), False)

        def pick(presets: list[str]) -> str | None:
            return self._wait(lambda answer: self._pick(presets, answer), None)

        def show_pin(pin: str) -> None:
            pin_at[0] = time.monotonic()
            post(lambda: self._flow_pin(name, pin))

        def hide() -> None:
            wait = PIN_READ_S - (time.monotonic() - pin_at[0])
            pin_at[0] = 0.0
            if wait > 0:
                time.sleep(wait)
            post(self._hide_for_child)

        def show() -> None:
            post(self._show_after_child)

        def job(d: dict) -> None:
            post(lambda: self.session.set_job(d) if self.session.name == name else None)

        return flow.Ui(status=status, ask=ask, pick_resolution=pick, show_pin=show_pin,
                       hide_window=hide, show_window=show, job=job, cancelled=cancel.is_set)

    def _wait(self, open_: Callable[[Callable], None], default):
        """Open a question on the GUI thread and block the worker until it is
        answered; ``default`` when :meth:`_answer_waits` runs first."""
        done = threading.Event()
        box = [default]

        def answer(value) -> None:
            box[0] = value
            done.set()

        self._waits.append(done)
        self.bridge.call.emit(lambda: open_(answer))
        done.wait()
        self.bridge.call.emit(lambda: self._waits.remove(done) if done in self._waits else None)
        return box[0]

    def _flow_status(self, name: str, key: str, v: dict) -> None:
        text, role = status_text(key, v)
        loc = self.local.setdefault(name, {})
        loc["message"] = (text, role)
        loc["status"] = key
        # The wait for the first frame offers Cancel; any other status ends it.
        waiting = key == "getting_ready"
        redraw = bool(loc.get("getting_ready")) != waiting
        loc["getting_ready"] = waiting
        if self.session.name == name:
            self.session.set_message(text, role)
        if redraw:
            self._redraw()

    def _flow_pin(self, name: str, pin: str) -> None:
        if self.stack.currentWidget() is not self.session or self.session.name != name:
            self.open_session(name)
        self.session.show_pin(pin)

    def _ask(self, name: str, key: str, v: dict, answer: Callable) -> None:
        yes = (tr("Close desktop Steam and start")
               if key in ("desktop_steam", "desktop_steam_account") else tr("Start anyway"))
        always = tr("Always close") if key == "desktop_steam" else ""
        self.open_overlay(Question(name, codes.blocker_text(key, str(v.get("detail") or "")),
                                   yes, tr("Cancel"), answer, always))

    def _pick(self, presets: list[str], answer: Callable) -> None:
        self.open_overlay(Choice(tr("Choose a resolution"), [(p, p) for p in presets], answer))

    def _hide_for_child(self) -> None:
        self.hide()

    def _show_after_child(self) -> None:
        self.show()
        self.raise_()
        self.activateWindow()
        self.refresh()

    # -- keys and pad ------------------------------------------------------------

    def eventFilter(self, obj: QObject, ev: QEvent) -> bool:
        if not isinstance(ev, QKeyEvent) or not isinstance(obj, QWidget):
            return False
        if ev.type() not in (QEvent.Type.KeyPress, QEvent.Type.KeyRelease) or obj.window() is not self:
            return False
        layer = self._top()
        key = ev.key()
        if key == Qt.Key.Key_Y:
            if ev.isAutoRepeat():
                return layer.hold(True)
            return layer.hold(ev.type() == QEvent.Type.KeyPress)
        if ev.type() != QEvent.Type.KeyPress:
            return False
        focused = self.focusWidget()
        current = focused if focused is not None and layer.isAncestorOf(focused) else None
        if key in _ARROWS:
            entry = _entry_of(current)
            if entry is not None:
                entry.typed = False
            target = move_focus(layer, current, Qt.Key(key))
            if target is not None:
                target.setFocus(Qt.FocusReason.TabFocusReason)
                reveal(target)
            return True
        if key in (Qt.Key.Key_Return, Qt.Key.Key_Enter):
            if ev.isAutoRepeat() and self._enter_confirmed:
                # The held Enter that confirmed an entry: its repeats would
                # press the field button the focus moved to and reopen it.
                return True
            self._enter_confirmed = False
            entry = _entry_of(current)
            if entry is not None and entry.typed and ev.nativeVirtualKey() != PAD_KEY:
                if not ev.isAutoRepeat():
                    self._enter_confirmed = True
                    entry.done()
                return True
            pressed = current if isinstance(current, QAbstractButton) else None
            if pressed is not None:
                # A held Enter repeats onto the answer that replaced what it
                # pressed: a deliberate answer takes fresh presses only.
                if pressed.isEnabled() and not (ev.isAutoRepeat() and pressed.property("deliberate")):
                    pressed.click()
            elif current is None:
                target = layer.default_focus()
                if target is not None:
                    target.setFocus()
            return True
        if key == Qt.Key.Key_Escape:
            layer.back()
            return True
        if key == Qt.Key.Key_Menu:
            layer.menu()
            return True
        return False

    def post_key(self, name: str) -> None:
        """Hand one key name of the :class:`Mapper` to the focus widget."""
        if not self.isVisible():
            return
        target = self.focusWidget() or self
        if name in ("HoldDown", "HoldUp"):
            kinds = [QEvent.Type.KeyPress if name == "HoldDown" else QEvent.Type.KeyRelease]
            key = Qt.Key.Key_Y
        else:
            kinds = [QEvent.Type.KeyPress, QEvent.Type.KeyRelease]
            key = _KEYS[name]
        for kind in kinds:
            QApplication.postEvent(target, QKeyEvent(kind, key, Qt.KeyboardModifier.NoModifier,
                                                     0, PAD_KEY, 0))

    def _attach_pad(self) -> None:
        if self.pad is None or self._notifier is not None:
            return
        if self.pad.fileno() < 0 and not self.pad.open():
            return
        # The stubs type the descriptor as sip.voidptr; the runtime takes an int.
        notifier = QSocketNotifier(self.pad.fileno(),  # pyright: ignore[reportArgumentType]
                                   QSocketNotifier.Type.Read, self)
        notifier.activated.connect(self._pad_ready)
        self._notifier = notifier

    def _detach_pad(self) -> None:
        if self._notifier is not None:
            self._notifier.setEnabled(False)
            self._notifier.deleteLater()
            self._notifier = None

    def _pad_ready(self) -> None:
        if self.pad is None:
            return
        fd, opens = self.pad.fileno(), self.pad.opens
        now = int(time.monotonic() * 1000)
        for kind, number, value in self.pad.read():
            for key in self.mapper.feed(kind, number, value, now):
                self.post_key(key)
        # A reopen usually gets the same fd number back; the count tells.
        if self.pad.fileno() != fd or self.pad.opens != opens:
            self._detach_pad()
            self.mapper = Mapper()            # a lost pad holds nothing
            self._attach_pad()
        if self.mapper.held:
            self._pad_tick.start()
        else:
            self._pad_tick.stop()

    def _pad_repeat(self) -> None:
        for key in self.mapper.tick(int(time.monotonic() * 1000)):
            self.post_key(key)
        if not self.mapper.held:
            self._pad_tick.stop()

    # -- end ---------------------------------------------------------------------

    def _release(self) -> None:
        """Stop timers and the pad, answer waiting questions with their
        default."""
        for timer in (self._poll, self._pad_tick, self._pad_reopen):
            timer.stop()
        if self.assistant is not None:
            self.assistant.stop()
        self._detach_pad()
        if self.pad is not None:
            self.pad.close()
        self._answer_waits()

    def _answer_waits(self) -> None:
        """Every question the flow waits on gets its default answer."""
        for done in list(self._waits):
            done.set()

    def _resume(self) -> None:
        self._poll.start()
        self._pad_reopen.start()
        self._attach_pad()

    def closeEvent(self, e) -> None:
        if self._flow is not None and e is not None:
            # A QThread destroyed while running aborts the process; the
            # start goes on on the host either way. A question it waits on
            # is answered, so the flow ends and the next Quit closes.
            for ov in list(self._overlays):
                self.close_overlay(ov)
            self._answer_waits()
            e.ignore()
            self.tiles.set_note(tr("A start is running. Quit once it has ended."))
            return
        self._release()
        app = QApplication.instance()
        if app is not None:
            app.removeEventFilter(self)
        super().closeEvent(e)


def excepthook(token: Callable[[], str]) -> Callable:
    """A ``sys.excepthook`` that writes the traceback to stderr with the
    device token (``token()`` at the time of the error) replaced. PyQt6
    aborts the process on an exception escaping a slot unless the hook is
    replaced: in Gaming Mode the client would vanish without a trace."""
    def hook(exc_type, exc, tb) -> None:
        text = "".join(traceback.format_exception(exc_type, exc, tb))
        try:
            secret = token()
        except Exception:  # noqa: BLE001 - the report must still be written
            secret = ""
        if secret:
            text = text.replace(secret, "<token>")
        sys.stderr.write(text)
    return hook


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    try:
        args = setup.parse_args(argv)
    except SystemExit as exc:
        return exc.code if isinstance(exc.code, int) else 2
    set_language(None)
    st = ClientState.load()
    selfupdate.clean()
    selfupdate.note_start(__version__, st)
    win: MainWindow | None = None
    sys.excepthook = excepthook(lambda: (win.st if win is not None else st).token)
    app = QApplication([sys.argv[0]])
    app.setApplicationName("podstage")
    app.setDesktopFileName("podstage")
    api = None
    if st.host and st.token:
        try:
            api = HostApi(st.host, st.token)
        except ValueError:
            api = None                       # a damaged host entry: set up again
    host, code = args.host, args.code
    if not (host or code):
        # An invite download names host and code (web.clientpkg.invite_name).
        host, code = setup.prefill(st, os.environ.get("APPIMAGE", ""))
    mode, missing = setup.start_mode(st, host, code)
    if mode == "tiles" and not os.environ.get("PODSTAGE_LAUNCHER"):
        setup.refresh_placed()
    win = MainWindow(st, api, screen=screen_mode(), pad=JsPadSource())
    win.show()
    win.start(mode, missing, host, code)
    return app.exec()

