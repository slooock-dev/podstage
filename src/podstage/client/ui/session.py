"""The session screen of one sandbox: one main action per state.

:func:`screen_for` reads the host's ``state`` and what only this client
knows (``local``: a flow of its own runs, it came back from a stream, its
last action failed) and names the state, the main action and the
secondary ones. The screen runs nothing itself; it hands the action's name
to the window.
"""

import time
from collections.abc import Callable

from PyQt6.QtCore import Qt
from PyQt6.QtGui import QPixmap
from PyQt6.QtWidgets import QHBoxLayout, QVBoxLayout, QWidget

from ...ui import codes
from ...ui.i18n import tr
from . import Layer, button, deliberate, label, legend, set_role, settled
from .hold import HoldButton

PREVIEW_W, PREVIEW_H = 512, 288
# The main action's width (its 320 px content, padding and border).
SWITCH_W = 320 + 2 * 28 + 2 * 3

# Questions: both close the desktop Steam.
_QUESTIONS = ("desktop_steam", "desktop_steam_account")
# Blockers with a screen of their own; the blocked screen shows the rest.
_OWN_SCREEN = ("resolution_needed", *_QUESTIONS)
# Answered by "Start anyway" (flow sets the start field).
_OVERRIDABLE = ("sandbox_steam_open", "host_lock")
# Secondary actions that take a deliberate press (``deliberate``).
_DELIBERATE = ("start_anyway",)
# Cleared by the streamed login; with a gate present the login is refused too.
_LOGIN_FIXES = ("no_login", "not_set_up")
_LOGIN_GATES = ("seat_rule", "other_session", "image_missing", "busy")


def session_job(state: dict, name: str) -> dict | None:
    """A running start or login of ``name``, whoever submitted it."""
    for j in state.get("jobs") or []:
        if (isinstance(j, dict) and j.get("lane") == "session" and j.get("state") == "running"
                and j.get("sandbox") == name and j.get("kind") in ("start", "login")):
            return j
    return None


def shown_blockers(sandbox: dict) -> list[dict]:
    return [b for b in sandbox.get("blockers") or []
            if isinstance(b, dict) and b.get("code") not in _OWN_SCREEN]


def screen_for(state: dict, sandbox: dict, local: dict) -> tuple[str, str, tuple[str, ...]]:
    """``(state, main action, secondary actions)`` of the session screen.

    Precedence: a flow of this client, a start or login running on the
    host, another sandbox's session, this sandbox's session, a failure of
    the last own action, the blockers (blocked > resolution > question).
    """
    session = state.get("session") or {}
    name = sandbox.get("name")
    if local.get("busy"):
        return "busy", "", ()
    if session_job(state, str(name)):
        return "starting", "", ()
    if session.get("running") and session.get("sandbox") != name:
        return "other_session", "view_other", ()
    if session.get("running"):
        if local.get("error"):
            return "error", "retry", ()
        if local.get("returned"):
            return "returned", "connect", ()
        return "running", "connect", ()
    if local.get("error"):
        return "error", "retry", ()
    shown = shown_blockers(sandbox)
    if shown:
        found = [str(b.get("code")) for b in shown]
        if all(c in _OVERRIDABLE for c in found):
            return "blocked", "check_again", ("start_anyway",)
        if any(c in _LOGIN_FIXES for c in found) and not any(c in _LOGIN_GATES for c in found):
            return "blocked", "login", ("check_again",)   # the fix is right here
        return "blocked", "check_again", ()
    codes_ = [b.get("code") for b in sandbox.get("blockers") or [] if isinstance(b, dict)]
    if "resolution_needed" in codes_:
        return "resolution", "start", ()
    if "desktop_steam_account" in codes_:
        return "question", "start", ("leave_out", "cancel")
    if any(c in _QUESTIONS for c in codes_):
        return "question", "start", ("cancel",)
    return "ready", "start", ()


def question_code(sandbox: dict) -> str:
    """The desktop Steam question the question screen asks, else ""."""
    return next((str(b.get("code")) for b in sandbox.get("blockers") or []
                 if isinstance(b, dict) and b.get("code") in _QUESTIONS), "")


def desktop_warning(session: dict) -> str:
    """The desktop page's warning bar as one line: what runs on the desktop
    next to the session (``desktop_steam``, ``desktop_games``)."""
    lines = [tr("Desktop Steam is running with the same account. Desktop game "
                "starts fail until it is restarted after the session.")
             ] if session.get("desktop_steam") else []
    lines += [tr("{name} runs on the desktop and is available in this session. "
                 "Quit one side now.", name=str(name))
              for name in session.get("desktop_games") or []]
    return " ".join(lines)


def blocked_text(code: str, detail: str = "") -> str:
    """The blocker sentence on the Deck. The shared texts of the login
    blockers send the user to a desktop page that Gaming Mode cannot
    reach; here the Steam login button fixes them in place."""
    if code == "no_login":
        return tr("This sandbox has no Steam login yet.")
    if code == "not_set_up":
        return tr("This sandbox is not set up yet. The Steam login sets it up.")
    return codes.blocker_text(code, detail)


def _short(code: str) -> str:
    return {
        "not_set_up": tr("not set up"),
        "no_login": tr("no login"),
        "sandbox_steam_open": tr("Steam open on the desktop"),
        "host_lock": tr("game runs on the desktop"),
        "seat_rule": tr("udev rules outdated"),
        "image_missing": tr("image missing"),
        "busy": tr("busy"),
    }.get(code, code)


def tile_status(state: dict, sandbox: dict, local: dict) -> tuple[str, str]:
    """``(text, role)`` of a sandbox's tile."""
    kind = screen_for(state, sandbox, local)[0]
    session = state.get("session") or {}
    if session.get("running") and session.get("sandbox") == sandbox.get("name"):
        return tr("running"), "ok"
    if kind in ("busy", "starting"):
        return tr("starting"), "warn"
    if kind == "error":
        return tr("start failed"), "error"
    if kind == "other_session":
        return tr("not running"), "muted"
    if kind == "blocked":
        return _short(str(shown_blockers(sandbox)[0].get("code"))), "warn"
    return tr("ready"), "muted"


def resolution_label(sandbox: dict) -> tuple[str, bool]:
    """``(text, value)`` of a sandbox's resolution; ``value`` False for a
    word. A sandbox that follows its client renders at the client's mode:
    its resolution is only the canvas before a connect."""
    if sandbox.get("dynamic_resolution") is True:
        return tr("Auto"), False
    resolution = str(sandbox.get("resolution") or "")
    if resolution == "ask":
        return tr("chosen at start"), False
    return resolution, True


def run_time(since: object, now: float | None = None) -> str:
    if not isinstance(since, int | float):
        return ""
    s = max(0, int((time.time() if now is None else now) - since))
    return f"{s // 3600}:{s % 3600 // 60:02d} h"


def _percent(value: object) -> str:
    return f"{round(value)} %" if isinstance(value, int | float) else "–"


def pointer_text(mode: str) -> str:
    return tr("Pointer: {mode}", mode=tr("Desktop") if mode == "desktop" else tr("Games"))


class SessionScreen(Layer):
    """``act(sandbox, action)`` runs an action (``pointer`` switches the
    pointer mode); ``on_back`` leaves; ``pointer_of(sandbox)`` names the
    sandbox's pointer mode (``ClientState.pointer_mode``), None hides the
    switch."""

    def __init__(self, act: Callable[[str, str], None], on_back: Callable[[], None],
                 pointer_of: Callable[[dict], str] | None = None) -> None:
        super().__init__()
        self._act, self._on_back, self._pointer_of = act, on_back, pointer_of
        self.name = ""
        self.kind = ""
        self._main_action = ""
        self._question = ""
        self._other = ""
        outer = QVBoxLayout(self)
        outer.setContentsMargins(32, 24, 32, 20)
        outer.setSpacing(16)

        head = QHBoxLayout()
        self.back_button = button("‹  " + tr("Back"), on_back)
        head.addWidget(self.back_button)
        head.addSpacing(16)
        self.title = label("", "title")
        head.addWidget(self.title)
        head.addStretch(1)
        self.state_label = label("", "muted")
        self.since = label("", "mono")
        head.addWidget(self.state_label)
        head.addSpacing(24)
        head.addWidget(self.since)
        outer.addLayout(head)

        body = QHBoxLayout()
        body.setSpacing(32)
        self.preview = label(tr("Preview appears here while streaming."), "preview", wrap=True)
        self.preview.setFixedSize(PREVIEW_W, PREVIEW_H)
        self.preview.setAlignment(Qt.AlignmentFlag.AlignCenter)
        body.addWidget(self.preview, 0, Qt.AlignmentFlag.AlignTop)
        info = QVBoxLayout()
        info.setSpacing(8)
        self.info = [label("", "", wrap=True), label("", "muted"), label("", "mono")]
        set_role(self.info[0], "title")
        for w in self.info:
            info.addWidget(w)
        self.pin = label("", "pin")
        self.pin.hide()
        info.addWidget(self.pin)
        # Shown with the PIN, before the window hides for Moonlight's dialog.
        self.pin_hint = label(tr("Then confirm Moonlight's dialog with A."), "", wrap=True)
        self.pin_hint.hide()
        info.addWidget(self.pin_hint)
        info.addStretch(1)
        body.addLayout(info, 1)
        outer.addLayout(body)

        self.state_text = label("", "", wrap=True)
        outer.addWidget(self.state_text)
        self.message = label("", "muted", wrap=True)
        outer.addWidget(self.message)
        self.job_lines = label("", "mono", wrap=True)
        outer.addWidget(self.job_lines)
        outer.addStretch(1)

        # The sandbox's backend for its next start; locked while its session
        # runs. Pairings are per backend: the next connect pairs again.
        backend = QHBoxLayout()
        backend.setSpacing(24)
        self.backend_button = button("", lambda: self._act(self.name, "backend"))
        # As wide as the main action, so Up and Down step through the switches.
        self.backend_button.setMinimumWidth(SWITCH_W)
        backend.addWidget(self.backend_button)
        self.backend_hint = label("", "muted", wrap=True)
        backend.addWidget(self.backend_hint, 1)
        outer.addLayout(backend)

        # Right above the main action: Up from it reaches the switch. Read at
        # the next connect; a running stream keeps its mode.
        pointer = QHBoxLayout()
        pointer.setSpacing(24)
        self.pointer_button = button("", lambda: self._act(self.name, "pointer"))
        self.pointer_button.setMinimumWidth(SWITCH_W)
        pointer.addWidget(self.pointer_button)
        self.pointer_hint = label(tr("Desktop: taps and trackpad clicks hit windows; "
                                     "Moonlight warns about games at every connect."),
                                  "muted", wrap=True)
        pointer.addWidget(self.pointer_hint, 1)
        outer.addLayout(pointer)

        actions = QHBoxLayout()
        actions.setSpacing(16)
        self.main_button = button("", lambda: self._act(self.name, self._main_action), main=True)
        actions.addWidget(self.main_button)
        self.secondary: list = []
        for _ in range(2):
            b = button("")
            b.clicked.connect(lambda _=False, b=b: self._act(self.name, b.property("action"))
                              if settled(b) else None)
            self.secondary.append(b)
            actions.addWidget(b)
        actions.addStretch(1)
        self.stop_button = HoldButton("")
        self.stop_button.held.connect(lambda: self._act(self.name, "stop"))
        actions.addWidget(self.stop_button)
        outer.addLayout(actions)

        self.legend_box = QVBoxLayout()
        outer.addLayout(self.legend_box)
        self._legend: QWidget | None = None
        self._legend_hold = False

    # -- content ---------------------------------------------------------------

    def show_sandbox(self, name: str) -> None:
        self.name = name
        self.kind = ""
        self.title.setText(name)
        self.set_message("")
        self.set_job(None)
        self.show_pin("")
        self.set_preview(None)
        # Until the host's state names this sandbox: no action of another one.
        self.state_label.setText("")
        self.state_text.setText("")
        for b in (self.main_button, *self.secondary, self.stop_button, self.pointer_button,
                  self.pointer_hint, self.backend_button, self.backend_hint):
            b.hide()

    def set_message(self, text: str, role: str = "muted") -> None:
        self.message.setText(text)
        set_role(self.message, role)
        self.message.setVisible(bool(text))

    def set_job(self, job: dict | None) -> None:
        log = [str(x) for x in (job or {}).get("log") or []][-3:]
        self.job_lines.setText("\n".join(log))
        self.job_lines.setVisible(bool(log))

    def show_pin(self, pin: str) -> None:
        self.pin.setText(tr("PIN {pin}", pin=pin) if pin else "")
        self.pin.setVisible(bool(pin))
        self.pin_hint.setVisible(bool(pin))

    def set_preview(self, png: bytes | None) -> None:
        pix = QPixmap()
        if png and pix.loadFromData(png):
            self.preview.setPixmap(pix.scaled(PREVIEW_W, PREVIEW_H,
                                              Qt.AspectRatioMode.KeepAspectRatio,
                                              Qt.TransformationMode.SmoothTransformation))
        else:
            self.preview.setPixmap(QPixmap())
            self.preview.setText(tr("Preview appears here while streaming."))

    def update_state(self, state: dict, local: dict) -> bool:
        """Fill the screen from ``state``; True when its state changed."""
        sandbox = next((s for s in state.get("sandboxes") or []
                        if isinstance(s, dict) and s.get("name") == self.name), None)
        if sandbox is None:
            return False
        kind, main, secondary = screen_for(state, sandbox, local)
        session = state.get("session") or {}
        here = bool(session.get("running")) and session.get("sandbox") == self.name
        text, role = tile_status(state, sandbox, local)
        self.state_label.setText(text)
        set_role(self.state_label, role)
        self.since.setText(run_time(session.get("since")) if here else "")
        self._fill_info(sandbox, session if here else None)
        self._other = str(session.get("sandbox") or "")
        self.state_text.setText(self._state_text(kind, sandbox, session, local))
        self.state_text.setVisible(bool(self.state_text.text()))
        if kind != "starting":
            job = session_job(state, self.name)
            if job is None and not local.get("busy"):
                self.set_job(None)
        changed = kind != self.kind
        self.kind = kind
        self._main_action = main
        question = question_code(sandbox) if kind == "question" else ""
        # Its main action closes the desktop Steam: a question that has just
        # appeared takes no press left over from what opened it.
        if question != self._question or (question and changed):
            deliberate(self.main_button, bool(question))
        self._question = question
        self.main_button.setText(self._label(main))
        self.main_button.setVisible(bool(main))
        for b, action in zip(self.secondary, (*secondary, "", ""), strict=False):
            # "Start anyway" forces a start past a desktop Steam or game: like
            # the question's answer, it takes no press left over from what
            # showed it.
            if action != b.property("action") or b.isHidden():
                deliberate(b, action in _DELIBERATE)
            b.setProperty("action", action)
            b.setText(self._label(action))
            b.setVisible(bool(action))
        if self._pointer_of is not None:
            self.pointer_button.setText(pointer_text(self._pointer_of(sandbox)))
        self.pointer_button.setVisible(self._pointer_of is not None)
        self.pointer_hint.setVisible(self._pointer_of is not None)
        self._fill_backend(sandbox, session if here else None, kind)
        self.stop_button.setText(tr("Hold to stop {name}", name=self.name))
        self.stop_button.setVisible(here and kind != "busy")
        self._set_legend(here and kind != "busy")
        return changed

    def _fill_backend(self, sandbox: dict, session: dict | None, kind: str) -> None:
        """The backend switch: the running backend while this sandbox
        streams (the profile may name another one by then), locked while it
        runs or starts."""
        name = str((session or {}).get("backend") or sandbox.get("backend") or "")
        self.backend_button.setText(tr("Backend: {name}", name=name))
        locked = session is not None or kind in ("busy", "starting")
        if locked and self.backend_button.hasFocus():
            target = self.default_focus()
            if target is not None and target is not self.backend_button:
                target.setFocus()
        self.backend_button.setEnabled(not locked)
        self.backend_hint.setText(tr("Stop the session to switch the backend.") if locked else
                                  tr("Applies at the next session start. Each backend keeps "
                                     "its own pairings."))
        self.backend_button.show()
        self.backend_hint.show()

    def _fill_info(self, sandbox: dict, session: dict | None) -> None:
        if session is not None:
            game = session.get("game") or {}
            perf = session.get("perf") or {}
            gpu = session.get("gpu") or {}
            host = session.get("host") or {}
            fps = perf.get("fps") if isinstance(perf, dict) else None
            self.info[0].setText(str(game.get("name") or "") if isinstance(game, dict) and
                                 game.get("name") else tr("No game running"))
            self.info[1].setText(f"{round(fps)} FPS" if isinstance(fps, int | float) else "– FPS")
            self.info[2].setText("GPU {}   CPU {}".format(
                _percent(gpu.get("util_pct") if isinstance(gpu, dict) else None),
                _percent(host.get("cpu_pct") if isinstance(host, dict) else None)))
        else:
            self.info[0].setText(str(sandbox.get("backend") or ""))
            self.info[1].setText(tr("Resolution: {value}", value=resolution_label(sandbox)[0]))
            self.info[2].setText("")

    def _state_text(self, kind: str, sandbox: dict, session: dict, local: dict) -> str:
        if kind == "blocked":
            return "\n".join(blocked_text(str(b.get("code")), str(b.get("detail") or ""))
                             for b in shown_blockers(sandbox))
        if kind == "resolution":
            return codes.blocker_text("resolution_needed")
        if kind == "question":
            return codes.blocker_text(question_code(sandbox))
        if kind == "starting":
            return tr("B leaves this screen; the start goes on.")
        if kind == "other_session":
            text = tr("{name} is streaming right now.", name=self._other)
            since = run_time(session.get("since"))
            return text + (" " + since if since else "")
        if kind == "running":
            return desktop_warning(session)
        if kind == "returned":
            return " ".join(filter(None, (tr("The session keeps running."),
                                          desktop_warning(session))))
        if kind == "error":
            return str(local.get("error") or "")
        return ""

    def _label(self, action: str) -> str:
        return {
            "start": tr("Close desktop Steam and start") if self._question else tr("Start"),
            "connect": tr("Continue playing") if self.kind == "returned" else tr("Connect"),
            "retry": tr("Try again"),
            "check_again": tr("Check again"),
            "start_anyway": tr("Start anyway"),
            "leave_out": tr("Start without the taken-over games"),
            "login": tr("Steam login"),
            "cancel": tr("Cancel"),
            "view_other": tr("View {name}", name=self._other),
        }.get(action, "")

    def _set_legend(self, with_hold: bool) -> None:
        if self._legend is not None and self._legend_hold == with_hold:
            return
        self._legend_hold = with_hold
        items = [("A", tr("Select")), ("B", tr("Back"))]
        if with_hold:
            items.append(("Y", tr("hold: Stop session")))
        if self._legend is not None:
            self.legend_box.removeWidget(self._legend)
            self._legend.hide()              # deleteLater alone leaves it drawn until then
            self._legend.deleteLater()
        self._legend = legend(items)
        self.legend_box.addWidget(self._legend)

    # -- keys --------------------------------------------------------------------

    def back(self) -> None:
        self._on_back()

    def hold(self, down: bool) -> bool:
        if not self.stop_button.isVisible():
            return False
        if down:
            self.stop_button.begin()
        else:
            self.stop_button.reset()
        return True

    def default_focus(self) -> QWidget | None:
        # A question starts on Cancel: closing the desktop Steam takes a move.
        cancel = next((b for b in self.secondary
                       if self._question and b.property("action") == "cancel" and not b.isHidden()),
                      None)
        if cancel is not None:
            return cancel
        if self.main_button.isVisible() and self.main_button.isEnabled():
            return self.main_button
        return self.back_button
