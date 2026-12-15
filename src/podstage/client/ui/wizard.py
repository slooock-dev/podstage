"""The first-run assistant and the screen naming what a Gaming Mode start
misses.

The assistant runs on the desktop (on the Deck in Desktop Mode) with mouse
and touch (the pad works as everywhere): place the client (off SteamOS with
a menu entry), find or install Moonlight, sign in at a host, create the
Steam shortcut, done. Address, code and device name are
typed in character pickers, and all of them before Steam closes: Steam's
on-screen keyboard is gone while it is closed. "Create" under the sentence
"Steam is closed briefly for this." is the consent to close it; no
question overlay is left open that could block a worker.

With ``full=False`` only the sign-in step shows: the client lost its
token or the user picked another host.
"""

import threading
from collections.abc import Callable
from pathlib import Path
from types import SimpleNamespace
from typing import Any, ClassVar

from PyQt6.QtCore import Qt
from PyQt6.QtWidgets import (
    QGridLayout,
    QHBoxLayout,
    QPushButton,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from ...ui.i18n import tr
from .. import discover, selfupdate, setup, shortcut, state, steaminput
from ..api import ApiError, HostUnreachable
from ..state import ClientState
from . import Layer, button, focusables, label, set_role
from .tiles import TextEntry

STEPS = ("place", "moonlight", "host", "shortcut", "done")
# The invite alphabet (web.auth.ALPHABET); the host also takes lower case.
CODE_ROWS = ("ABCDEFGHJKMN", "PQRSTUVWXYZ", "23456789")
ADDRESS_ROWS = ("1234567890.:-", "abcdefghijklm", "nopqrstuvwxyz")
DEVICE_ROWS = ("abcdefghijklm", "nopqrstuvwxyz", "0123456789-_")
CODE_LEN = 6
ADDRESS_MAX = 64
DEVICE_MAX = 40
# One host with two interfaces is found twice: the buttons name the address.
HOSTS_SHOWN = 2
_SHORTCUT_OK = ("added", "updated", "unchanged", "kept")

def _trackpad_hint(name: str) -> str:
    """What the user sets by hand when the client wrote no layout."""
    return tr("Steam Input: set the right trackpad of the {name} shortcut to As mouse in its "
              "controller settings.", name=name)


Background = Callable[[Callable[[], object], Callable[[object, BaseException | None], None]], None]


def real_ops(find: Callable[[], list[str] | None]) -> SimpleNamespace:
    """The steps the assistant runs; the offscreen smoke passes stand-ins.
    ``menu_entry()``: whether ``place_self`` writes the menu entry."""
    return SimpleNamespace(place_self=setup.place_self, menu_entry=lambda: not setup.steamos(),
                           find_moonlight=find,
                           ensure_moonlight=setup.ensure_moonlight,
                           find_hosts=discover.find_hosts, sign_in=setup.sign_in,
                           create_shortcut=setup.create_shortcut, start_steam=setup.start_steam)


def short_path(p: Path) -> str:
    home = Path.home()
    return "~/" + str(p.relative_to(home)) if p.is_relative_to(home) else str(p)


def bare_host(base: str) -> str:
    """``192.0.2.10:47800`` for ``http://192.0.2.10:47800``."""
    return base.removeprefix("http://").rstrip("/")


def sign_in_error(exc: BaseException, address: str) -> str:
    if isinstance(exc, ValueError):
        return tr("Not a host address: {address}", address=address)
    if isinstance(exc, HostUnreachable):
        return tr("The host does not answer.")
    if isinstance(exc, setup.SetupError) and exc.code == "not_podstage":
        return tr("{address} is not a podstage host.", address=address)
    if isinstance(exc, ApiError):
        return {
            "bad_code": tr("Wrong code."),
            "no_invite": tr("No valid code. Create a new one with podstage web invite."),
            "bad_device": tr("Device name: 1 to 40 characters, no control characters."),
        }.get(exc.code) or tr("The host refused: {detail}", detail=exc.detail or exc.code)
    return str(exc) or type(exc).__name__


class Row(QWidget):
    """One step of the checklist: mark and text."""

    MARKS: ClassVar[dict[str, tuple[str, str]]] = {"pending": ("·", "muted"), "active": ("›", ""), "done": ("✓", "ok"),
                                                   "error": ("!", "error")}

    def __init__(self, text: str) -> None:
        super().__init__()
        lay = QHBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(12)
        self.mark = label("", "muted")
        self.mark.setFixedWidth(28)
        self.text = label(text, "muted", wrap=True)
        lay.addWidget(self.mark, 0, Qt.AlignmentFlag.AlignTop)
        lay.addWidget(self.text, 1)
        self.set("pending", text)

    def set(self, kind: str, text: str | None = None) -> None:
        mark, role = self.MARKS[kind]
        self.mark.setText(mark)
        set_role(self.mark, role)
        set_role(self.text, "muted" if kind == "pending" else "")
        if text is not None:
            self.text.setText(text)


class Assistant(Layer):
    """``ops``: :func:`real_ops` or a stand-in. ``background(fn, done)`` runs
    a step off the GUI thread; ``post(fn)`` hands progress from a worker to
    the GUI thread. ``signed_in``: the host a full run may keep (a saved
    token, no new code). ``on_signed_in(state)`` after a sign-in,
    ``on_close`` for Quit, Cancel and Close."""

    def __init__(self, ops: Any, background: Background, post: Callable[[Callable], None], *,
                 full: bool, on_signed_in: Callable[[ClientState], None],
                 on_close: Callable[[], None], host: str = "", code: str = "",
                 device: str = "", signed_in: str = "") -> None:
        super().__init__()
        self.ops, self.background, self.post = ops, background, post
        self.full = full
        self._on_signed_in, self._on_close = on_signed_in, on_close
        self.values = {"address": host, "code": code.upper(), "device": device}
        self.signed_in = signed_in
        self.step = ""
        self._cancel: threading.Event | None = None
        self._busy = False
        # Set by stop(): the widget is about to be deleted. Answers of
        # workers still running (a 4 s host search, a sign-in) arrive through
        # the queued bridge afterwards and must not touch it: a deleted Qt
        # object raises in the slot, and PyQt aborts the process on that.
        self._stopped = False
        self._focus: QWidget | None = None

        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        self.pages = QStackedWidget()
        outer.addWidget(self.pages)
        self.main = QWidget()
        self.pages.addWidget(self.main)
        lay = QVBoxLayout(self.main)
        lay.setContentsMargins(32, 24, 32, 20)
        lay.setSpacing(14)
        lay.addWidget(label(tr("Set up podstage") if full else tr("Sign in"), "title"))

        self.rows: dict[str, Row] = {}
        if full:
            for key, text in (("place", tr("Place the client in {dir}",
                                           dir=short_path(state.DATA_DIR))),
                              ("moonlight", tr("Find or install Moonlight")),
                              ("host", tr("Find the host and sign in")),
                              ("shortcut", tr("Create the Steam shortcut")),
                              ("done", tr("Done"))):
                self.rows[key] = Row(text)
                lay.addWidget(self.rows[key])
            lay.addSpacing(8)

        self.panels = QStackedWidget()
        lay.addWidget(self.panels, 1)
        self._build_simple_panels()
        self._build_host_panel()

        foot = QHBoxLayout()
        foot.setSpacing(16)
        self.steam_button = button(tr("Start Steam again"), self.start_steam)
        self.steam_button.hide()
        foot.addWidget(self.steam_button)
        self.steam_note = label(tr("Steam is starting."), "muted")
        self.steam_note.hide()
        foot.addWidget(self.steam_note)
        foot.addStretch(1)
        self.quit_button = button(tr("Quit") if full else tr("Cancel"), self._on_close)
        foot.addWidget(self.quit_button)
        lay.addLayout(foot)

        def check_code(v: str) -> str:
            return "" if len(v) == CODE_LEN else tr("The code has 6 characters.")

        self.entries = {
            "address": TextEntry(tr("Host address"), ADDRESS_ROWS, lambda v: self._entered("address", v),
                                 self._entry_closed, max_len=ADDRESS_MAX, done_text=tr("OK")),
            "code": TextEntry(tr("Code"), CODE_ROWS, lambda v: self._entered("code", v),
                              self._entry_closed, max_len=CODE_LEN, done_text=tr("OK"),
                              check=check_code, upper=True,
                              hint=tr("Codes contain no 0, 1, I, L or O.")),
            "device": TextEntry(tr("Device name"), DEVICE_ROWS, lambda v: self._entered("device", v),
                                self._entry_closed, max_len=DEVICE_MAX, done_text=tr("OK"),
                                check=lambda v: "" if v.strip() else tr("Enter a device name.")),
        }
        for entry in self.entries.values():
            self.pages.addWidget(entry)
        self._editing = ""
        self._show_values()

    # -- panels ------------------------------------------------------------------

    def _panel(self) -> tuple[QWidget, QVBoxLayout]:
        w = QWidget()
        lay = QVBoxLayout(w)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(14)
        self.panels.addWidget(w)
        return w, lay

    def _build_simple_panels(self) -> None:
        # Place and Moonlight: one sentence, an output line, actions.
        self.work, lay = self._panel()
        self.work_text = label("", "", wrap=True)
        self.work_line = label("", "mono", wrap=True)
        lay.addWidget(self.work_text)
        lay.addWidget(self.work_line)
        acts = QHBoxLayout()
        acts.setSpacing(16)
        self.work_main = button("", self._work_main, main=True)
        self.work_other = button(tr("Cancel"), self._work_other)
        acts.addWidget(self.work_main)
        acts.addWidget(self.work_other)
        acts.addStretch(1)
        lay.addLayout(acts)
        lay.addStretch(1)
        self._work_main_fn: Callable[[], None] = lambda: None
        self._work_other_fn: Callable[[], None] = lambda: None

        self.shortcut, lay = self._panel()
        self.shortcut_text = label(tr("Steam is closed briefly for this."), "", wrap=True)
        self.shortcut_note = label("", "error", wrap=True)
        self.shortcut_note.hide()
        lay.addWidget(self.shortcut_text)
        lay.addWidget(self.shortcut_note)
        row = QHBoxLayout()
        self.create_button = button(tr("Create"), self.create_shortcut, main=True)
        row.addWidget(self.create_button)
        row.addStretch(1)
        lay.addLayout(row)
        lay.addStretch(1)

        self.finish, lay = self._panel()
        self.finish_text = label("", "", wrap=True)
        lay.addWidget(self.finish_text)
        self.finish_note = label("", "warn", wrap=True)
        self.finish_note.hide()
        lay.addWidget(self.finish_note)
        row = QHBoxLayout()
        self.close_button = button(tr("Close"), self._on_close, main=True)
        row.addWidget(self.close_button)
        row.addStretch(1)
        lay.addLayout(row)
        lay.addStretch(1)

    def _build_host_panel(self) -> None:
        self.host_panel, lay = self._panel()
        found = QHBoxLayout()
        found.setSpacing(16)
        self.found_text = label("", "muted")
        found.addWidget(self.found_text)
        self.host_buttons: list[QPushButton] = []
        for _ in range(HOSTS_SHOWN):
            b = button("")
            b.hide()
            self.host_buttons.append(b)
            found.addWidget(b)
        found.addStretch(1)
        self.search_button = button(tr("Search again"), self.search_hosts)
        found.addWidget(self.search_button)
        lay.addLayout(found)

        grid = QGridLayout()
        grid.setHorizontalSpacing(16)
        grid.setVerticalSpacing(14)
        self.field_buttons: dict[str, QPushButton] = {}
        for col, (key, text) in enumerate((("address", tr("Address")), ("code", tr("Code")),
                                           ("device", tr("Device name")))):
            b = button("", lambda key=key: self.open_entry(key))
            b.setStyleSheet("text-align: left;")
            self.field_buttons[key] = b
            r, c = (0, 0) if key == "address" else (1, 2 * (col - 1))
            grid.addWidget(label(text, "muted"), r, c)
            if key == "address":
                grid.addWidget(b, r, 1, 1, 3)
            else:
                grid.addWidget(b, r, c + 1)
        grid.setColumnStretch(1, 1)
        grid.setColumnStretch(3, 1)
        lay.addLayout(grid)

        act = QHBoxLayout()
        act.setSpacing(16)
        self.sign_in_button = button(tr("Sign in"), self.sign_in, main=True)
        act.addWidget(self.sign_in_button, 0, Qt.AlignmentFlag.AlignTop)
        self.host_note = label("", "error", wrap=True)
        act.addWidget(self.host_note, 1)
        lay.addLayout(act)
        lay.addStretch(1)

    # -- flow --------------------------------------------------------------------

    def begin(self) -> None:
        if self.full:
            self.run_place()
        else:
            self.enter_host()

    def _activate(self, step: str, panel: QWidget, focus: QWidget | None) -> None:
        self.step = step
        if step in self.rows:
            self.rows[step].set("active")
        self.panels.setCurrentWidget(panel)
        self.quit_button.setVisible(step != "done")
        self._focus = focus
        self.focus_default()

    def _done(self, step: str, text: str | None = None) -> None:
        if step in self.rows:
            self.rows[step].set("done", text)

    def _failed(self, step: str) -> None:
        if step in self.rows:
            self.rows[step].set("error")

    def _work(self, step: str, text: str, main: str = "", main_fn=None,
              other: str = "", other_fn=None, line: str = "") -> None:
        """Show the work panel for ``step``; a button without text hides."""
        self.work_text.setText(text)
        self.work_line.setText(line)
        self.work_line.setVisible(bool(line))
        self.work_main.setText(main)
        self.work_main.setVisible(bool(main))
        self._work_main_fn = main_fn or (lambda: None)
        self.work_other.setText(other)
        self.work_other.setVisible(bool(other))
        self._work_other_fn = other_fn or (lambda: None)
        focus = self.work_main if main else self.work_other if other else None
        self._activate(step, self.work, focus)

    def _work_main(self) -> None:
        self._work_main_fn()

    def _work_other(self) -> None:
        self._work_other_fn()

    def _run(self, fn: Callable[[], object], done: Callable[[object, BaseException | None], None]) -> None:
        self._busy = True

        def finished(result, error) -> None:
            if self._stopped:
                return
            self._busy = False
            done(result, error)
        self.background(fn, finished)

    # 1: place

    def run_place(self) -> None:
        self._work("place", tr("Placing the client …"))
        self._run(self.ops.place_self, self._placed)

    def _placed(self, _result, error) -> None:
        if error is not None:
            text = (tr("podstage was not started from an AppImage; there is nothing to place.")
                    if isinstance(error, setup.SetupError) and error.code == "not_appimage"
                    else tr("The client could not be placed: {error}", error=str(error)))
            self._work("place", text, tr("Try again"), self.run_place)
            self._failed("place")
            return
        self._done("place", tr("Client placed in {dir}, with a menu entry", dir=short_path(state.DATA_DIR))
                   if self.ops.menu_entry() else
                   tr("Client placed in {dir}", dir=short_path(state.DATA_DIR)))
        self.run_moonlight()

    # 2: Moonlight

    def run_moonlight(self) -> None:
        self._work("moonlight", tr("Looking for Moonlight …"))
        self._run(self.ops.find_moonlight, self._moonlight_found)

    def _moonlight_found(self, cmd, error) -> None:
        if error is None and cmd is not None:
            self._done("moonlight", tr("Moonlight found"))
            self.enter_host()
            return
        self._work("moonlight", tr("Moonlight is not installed. podstage installs it from "
                                   "Flathub for this user."),
                   tr("Install Moonlight"), self.install_moonlight)

    def install_moonlight(self) -> None:
        cancel = threading.Event()
        self._cancel = cancel
        self._work("moonlight", tr("Installing Moonlight …"), other=tr("Cancel"),
                   other_fn=cancel.set, line=" ")

        def on_line(line: str) -> None:
            if line.strip():
                self.post(lambda: None if self._stopped
                          else self.work_line.setText(line.strip()[-120:]))
        self._run(lambda: self.ops.ensure_moonlight(on_line, cancel), self._installed)

    def _installed(self, _cmd, error) -> None:
        cancelled = self._cancel is not None and self._cancel.is_set()
        self._cancel = None
        if error is None:
            self._done("moonlight", tr("Moonlight installed"))
            self.enter_host()
            return
        text = (tr("The install was cancelled.") if cancelled
                else tr("Moonlight could not be installed. Check the network and try again."))
        self._work("moonlight", text, tr("Install Moonlight"), self.install_moonlight)
        self._failed("moonlight")

    # 3: host

    def enter_host(self) -> None:
        if self.full and self.signed_in:
            self._done("host", tr("Signed in to {host}", host=bare_host(self.signed_in)))
            self.enter_shortcut()
            return
        self.host_note.setText("")
        focus = self.field_buttons["code"] if self.values["address"] else None
        self._activate("host", self.host_panel, focus or self.field_buttons["address"])
        self.search_hosts()

    def search_hosts(self) -> None:
        for b in self.host_buttons:
            b.hide()
        self.found_text.setText(tr("Searching for hosts …"))
        self.search_button.setEnabled(False)
        self.background(self.ops.find_hosts, self._hosts_found)

    def _hosts_found(self, hosts, error) -> None:
        if self._stopped:
            return
        self.search_button.setEnabled(True)
        hosts = hosts if error is None and isinstance(hosts, list) else []
        self.found_text.setText(tr("Hosts found:") if hosts else tr("No host found. Enter its address."))
        for b, h in zip(self.host_buttons, hosts[:HOSTS_SHOWN], strict=False):
            address = f"{h['address']}:{h['port']}"
            b.setText(f"{h.get('name') or ''}  {h['address']}".strip())
            try:
                b.clicked.disconnect()
            except TypeError:
                pass
            b.clicked.connect(lambda _=False, a=address: self._pick_host(a))
            b.show()
        if hosts and not self.values["address"]:
            self._focus = self.host_buttons[0]
            if self.isVisible() and self.pages.currentWidget() is self.main:
                self.host_buttons[0].setFocus()

    def _pick_host(self, address: str) -> None:
        self.values["address"] = address
        self._show_values()
        self.field_buttons["code"].setFocus()

    def open_entry(self, key: str) -> None:
        if self._busy:
            return
        self._editing = key
        entry = self.entries[key]
        entry.reset(self.values[key])
        self.pages.setCurrentWidget(entry)
        target = entry.default_focus()
        if target is not None:
            target.setFocus()

    def _entered(self, key: str, value: str) -> None:
        self.values[key] = value.strip()
        self._show_values()
        self.host_note.setText("")
        self._entry_closed()

    def _entry_closed(self) -> None:
        key, self._editing = self._editing, ""
        self.pages.setCurrentWidget(self.main)
        target = self.field_buttons.get(key)
        if target is not None:
            target.setFocus()

    def _show_values(self) -> None:
        for key, b in self.field_buttons.items():
            b.setText(self.values[key] or "…")

    def sign_in(self) -> None:
        if self._busy:
            return
        address, code, device = (self.values[k] for k in ("address", "code", "device"))
        missing = (tr("Enter the host's address.") if not address
                   else tr("Enter the code.") if not code
                   else tr("Enter a device name.") if not device else "")
        if missing:
            self._note(missing, "error")
            return
        self._note(tr("Signing in …"), "muted")
        self._run(lambda: self.ops.sign_in(address, code, device),
                  lambda st, error: self._signed(address, st, error))

    def _signed(self, address: str, st, error) -> None:
        if error is not None:
            self._note(sign_in_error(error, address), "error")
            self._failed("host")
            return
        self._note("", "muted")
        self.signed_in = st.host
        self.values["code"] = ""
        self._on_signed_in(st)
        if self.full:
            self._done("host", tr("Signed in to {host}", host=bare_host(st.host)))
            self.enter_shortcut()

    def _note(self, text: str, role: str) -> None:
        self.host_note.setText(text)
        set_role(self.host_note, role)

    # 4: shortcut

    def enter_shortcut(self) -> None:
        self.shortcut_note.hide()
        self._activate("shortcut", self.shortcut, self.create_button)

    def create_shortcut(self) -> None:
        if self._busy:
            return
        self.shortcut_note.setText(tr("Closing Steam and writing the shortcut …"))
        set_role(self.shortcut_note, "muted")
        self.shortcut_note.show()
        # Quitting mid-write would leave some accounts written and others not.
        self.quit_button.setEnabled(False)
        # The button press under "Steam is closed briefly" is the yes.
        self._run(lambda: self.ops.create_shortcut(lambda: True), self._created)

    def _created(self, result, error) -> None:
        self.quit_button.setEnabled(True)
        if isinstance(error, setup.SetupError) and error.code == "steam_flatpak":
            self._done("shortcut", tr("Steam shortcut skipped: Steam runs as a flatpak"))
            self.enter_finish("", flatpak=True)
            return
        if error is not None:
            closed = not (isinstance(error, setup.SetupError) and error.code == "steam_running")
            text = (tr("Steam did not close within a minute. Close it and try again.")
                    if not closed else tr("The shortcut was not written: {error}", error=str(error)))
            self._shortcut_failed(text, steam_closed=closed)
            return
        result = result if isinstance(result, dict) else {}
        if "fallback" in result:
            # Added through the running Steam: no layout was written, and
            # steam://addnonsteamgame names the entry after the file.
            self._done("shortcut", tr("Steam shortcut added through Steam, without artwork"))
            self.enter_finish(fallback=True, note="\n".join((
                tr("Steam lists the shortcut as {name}.", name=selfupdate.LAUNCHER),
                _trackpad_hint(selfupdate.LAUNCHER))))
            return
        problems = [f"{Path(k).name}: {v}" for k, v in result.items() if v not in _SHORTCUT_OK]
        if not result or len(problems) == len(result):
            text = ("\n".join(problems) if problems else
                    tr("No Steam account found. Sign in to Steam once, then try again."))
            self._shortcut_failed(text, steam_closed=True)
            return
        layouts = [v for k, v in result.items() if Path(k).name == steaminput.CONFIGSET]
        if any(v not in _SHORTCUT_OK for v in layouts):
            problems.append(_trackpad_hint(shortcut.NAME))
        elif "kept" in layouts:
            problems.append(tr("Steam Input: your own layout of the podstage shortcut was kept. "
                               "For trackpad clicks, set its right trackpad to As mouse."))
        self.steam_button.show()
        self._done("shortcut", tr("Steam shortcut created"))
        self.enter_finish("\n".join(problems))

    def _shortcut_failed(self, text: str, steam_closed: bool) -> None:
        self._failed("shortcut")
        self.shortcut_note.setText(text)
        set_role(self.shortcut_note, "error")
        self.shortcut_note.show()
        if steam_closed:
            self.steam_button.show()
        self._focus = self.create_button
        self.focus_default()

    def start_steam(self) -> None:
        self.ops.start_steam()
        self.steam_button.hide()
        self.steam_note.show()
        self.focus_default()

    # 5: done

    def enter_finish(self, note: str, fallback: bool = False, flatpak: bool = False) -> None:
        """``fallback``: Steam added the shortcut under its own name.
        ``flatpak``: no shortcut, the Steam flatpak cannot start the client."""
        if flatpak:
            text = tr("The Steam flatpak cannot start the client. Start podstage client from "
                      "the application menu.")
        else:
            text = (tr("The shortcut is in the Steam library under Non-Steam; on the Deck, start "
                       "it in Gaming Mode.")
                    if fallback else
                    tr("podstage is in the Steam library under Non-Steam; on the Deck, start it "
                       "in Gaming Mode."))
            if self.ops.menu_entry():
                text += " " + tr("The application menu lists podstage client too.")
        self.finish_text.setText(text)
        self.finish_note.setText(note)
        self.finish_note.setVisible(bool(note))
        self._activate("done", self.finish, self.close_button)
        self._done("done")

    # -- layer -------------------------------------------------------------------

    def stop(self) -> None:
        """The assistant is replaced or the window closes: later worker
        answers are dropped and a running Moonlight install ends."""
        self._stopped = True
        if self._cancel is not None:
            self._cancel.set()

    def focus_default(self) -> None:
        target = self.default_focus()
        if target is not None and self.isVisible():
            target.setFocus()

    def default_focus(self) -> QWidget | None:
        page = self.pages.currentWidget()
        if isinstance(page, TextEntry):
            return page.default_focus()
        if self._focus is not None and self._focus.isVisible() and self._focus.isEnabled():
            return self._focus
        found = focusables(self.main)
        return found[0] if found else None

    def back(self) -> None:
        page = self.pages.currentWidget()
        if isinstance(page, TextEntry):
            page.back()
        elif not self.full:
            self._on_close()


class MissingScreen(Layer):
    """A Gaming Mode start without a complete setup: what is missing, and
    the sign-in when that is all a pad can fix here."""

    def __init__(self, missing: list[str], on_sign_in: Callable[[], None],
                 on_quit: Callable[[], None]) -> None:
        super().__init__()
        lay = QVBoxLayout(self)
        lay.setContentsMargins(32, 24, 32, 20)
        lay.setSpacing(20)
        lay.addWidget(label("podstage", "title"))
        texts = {"launcher": tr("podstage was not started through its Steam shortcut."),
                 "token": tr("This client is not signed in to a host."),
                 "moonlight": tr("Moonlight is not installed.")}
        for key in missing:
            lay.addWidget(label(texts.get(key, key), "warn", wrap=True))
        if "launcher" in missing or "moonlight" in missing:
            lay.addWidget(label(tr("To set it up, start the downloaded client by hand (on the Deck "
                                   "in Desktop Mode)."), "", wrap=True))
        row = QHBoxLayout()
        row.setSpacing(16)
        self.sign_in_button: QPushButton | None = None
        if "token" in missing:
            self.sign_in_button = button(tr("Sign in"), on_sign_in, main=True)
            row.addWidget(self.sign_in_button)
        self.quit_button = button(tr("Quit"), on_quit, main=self.sign_in_button is None)
        row.addWidget(self.quit_button)
        row.addStretch(1)
        lay.addLayout(row)
        lay.addStretch(1)

    def default_focus(self) -> QWidget | None:
        return self.sign_in_button or self.quit_button
