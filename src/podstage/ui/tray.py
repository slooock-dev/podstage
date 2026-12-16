"""Tray icon and menu of the desktop app.

Created by ``ui.app.main`` only, never by ``MainWindow``: the offscreen smoke
builds the window directly and injects the tray availability. ``active``
stays False until a tray host exists; inactive, the window keeps the no-tray
behaviour (close asks and stops the session).

Inputs: the poll snapshot (through ``MainWindow._on_snapshot``, after the
pages, so the Session page's ``own_stop`` latch is current), ``probed``
pairings (sunshine only), ``SetupPage.checked``, pending access requests
(``MainWindow.check_requests``), and the web service state, read on every
menu open and every 60 s. Texts and icon state come from ``ui.traytext``.
"""

import html
from collections.abc import Callable
from typing import TYPE_CHECKING

from PyQt6.QtCore import QEvent, QObject, QRectF, Qt, QTimer, QUrl
from PyQt6.QtGui import (
    QAction,
    QColor,
    QDesktopServices,
    QIcon,
    QPainter,
    QPalette,
    QPen,
    QPixmap,
)
from PyQt6.QtWidgets import QApplication, QMenu, QSystemTrayIcon

from .. import resources
from ..core import backends, desktop, monitor
from ..core.actions import play
from . import traytext
from .i18n import tr
from .workers import start_action

if TYPE_CHECKING:
    from .app import MainWindow

WEB_STATUS_MS = 60_000
TRAY_WAIT_MS = 1000
TRAY_WAIT_TRIES = 15        # a --tray start waits this many seconds for a tray host
ICON_SIZES = (16, 22, 24, 32, 48, 64)
# Monochrome mark for the panel; the app and menu icon stay assets/podstage.svg.
SYMBOLIC_SRC = resources.ROOT / "assets/podstage-symbolic.svg"
SETUP_PAGE = 3              # row of the Setup page in the window's navigation


def _plain(text: object) -> str:
    """A remote-supplied value for a message body: some notification servers
    render the body as markup, where an unescaped tag would be shown or
    followed as a link."""
    return html.escape(str(text), quote=False)


def _probe(snap: monitor.Snapshot) -> list[dict]:
    """Waiting pairings of a running sunshine session, on the poll thread.
    moonshine has no pending-pairing API: [] without a call."""
    if not snap.client_profile or snap.backend != backends.SUNSHINE.name:
        return []
    return play.pairings(snap.client_profile)


def _paint_state(state: str, px: int, color: QColor) -> QPixmap:
    """The mark at ``px``, tinted ``color``; the state as a shape in the
    same colour at the bottom right: none (idle), a filled dot (running),
    a ring (attention). A cleared margin keeps the badge apart from the
    mark at 16 px."""
    tint = SYMBOLIC_SRC.exists()
    base = (QIcon(str(SYMBOLIC_SRC)) if tint
            else QIcon.fromTheme("applications-games"))
    pm = base.pixmap(px, px)
    if pm.isNull() or pm.width() != px:
        blank = QPixmap(px, px)
        blank.fill(Qt.GlobalColor.transparent)
        if not pm.isNull():
            p = QPainter(blank)
            p.drawPixmap(QRectF(0, 0, px, px), pm, QRectF(pm.rect()))
            p.end()
        pm = blank
    painter = QPainter(pm)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    if tint:
        # Keeps each pixel's alpha, replaces its colour: one hue throughout.
        painter.setCompositionMode(QPainter.CompositionMode.CompositionMode_SourceIn)
        painter.fillRect(pm.rect(), color)
    if state != "idle":
        d = px * 0.46
        box = QRectF(px - d, px - d, d, d)
        gap = px * 0.08
        painter.setCompositionMode(QPainter.CompositionMode.CompositionMode_Clear)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor(0, 0, 0))
        painter.drawEllipse(box.adjusted(-gap, -gap, gap, gap))
        painter.setCompositionMode(QPainter.CompositionMode.CompositionMode_SourceOver)
        if state == "running":
            painter.setBrush(color)
            painter.drawEllipse(box)
        else:
            w = max(1.5, d * 0.24)
            painter.setBrush(Qt.BrushStyle.NoBrush)
            painter.setPen(QPen(color, w))
            painter.drawEllipse(box.adjusted(w / 2, w / 2, -w / 2, -w / 2))
    painter.end()
    return pm


def _paint_icon(state: str) -> QIcon:
    """The tray icon for ``state`` in the palette's text colour, one pixmap
    per common panel size so 16-24 px are drawn, not scaled down."""
    color = QApplication.palette().color(QPalette.ColorRole.WindowText)
    icon = QIcon()
    for px in ICON_SIZES:
        icon.addPixmap(_paint_state(state, px, color))
    return icon


class TrayController(QObject):
    def __init__(self, win: "MainWindow", app: QApplication, *,
                 available: Callable[[], bool] = QSystemTrayIcon.isSystemTrayAvailable
                 ) -> None:
        super().__init__(win)
        self._win = win
        self._app = app
        self._available = available
        self.active = False
        self._icon: QSystemTrayIcon | None = None
        self._menu = QMenu()
        self._start_menu = QMenu()
        self._status_actions: list[QAction] = []
        self._menu_key: tuple | None = None
        self._icons: dict[str, QIcon] = {}
        self._pool: list = []

        self._snap = monitor.Snapshot(False)
        self._ended = traytext.EndedNotice()
        self._pairings: list[dict] = []
        self._seen_pairings: set[str] = set()
        self._requests: list[dict] = []
        self._fails = 0
        self._warns = 0
        self._web = "off"
        self._web_url: str | None = None
        self._web_busy = False
        self._autostart_tray = False
        self._hidden_told = False
        self._tray_action = False           # a start/stop from this menu is pending
        self._clicked: Callable[[], None] = win.bring_up

        self._wait_timer = QTimer(self)
        self._wait_timer.setInterval(TRAY_WAIT_MS)
        self._wait_timer.timeout.connect(self._retry)
        self._wait_tries = 0
        self._waiting = False
        self._on_wait_timeout: Callable[[], None] = lambda: None
        self._web_timer = QTimer(self)
        self._web_timer.setInterval(WEB_STATUS_MS)
        self._web_timer.timeout.connect(self._refresh_web)

        win.tray = self
        win.setup_page.checked.connect(self._on_checked)
        win.session_page.action_failed.connect(self._on_action_failed)
        win.ctx.config_changed.connect(self._render)
        app.aboutToQuit.connect(self._drain)
        if available():
            self._activate()

    # -- availability ----------------------------------------------------
    def _activate(self) -> None:
        self.active = True
        # A dialog opened from the tray while the window is hidden is the
        # last visible window: closing it would end the app.
        self._app.setQuitOnLastWindowClosed(False)
        icon = QSystemTrayIcon(self)
        icon.setContextMenu(self._menu)
        icon.activated.connect(self._on_activated)
        icon.messageClicked.connect(self._on_message_clicked)
        self._menu.aboutToShow.connect(self._on_menu)
        self._icon = icon
        # Every widget, hidden ones included, gets the palette change of a
        # theme switch; the cached icons carry the old text colour.
        self._win.installEventFilter(self)
        poll = self._win.poll
        if poll is not None:
            poll.probed.connect(self._on_probed)
            poll.set_probe(_probe)
        self._autostart_tray = desktop.autostart_mode() == "tray"
        self._requests = list(self._win.requests)
        self._win.apply_poll_mode()
        self._web_timer.start()
        self._refresh_web()
        self._render()
        icon.show()

    def wait_for_tray(self, on_timeout: Callable[[], None]) -> None:
        """For a --tray start without a tray host: retry every second for
        15 s, then ``on_timeout`` (shows the window). At login the tray host
        can register after the app; without the wait the window pops up at
        random, without the timeout the app stays invisible. While no
        window is visible, quit-on-last-close is off: closing a dialog (an
        error box) would end the app otherwise. A show during the wait (a
        second start) turns it back on, see :meth:`window_shown`."""
        self._on_wait_timeout = on_timeout
        self._wait_tries = 0
        self._waiting = True
        self._app.setQuitOnLastWindowClosed(False)
        self._wait_timer.start()

    def window_shown(self) -> None:
        """Called by the window's showEvent. During the wait the window
        closes as without a tray, so closing it must end the app."""
        if self._waiting:
            self._app.setQuitOnLastWindowClosed(True)

    def _end_wait(self) -> None:
        self._waiting = False
        self._wait_timer.stop()

    def _retry(self) -> None:
        if self._win._quitting:
            # Closed during the wait: no tray whose Quit would be a no-op,
            # no re-show of a closed window.
            self._end_wait()
            return
        if self._available():
            self._end_wait()
            self._activate()
            return
        self._wait_tries += 1
        if self._wait_tries >= TRAY_WAIT_TRIES:
            self._end_wait()
            # No tray: the window and its close behave as without one.
            self._app.setQuitOnLastWindowClosed(True)
            self._on_wait_timeout()

    def present(self) -> bool:
        """Active and the tray host still there. Checked on close: hiding
        with the host gone for good leaves nothing to quit with."""
        return self.active and self._available()

    def dispose(self) -> None:
        """Detach from the window and app: no icon, no probe, the window
        back to the no-tray close."""
        self._end_wait()
        self._web_timer.stop()
        for signal, slot in ((self._win.setup_page.checked, self._on_checked),
                             (self._win.session_page.action_failed, self._on_action_failed),
                             (self._win.ctx.config_changed, self._render),
                             (self._app.aboutToQuit, self._drain)):
            signal.disconnect(slot)
        poll = self._win.poll
        if self.active and poll is not None:
            poll.probed.disconnect(self._on_probed)
            poll.set_probe(None)
        if self._icon is not None:
            self._icon.hide()
            self._icon = None
            self._win.removeEventFilter(self)
        self._drain()
        self.active = False
        self._app.setQuitOnLastWindowClosed(True)
        self._win.tray = None
        self._win.apply_poll_mode()
        self.deleteLater()

    def eventFilter(self, obj, event) -> bool:
        if event is not None and event.type() in (QEvent.Type.ApplicationPaletteChange,
                                                  QEvent.Type.PaletteChange):
            self._icons.clear()
            self._render()
        return False

    def _drain(self) -> None:
        """A QThread destroyed while running aborts the process."""
        for worker in list(self._pool):
            worker.wait(3000)

    # -- inputs ----------------------------------------------------------
    def on_snapshot(self, snap: monitor.Snapshot) -> None:
        # A failed poll says nothing about the session; taken as "stopped"
        # it raises a false "ended" message.
        if snap.detail.startswith("monitor error"):
            return
        page = self._win.session_page
        gone = self._ended.running is not None and not snap.running
        own = gone and page.own_stop
        if own:
            page.own_stop = False
        ended = self._ended.update(snap.running, snap.client_profile or "", own)
        if ended is not None:
            self.notify(tr("The session of '{name}' ended.", name=ended or "podstage"),
                        self._show_session)
        if not snap.running:
            self._pairings = []
        self._snap = snap
        if self._tray_action and not page.busy():
            self._tray_action = False
        self._render()

    def _on_probed(self, items: object) -> None:
        if not isinstance(items, list) or not self._snap.running:
            return
        self._pairings = items
        sandbox = self._snap.client_profile or ""
        new = [p for p in items if p.get("id") and p["id"] not in self._seen_pairings]
        self._seen_pairings.update(p["id"] for p in new)
        if new:
            device = new[-1].get("name") or new[-1]["id"]
            self.notify(
                tr("Moonlight client '{name}' waits for pairing.", name=_plain(device)),
                lambda: self._pair(sandbox, device))
        self._render()

    def on_requests(self, pending: list[dict]) -> None:
        self._requests = list(pending)
        self._render()

    def notify_request(self, req: dict) -> None:
        """A new access request: one message, a click opens the answer."""
        self.notify("\n".join((
            tr("Allow device '{name}' ({address})?", name=_plain(req.get("name", "")),
               address=_plain(req.get("address", ""))),
            tr("Allow only if the device shows {check}.", check=req.get("check", "")))),
            lambda: self._answer(req))

    def _on_checked(self, fails: int, warns: int) -> None:
        self._fails, self._warns = fails, warns
        self._render()

    def _on_action_failed(self, msg: str) -> None:
        if self._tray_action:
            self._tray_action = False
            self.notify(msg, self._show_session)

    def _refresh_web(self) -> None:
        if self._web_busy:
            return
        self._web_busy = True
        from ..web import service
        result: dict = {}

        def _read() -> str:
            result.update(service.status())
            return "web"

        def _done(ok: bool, _msg: str) -> None:
            self._web_busy = False
            if ok:
                if result["active"]:
                    self._web = "running"
                elif result["enabled"] is True:
                    self._web = "stopped"
                else:
                    self._web = "off"
                self._web_url = result["url"]
                self._render()

        start_action(self._pool, _read, "Web status", _done)

    # -- rendering -------------------------------------------------------
    def _input(self) -> traytext.TrayInput:
        mode = self._win.ctx.config.tray_load
        load = mode == "always" or (mode == "window" and self._win.isVisible())
        names = tuple(str(p.get("name") or p.get("id") or "") for p in self._pairings)
        requests = tuple(str(r.get("name") or "") for r in self._requests)
        return traytext.from_snapshot(self._snap, load=load, pairings=names,
                                      requests=requests, fails=self._fails,
                                      warns=self._warns, web=self._web)

    def _state_icon(self, state: str) -> QIcon:
        icon = self._icons.get(state)
        if icon is None:
            icon = self._icons[state] = _paint_icon(state)
        return icon

    def _render(self) -> None:
        if self._icon is None or not self.active:
            return
        i = self._input()
        self._icon.setIcon(self._state_icon(traytext.icon_state(i)))
        self._icon.setToolTip(traytext.tooltip(i))
        self._rebuild(i)

    def _on_menu(self) -> None:
        """Fresh state on open: config, login entry, web service."""
        if QApplication.activeModalWidget() is None:
            self._win.ctx.reload_if_changed()
        self._autostart_tray = desktop.autostart_mode() == "tray"
        self._refresh_web()
        self._rebuild(self._input(), force=True)

    def _rebuild(self, i: traytext.TrayInput, force: bool = False) -> None:
        lines = traytext.status_lines(i)
        page = self._win.session_page
        names = tuple(sc.name for sc in self._win.ctx.config.sessions)
        running = tuple(s.sandbox for s in i.sessions)
        entry = traytext.setup_entry(i)
        # The status texts change on every poll (fps, load) and are updated
        # in place; a rebuild every poll would resend the whole menu layout.
        requests = tuple(str(r.get("id")) for r in self._requests)
        key = (len(lines), names, running, page.busy(), bool(self._web_url),
               self._autostart_tray, entry, requests)
        if not force and (key == self._menu_key or self._menu.isVisible()):
            # An open menu keeps its entries until the next open.
            for action, text in zip(self._status_actions, lines, strict=False):
                action.setText(text)
            return
        self._menu_key = key
        menu = self._menu
        menu.clear()
        self._start_menu.clear()
        self._add(menu, tr("Open podstage"), self._win.bring_up)
        self._status_actions = []
        for line in lines:
            action = menu.addAction(line)
            assert action is not None
            action.setEnabled(False)
            self._status_actions.append(action)
        menu.addSeparator()
        for req in self._requests:
            # Typed on the device: a single & would turn into a mnemonic.
            name = str(req.get("name", "")).replace("&", "&&")
            self._add(menu, tr("Allow device '{name}' …", name=name),
                      lambda r=req: self._answer(r))
        busy = page.busy()
        if running:
            for name in running:
                self._add(menu, tr("Stop {name}", name=name),
                          lambda n=name: self._stop(n)).setEnabled(not busy and bool(name))
            self._add(menu, tr("Enter pairing PIN …"),
                      lambda n=running[0]: self._pair(n, "")).setEnabled(bool(running[0]))
        else:
            self._start_menu.setTitle(tr("Start"))
            for name in names:
                self._add(self._start_menu, name,
                          lambda n=name: self._start(n)).setEnabled(not busy)
            sub = menu.addMenu(self._start_menu)
            assert sub is not None
            sub.setEnabled(bool(names) and not busy)
        self._add(menu, tr("Open web UI"), self._open_web).setEnabled(bool(self._web_url))
        self._add(menu, tr("Add device …"), self._add_device)
        login = menu.addAction(tr("Start at login"))
        assert login is not None
        login.setCheckable(True)
        login.setChecked(self._autostart_tray)
        login.triggered.connect(self._set_login)
        if entry:
            self._add(menu, entry, self._open_setup)
        menu.addSeparator()
        self._add(menu, tr("Quit"), self._win.request_quit)

    @staticmethod
    def _add(menu: QMenu, text: str, fn: Callable[[], object]) -> QAction:
        action = menu.addAction(text)
        assert action is not None
        # triggered(bool) would land in a lambda's first default argument.
        action.triggered.connect(lambda _checked=False: fn())
        return action

    # -- actions ---------------------------------------------------------
    def _refused(self, name: str) -> bool:
        """True (and says why) when ``name`` cannot be started or stopped
        now. A silent no-op would leave a blind menu click unanswered."""
        page = self._win.session_page
        if page.busy():
            self.notify(tr("A session is starting or stopping."), self._show_session)
            return True
        if QApplication.activeModalWidget() is None:
            self._win.ctx.reload_if_changed()
        if self._win.ctx.config.get(name) is None:
            self.notify(tr("There is no sandbox '{name}'.", name=name),
                        self._show_session)
            return True
        return False

    def _start(self, name: str) -> None:
        if self._refused(name):
            return
        page = self._win.session_page
        page.start_sandbox(name)
        # Set after the dialogs: a snapshot during one clears the flag. Not
        # busy = refused or cancelled, the page shows why. The worker's
        # result arrives queued, after this returns.
        self._tray_action = page.busy()

    def _stop(self, name: str) -> None:
        if self._refused(name):
            return
        page = self._win.session_page
        page.stop_sandbox(name, confirm=True)
        self._tray_action = page.busy()

    def _pair(self, sandbox: str, device: str) -> None:
        if not sandbox:
            self._show_session()
            return
        if self._win.ctx.config.get(sandbox) is None:
            self.notify(tr("There is no sandbox '{name}'.", name=sandbox),
                        self._show_session)
            return
        self._win.session_page.pair_sandbox(sandbox, device)

    def _open_web(self) -> None:
        if self._web_url:
            QDesktopServices.openUrl(QUrl(self._web_url))

    def _answer(self, req: dict) -> None:
        self._win.bring_up()
        self._win.answer_request(req)

    def _add_device(self) -> None:
        self._win.bring_up()
        self._win.setup_page.add_device()

    def _open_setup(self) -> None:
        self._win.bring_up()
        self._win.show_page(SETUP_PAGE)

    def _show_session(self) -> None:
        self._win.bring_up()
        self._win.show_page(0)

    def _set_login(self, on: bool) -> None:
        try:
            if on:
                desktop.autostart_enable(tray=True)
            else:
                desktop.autostart_disable()
        except (OSError, RuntimeError) as e:
            self.notify(tr("At login: {e}", e=e), self._open_setup)
        self._autostart_tray = desktop.autostart_mode() == "tray"
        self._win.setup_page.sync_login()
        self._render()

    def _on_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason == QSystemTrayIcon.ActivationReason.Trigger:
            self._win.bring_up()

    # -- notifications ---------------------------------------------------
    def notify(self, text: str, on_click: Callable[[], None] | None = None) -> None:
        """One tray message; a click on it runs ``on_click`` (default:
        bring up the window). Without an active tray: nothing."""
        if self._icon is None:
            return
        self._clicked = on_click or self._win.bring_up
        self._icon.showMessage("podstage", text,
                               QSystemTrayIcon.MessageIcon.Information, 8000)

    def notify_hidden(self) -> None:
        """Once per process, on the first close that hides the window."""
        if not self._hidden_told:
            self._hidden_told = True
            self.notify(tr("podstage keeps running in the tray."))

    def _on_message_clicked(self) -> None:
        fn, self._clicked = self._clicked, self._win.bring_up
        fn()
