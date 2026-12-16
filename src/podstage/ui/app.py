"""podstage server management window (PyQt6).

One main window with sidebar navigation, plus a tray icon where the desktop
has a tray (``ui.tray``):

  Session    start/stop, live telemetry, stream quality
  Sandboxen  client profiles + isolated Steam HOMEs (create/login/delete)
  Games      non-Steam games per sandbox, folder scan
  Setup      doctor checks with one-click (pkexec) fixes, udev rules install
  Logs       journald tail of the runtime container
  Devices    devices signed in to the web service, pending access requests

Backend logic lives in ``core.*``; the UI only wires it to widgets and keeps
every blocking call on worker threads (see ``ui.workers``). Root-gated steps
go through pkexec — the GUI never needs a terminal.

Started by ``ui.sh`` in a checkout (it picks a Python with PyQt6), by the
``podstage-ui`` script of a pip install, or by the AppImage.

With an active tray, closing the window hides it and only the tray's Quit
ends the app; without one, closing asks and stops a running session. At
logout (``commitDataRequest``) close accepts without a question and never
stops the session.

A device asking for access without a code (``web.auth.request_access``)
reaches the user through a watch on the web state directory: a tray
message and menu entry, without a tray the answer dialog over the window.
The same watch refreshes the Devices page.
"""

import os
import sys
import time
import traceback
from collections.abc import Callable
from pathlib import Path

try:
    from PyQt6.QtCore import (
        QCoreApplication,
        QFileSystemWatcher,
        QObject,
        QProcess,
        QTimer,
        pyqtSignal,
    )
    from PyQt6.QtGui import QColor, QIcon, QPainter, QPixmap
    from PyQt6.QtNetwork import QLocalServer, QLocalSocket
    from PyQt6.QtWidgets import (
        QApplication,
        QCheckBox,
        QFrame,
        QHBoxLayout,
        QLabel,
        QListWidget,
        QMainWindow,
        QMessageBox,
        QStackedWidget,
        QSystemTrayIcon,
        QVBoxLayout,
        QWidget,
    )
except ImportError:
    print("PyQt6 is not installed. Run via ./ui.sh in a checkout, or: "
          "pip install 'podstage[ui]'", file=sys.stderr)
    raise SystemExit(1)

from .. import __version__, config
from ..config import AppConfig
from ..core import desktop, locks, log, monitor, runtime
from . import theme
from .i18n import tr
from .pages.devices_page import DevicesPage
from .pages.games_page import GamesPage
from .pages.logs_page import LogsPage
from .pages.sandbox_page import SandboxPage
from .pages.session_page import SessionPage
from .pages.setup_page import SetupPage
from .tokens import ERR
from .tray import SETUP_PAGE, TrayController
from .workers import PollWorker, start_action


class AppContext(QObject):
    """Shared config + change notification for all pages.

    Other processes (CLI, web service) write the same file. ``_base`` is the
    file content this config was loaded from or last wrote: ``save`` merges
    the local changes since then onto the file, ``reload_if_changed`` picks
    up foreign writes while nothing local is pending.
    """

    config_changed = pyqtSignal()

    def __init__(self) -> None:
        super().__init__()
        # Revision first: a write between the two reads triggers one
        # needless reload, never a missed one.
        self._rev = config.revision()
        self.config = AppConfig.load_or_seed()
        self._base = self.config.to_dict()
        # Apply the persisted language before any page builds its widgets, so
        # every tr() call below already resolves to the chosen language.
        from .i18n import set_language
        set_language(self.config.language)

    def save(self) -> None:
        """Write the local changes on top of the file. Raises
        ``config.ConfigInvalid`` for an unreadable file, which stays as is;
        the change stays pending in ``self.config``."""
        base, mine = self._base, self.config.to_dict()

        def merge(disk: AppConfig) -> AppConfig:
            merged = AppConfig.from_dict(config.merge3(base, mine, disk.to_dict()))
            vars(disk).update(vars(merged))
            return disk

        # Not advanced past this write: the next tick then loads once and
        # finds either this content or a later foreign write.
        self._rev = config.revision()
        written = config.update(merge)
        self._base = written.to_dict()
        if self._base != mine:
            # Foreign changes merged in. Unchanged, the live objects stay, so
            # a page holding one of them keeps editing the current config.
            self.config = written
        config.follow_home_root(self.config)
        self.config_changed.emit()

    def reload_if_changed(self) -> bool:
        """Adopt the file when another process changed it and no local
        change is pending. Keeps the current config and returns False while
        the file is unreadable."""
        rev = config.revision()
        if rev == self._rev or self.config.to_dict() != self._base:
            return False
        try:
            disk = AppConfig.load()
        except config.ConfigInvalid:
            return False
        self._rev = rev
        if disk.to_dict() == self._base:
            return False          # this process's own write
        self.config, self._base = disk, disk.to_dict()
        config.follow_home_root(disk)
        self.config_changed.emit()
        return True


class _NavList(QListWidget):
    """The navigation list; ``moved_by_user`` fires after a click or key
    press, never for ``setCurrentRow`` from code."""
    moved_by_user = pyqtSignal()

    def mousePressEvent(self, event) -> None:
        super().mousePressEvent(event)
        self.moved_by_user.emit()

    def keyPressEvent(self, event) -> None:
        super().keyPressEvent(event)
        self.moved_by_user.emit()


def _dot_icon(color: str) -> QIcon:
    pix = QPixmap(10, 10)
    pix.fill(QColor(0, 0, 0, 0))
    painter = QPainter(pix)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    painter.setPen(QColor(0, 0, 0, 0))
    painter.setBrush(QColor(color))
    painter.drawEllipse(1, 1, 8, 8)
    painter.end()
    return QIcon(pix)


class MainWindow(QMainWindow):
    def __init__(self, tray_available: Callable[[], bool] =
                 QSystemTrayIcon.isSystemTrayAvailable) -> None:
        super().__init__()
        self.setWindowTitle("podstage")
        # Start roomy enough that no button/label is clipped, and never let it
        # shrink below where the wider rows (setup checks, session controls +
        # preview) still fit.
        self.resize(1000, 800)
        self.setMinimumSize(920, 680)
        self._ctx = AppContext()
        self._tray_available = tray_available
        self.tray: TrayController | None = None        # set by TrayController
        self.poll: PollWorker | None = None
        self.instance_fd: int | None = None            # set by main()
        self.instance_server: QLocalServer | None = None
        self._pool: list = []          # keeps the quit-teardown worker alive
        self._quitting = False         # a quit sequence has started
        self._teardown_done = False    # the container-stop worker finished
        self._session_ending = False   # logout: close without question or stop
        self._on_shown: list[Callable[[], None]] = []
        self._user_moved_nav = False   # a click or key press changed the page
        self._landed = False           # the one automatic jump to Setup is spent
        self.requests: list[dict] = []  # pending access requests, as shown
        self._requests_seen: set[str] = set()

        self._session_page = SessionPage(self._ctx)
        self._session_page.reveal = self._reveal_session
        self._sandbox_page = SandboxPage(self._ctx)
        self._games_page = GamesPage(self._ctx)
        self._setup_page = SetupPage(self._ctx, tray_available)
        self._setup_page.move_appimage = self.keep_in_applications
        self._logs_page = LogsPage(self._ctx)
        self._devices_page = DevicesPage(self._ctx)
        self._devices_page.add_device = lambda: self._setup_page.add_device()
        self._devices_page.open_setup = lambda: self.show_page(SETUP_PAGE)
        self._build()

        self._start_poll()
        self._ctx.config_changed.connect(self.apply_poll_mode)
        self._watch_requests()

    @property
    def ctx(self) -> AppContext:
        return self._ctx

    @property
    def session_page(self) -> SessionPage:
        return self._session_page

    @property
    def setup_page(self) -> SetupPage:
        return self._setup_page

    def bring_up(self) -> None:
        """Raise the window for a second start or a tray click."""
        if self.isMinimized():
            self.showNormal()
        self.show()
        self.raise_()
        self.activateWindow()

    def show_page(self, row: int) -> None:
        self._nav.setCurrentRow(row)

    def _reveal_session(self) -> None:
        self.bring_up()
        self.show_page(0)

    # -- layout ----------------------------------------------------------
    def _build(self) -> None:
        central = QWidget()
        h = QHBoxLayout(central)
        h.setContentsMargins(0, 0, 0, 0)
        h.setSpacing(0)

        sidebar = QFrame()
        sidebar.setObjectName("sidebar")
        sidebar.setFixedWidth(160)
        side = QVBoxLayout(sidebar)
        side.setContentsMargins(12, 16, 12, 12)
        side.setSpacing(8)
        brand = QLabel("podstage")
        brand.setObjectName("brand")
        side.addWidget(brand)
        self._nav = _NavList()
        self._nav.setObjectName("nav")
        # The web Manage shell's order (assets/web/js/manage/shell.mjs).
        self._nav.addItems([tr("Session"), tr("Sandboxes"), tr("Games"), tr("Setup"),
                            tr("Logs"), tr("Devices")])
        self._nav.currentRowChanged.connect(self._on_nav)
        self._nav.moved_by_user.connect(self._on_nav_by_user)
        side.addWidget(self._nav, 1)
        self._global_state = QLabel(tr("○ stopped"))
        self._global_state.setObjectName("globalState")
        self._global_state.setWordWrap(True)  # "running | <profile>" exceeds 160 px
        side.addWidget(self._global_state)
        version = QLabel(f"v{__version__}")
        version.setProperty("muted", True)
        side.addWidget(version)
        h.addWidget(sidebar)

        self._stack = QStackedWidget()
        for page in (self._session_page, self._sandbox_page, self._games_page,
                     self._setup_page, self._logs_page, self._devices_page):
            self._stack.addWidget(page)
        h.addWidget(self._stack, 1)

        self.setCentralWidget(central)
        self.setStyleSheet(theme.qss())
        self._nav.setCurrentRow(0)
        self._setup_page.checked.connect(self._on_setup_checked)

    def _on_nav(self, row: int) -> None:
        self._stack.setCurrentIndex(row)

    def _on_nav_by_user(self) -> None:
        self._user_moved_nav = True

    def _on_setup_checked(self, fails: int, _warns: int) -> None:
        """A dot on Setup while a check fails; the first failing result of
        this process opens Setup unless the user already picked a page.
        ``checked`` fires more than once per render: the latch, not the
        emission count, makes the jump single."""
        item = self._nav.item(SETUP_PAGE)
        if item is not None:
            item.setIcon(_dot_icon(ERR) if fails > 0 else QIcon())
        if fails > 0 and not self._landed and not self._user_moved_nav:
            self.show_page(SETUP_PAGE)
        if fails > 0:
            self._landed = True

    # -- access requests -------------------------------------------------
    def _watch_requests(self) -> None:
        """Re-read the pending requests on every write in the web state
        directory (``auth`` replaces its files by rename) and once a
        request expires, which writes nothing. The read takes no lock and
        writes nothing (``auth.pending_requests``): the watch cannot
        trigger itself. A directory that cannot be created leaves the
        requests to the web UI and the CLI, silently."""
        from ..web import auth
        self._requests_timer = QTimer(self)
        self._requests_timer.setSingleShot(True)
        self._requests_timer.timeout.connect(self.check_requests)
        self._requests_watch = QFileSystemWatcher(self)
        try:
            auth.WEB_DIR.mkdir(mode=0o700, parents=True, exist_ok=True)
        except OSError:
            return
        self._requests_watch.addPath(str(auth.WEB_DIR))
        self._requests_watch.directoryChanged.connect(self.check_requests)
        self._ctx.config_changed.connect(self.check_requests)
        QTimer.singleShot(0, self.check_requests)

    def check_requests(self) -> None:
        """Hand the pending requests to the Setup page, the Devices page and
        the tray; a new one becomes a tray message, without a tray the
        answer dialog.
        Switched off (``[web] access_requests``), none is offered."""
        from ..web import auth
        pending = auth.pending_requests() if self._ctx.config.web.access_requests else []
        self.requests = pending
        self._setup_page.show_requests(pending)
        self._devices_page.show_requests(pending)
        if self.tray is not None:
            self.tray.on_requests(pending)
        if pending:
            first = min(int(r.get("created") or 0) for r in pending)
            left = first + auth.REQUEST_TTL + 2 - time.time()
            self._requests_timer.start(max(1000, int(left * 1000)))
        new = [r for r in pending if r.get("id") not in self._requests_seen]
        self._requests_seen.update(str(r.get("id")) for r in new)
        if not new:
            return
        req = new[-1]
        if self.tray is not None and self.tray.active:
            self.tray.notify_request(req)
        else:
            QApplication.alert(self)
            self.when_shown(lambda: self.answer_request(req))

    def answer_request(self, req: dict) -> None:
        """The answer dialog for ``req``, if it still waits."""
        if req.get("id") not in {r.get("id") for r in self.requests}:
            return
        self._setup_page.answer_request(req)
        self.check_requests()

    # -- polling ---------------------------------------------------------
    def _start_poll(self) -> None:
        self.poll = PollWorker()
        self.poll.set_visible(False)   # not shown yet; showEvent switches
        self.poll.updated.connect(self._on_snapshot)
        self.poll.start()

    def apply_poll_mode(self, visible: bool | None = None) -> None:
        """Full poll while visible. Hidden: light poll, GPU/CPU sampled only
        for a tray that shows the load always (``tray_load``)."""
        if self.poll is None:
            return
        if visible is None:
            visible = self.isVisible()
        tray = self.tray is not None and self.tray.active
        self.poll.set_visible(visible)
        self.poll.set_load(visible or (tray and self._ctx.config.tray_load == "always"))
        self.poll.poke()

    def showEvent(self, event) -> None:
        super().showEvent(event)
        # A shown window means no logout is under way (a cancelled one
        # leaves the flag set otherwise, and close would skip the question).
        self._session_ending = False
        if self.tray is not None:
            self.tray.window_shown()
        # Pages skipped every snapshot while hidden: poll at once.
        self.apply_poll_mode(True)
        pending, self._on_shown = self._on_shown, []
        for fn in pending:
            QTimer.singleShot(0, fn)

    def when_shown(self, fn: Callable[[], None]) -> None:
        """Run ``fn`` once the window is visible: on the next loop turn, or
        after the next show. A dialog over the hidden window has no
        transient parent; closing it can end the app, and at login nobody
        expects it."""
        if self.isVisible():
            QTimer.singleShot(0, fn)
        else:
            self._on_shown.append(fn)

    def hideEvent(self, event) -> None:
        super().hideEvent(event)
        self.apply_poll_mode(False)

    def _on_snapshot(self, snap: monitor.Snapshot) -> None:
        # Not under a modal dialog: the page that opened it holds config
        # objects from before and writes into them when it returns.
        if QApplication.activeModalWidget() is None:
            self._ctx.reload_if_changed()
        # Pages before the tray: the tray reads the Session page's own_stop.
        if self.isVisible():
            self._render_snapshot(snap)
        if self.tray is not None:
            self.tray.on_snapshot(snap)

    def _render_snapshot(self, snap: monitor.Snapshot) -> None:
        self._session_page.on_snapshot(snap)
        self._sandbox_page.on_snapshot(snap)
        if snap.running:
            owner = f" | {snap.client_profile}" if snap.client_profile else ""
            self._global_state.setText(tr("● running") + owner)
            self._global_state.setProperty("state", "running")
        else:
            self._global_state.setText(tr("○ stopped"))
            self._global_state.setProperty("state", "stopped")
        theme.repolish(self._global_state)

    def mousePressEvent(self, event) -> None:
        """Clicking empty space drops the focus from whatever field holds it.

        Qt keeps the caret in a field until another focusable widget takes
        it. Widgets that do not accept mouse presses let the event bubble up
        here, which is the "clicked on nothing" case. Clearing focus also
        fires editingFinished, so a typed value is committed.
        """
        focused = self.focusWidget()
        if focused is not None:
            focused.clearFocus()
        super().mousePressEvent(event)

    # -- lifecycle -------------------------------------------------------
    def closeEvent(self, event) -> None:
        # QApplication.quit() sends a close event too and aborts on a
        # refusal, so the flags decide, never event.spontaneous().
        if self._session_ending:
            # Logout: a question would block it, a stop would end the stream.
            super().closeEvent(event)
            return
        if self._quitting:
            if self._teardown_done:
                super().closeEvent(event)
            else:
                event.ignore()  # teardown in progress; the worker finalizes
            return
        if self.tray is not None and self.tray.present():
            self.hide()
            event.ignore()
            self.tray.notify_hidden()
            return
        # No tray (or its host is gone: hiding would leave nothing to quit
        # with): a running session is stopped on a worker so the window
        # stays responsive during ``podman stop``; it closes once that ends.
        st = runtime.status()
        if not self._confirm_quit(st):
            event.ignore()
            return
        event.ignore()
        self._quitting = True
        if self.poll is not None:
            self.poll.stop()
            self.poll.wait(1500)
        self._logs_page.shutdown()
        if not st.running:
            self._teardown_done = True
            self.close()
            self._quit_past_tray()
            return
        self._global_state.setText(tr("stopping …"))
        start_action(self._pool, self._stop_container, "Stop",
                     self._on_teardown_done)

    def request_quit(self) -> None:
        """Quit from the tray. Refused like closing while a start or stop
        runs. A running session asks: keep streaming (default; the container
        outlives the app), stop and quit, or cancel."""
        if self._quitting:
            return
        if self._session_page.busy() or locks.session_busy():
            QMessageBox.information(
                self._dialog_parent(), tr("Quit podstage?"),
                tr("Session is starting or stopping. Quit afterwards."))
            return
        st = runtime.status()
        if st.running:
            choice = self._ask_quit_running(st)
            if choice == "stop":
                self._quit_stopping()
                return
            if choice != "keep":
                return
        self._quit_keeping()

    def _dialog_parent(self) -> QWidget | None:
        # A dialog over the hidden window would be parented to nothing visible.
        return self if self.isVisible() else None

    def _ask_quit_running(self, st) -> str:
        """"keep", "stop" or "" (cancelled)."""
        text = (tr("The session of '{name}' is running.", name=st.client) if st.client
                else tr("A streaming session is running."))
        box = QMessageBox(QMessageBox.Icon.Question, tr("Quit podstage?"), text,
                          parent=self._dialog_parent())
        keep = box.addButton(tr("Quit, keep streaming"),
                             QMessageBox.ButtonRole.AcceptRole)
        stop = box.addButton(tr("Stop the session and quit"),
                             QMessageBox.ButtonRole.DestructiveRole)
        cancel = box.addButton(tr("Cancel"), QMessageBox.ButtonRole.RejectRole)
        box.setDefaultButton(keep)
        box.setEscapeButton(cancel)
        box.exec()
        clicked = box.clickedButton()
        return "keep" if clicked is keep else "stop" if clicked is stop else ""

    def _stop_background(self) -> None:
        """Stop the poll thread and the log tail. Idempotent; also run on
        aboutToQuit: a hidden window gets no close event when the app quits
        (logout), and a QThread destroyed while running aborts the exit."""
        if self.poll is not None:
            self.poll.stop()
            self.poll.wait(1500)
        self._logs_page.shutdown()

    def _quit_keeping(self) -> None:
        """End the app, leave the container running. ``_teardown_done``
        must be set: quit() sends a close event that the quitting branch of
        closeEvent refuses otherwise, and the quit aborts without a word."""
        self._quitting = True
        self._teardown_done = True
        self._stop_background()
        app = QApplication.instance()
        if app is not None:
            app.quit()

    def _quit_stopping(self) -> None:
        self._quitting = True
        self._stop_background()
        self._global_state.setText(tr("stopping …"))
        start_action(self._pool, self._stop_container, "Stop",
                     self._on_teardown_done)

    def allow_session_end(self, *_manager) -> None:
        """Connected to ``commitDataRequest``: from now on close accepts
        without a question and without a stop."""
        self._session_ending = True

    def _confirm_quit(self, st) -> bool:
        """True when the window may close (and stop a running session).

        Refused while a start or stop is in flight: the teardown stop gets
        LockBusy and swallows it, so a container the start brings up keeps
        running after the window closed, without a word.
        """
        if self._session_page.busy() or locks.session_busy():
            QMessageBox.information(
                self, tr("Quit podstage?"),
                tr("Session is starting or stopping. Quit afterwards."))
            return False
        if not st.running:
            return True
        if st.client:
            text = tr("Sandbox '{name}' is streaming. Quitting stops it."
                      "\n\nStop and quit?", name=st.client)
        else:
            text = tr("A session is streaming. Quitting stops it."
                      "\n\nStop and quit?")
        answer = QMessageBox.warning(
            self, tr("Quit podstage?"), text,
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
            QMessageBox.StandardButton.Cancel)
        return answer == QMessageBox.StandardButton.Yes

    def ask_web_service(self) -> None:
        """The one-time question for an install whose config predates the
        web service. Escape counts as No: the answer is stored either way,
        so the question does not come back."""
        from ..web import service
        answer = QMessageBox.question(
            self, tr("Web service"),
            tr("Enable the web service for browser and client control from "
               "the LAN?"),
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.Yes)
        fn = service.enable if answer == QMessageBox.StandardButton.Yes else service.disable

        def _done(ok: bool, msg: str) -> None:
            self._ctx.reload_if_changed()
            self._setup_page.refresh_web_card()
            if not ok:
                QMessageBox.warning(self, tr("Web service"),
                                    tr("Web service: {e}", e=msg))

        start_action(self._pool, fn, "Web service", _done)

    def offer_login_start(self) -> None:
        """The one-time question for the tray login entry. Escape counts as
        No; either answer is stored so it does not come back. An existing
        window entry is replaced only on Yes."""
        if (self._ctx.config.login_start_offered or not self._tray_available()
                or desktop.autostart_mode() == "tray"):
            return
        Btn = QMessageBox.StandardButton
        box = QMessageBox(QMessageBox.Icon.Question, tr("Start at login"),
                          tr("Start podstage at login, minimized to the tray?"),
                          Btn.Yes | Btn.No, self)
        box.setDefaultButton(Btn.No)
        box.setEscapeButton(Btn.No)
        image = desktop.appimage_path()
        move = None
        if image is not None and desktop.in_downloads(image):
            # Parented: the box owns it. A Python-owned checkbox is deleted
            # with its wrapper while the box still points at it.
            move = QCheckBox(tr("Also move the AppImage to ~/Applications"), box)
            move.setChecked(True)
            box.setCheckBox(move)
        box.exec()
        yes = box.standardButton(box.clickedButton()) == Btn.Yes
        moving = move is not None and move.isChecked()
        box.deleteLater()
        if yes:
            try:
                desktop.autostart_enable(tray=True)
            except (OSError, RuntimeError) as e:
                QMessageBox.warning(self, tr("Start at login"),
                                    tr("At login: {e}", e=e))
            self._setup_page.sync_login()
        self._ctx.config.login_start_offered = True
        self._ctx.save()
        # Either answer: the restart rewrites the entry written above.
        if moving:
            self._move_after_window_work()

    def _move_after_window_work(self) -> None:
        """The move ticked in the login offer, once the window's own workers
        (the web service question's enable just before) and their dialogs
        are done. Refused there instead, the ticked box would be lost: the
        offer does not come back. Page actions still refuse it."""
        if self._pool or QApplication.activeModalWidget() is not None:
            QTimer.singleShot(200, self._move_after_window_work)
            return
        self.keep_in_applications()

    def keep_in_applications(self, done: Callable[[bool], None] | None = None) -> None:
        """Move the AppImage to ~/Applications on a worker, then restart from
        there. Refused while a session starts or stops or any page action
        runs: the restart ends this process and the action with it, a save
        sync halfway. Background workers (checks, sizes) are waited for in
        :meth:`restart_from`. ``done(False)`` after a refusal or a failed
        move, each with a dialog."""
        def finish(ok: bool) -> None:
            if done is not None:
                done(ok)

        acting = (self._setup_page.busy()
                  or any(page.busy_workers() for page in self._pages())
                  or any(w.isRunning() for w in self._pool))
        refusal = (tr("A session is starting or stopping.")
                   if self._session_page.busy() or locks.session_busy()
                   else tr("An action is still running.") if acting
                   else "")
        if refusal:
            QMessageBox.information(self._dialog_parent(), tr("Move the AppImage"),
                                    refusal)
            finish(False)
            return

        def moved(ok: bool, msg: str) -> None:
            if not ok:
                QMessageBox.warning(self._dialog_parent(), tr("Move the AppImage"),
                                    tr("Not moved: {e}", e=msg))
                finish(False)
                return
            finish(True)
            self.restart_from(Path(msg))

        start_action(self._pool, lambda: str(desktop.move_appimage()),
                     "Move the AppImage", moved)

    def _pages(self) -> tuple:
        return (self._session_page, self._sandbox_page, self._games_page,
                self._setup_page)

    def restart_from(self, path: Path) -> None:
        """Start ``path`` and quit this process, the session left running.
        Lock and socket go first, or the new process only raises this one and
        exits. Page workers still running after 30 s, or a failed start, keep
        this process on the moved file, with lock and socket."""
        from . import instance
        # The startup checks or sizes may still run: a QThread destroyed
        # while running aborts the exit with a core dump.
        deadline = time.monotonic() + 30
        for page in self._pages():
            left = max(0, int((deadline - time.monotonic()) * 1000))
            if not page.wait_workers(left):
                self._stay_after_move(path, tr(
                    "Moved to {path}. An action is still running: restart "
                    "podstage once it has finished.", path=path))
                return
        if self.instance_server is not None:
            self.instance_server.close()
            self.instance_server = None
        if self.instance_fd is not None:
            instance.release(self.instance_fd)
            self.instance_fd = None
        args = [] if self.isVisible() else [desktop.TRAY_ARG]
        started, _pid = QProcess.startDetached(str(path), args)
        if not started:
            self.instance_fd = instance.acquire()
            if self.instance_fd is None:
                # Someone else became primary meanwhile; serving the socket
                # now would take it from that process.
                print("[podstage] instance lock taken by another start; this "
                      "window no longer answers second starts", file=sys.stderr)
            else:
                self.instance_server = serve_instance(self)
            self._stay_after_move(path, tr(
                "Moved to {path}, but it did not start. Start podstage from "
                "there.", path=path))
            return
        self._quit_keeping()

    def _stay_after_move(self, path: Path, text: str) -> None:
        """Keep running from the moved file. Entries and the web unit follow
        it now: left on the old path, the menu entry and the unit start a
        file that is gone, silently."""
        from ..web import service
        os.environ["APPIMAGE"] = str(path)
        try:
            desktop.refresh_entries()
            service.ensure_default()
        except (OSError, RuntimeError) as exc:
            print(f"[podstage] entries not moved: {exc}", file=sys.stderr)
        self._setup_page.sync_appimage()
        QMessageBox.warning(self._dialog_parent(), tr("Move the AppImage"), text)

    @staticmethod
    def _stop_container() -> str:
        try:
            runtime.stop(timeout=5)
        except RuntimeError:
            pass  # best-effort teardown on quit
        return "stopped"

    def _on_teardown_done(self, _ok: bool, _msg: str) -> None:
        self._teardown_done = True
        self.close()
        self._quit_past_tray()

    def _quit_past_tray(self) -> None:
        """An active tray turned quit-on-last-close off; the closed window
        alone does not end the app then."""
        if self.tray is not None and self.tray.active:
            app = QApplication.instance()
            if app is not None:
                app.quit()


def connect_app(win: MainWindow, app: QApplication) -> None:
    """Logout lets close pass without question or stop; any quit stops the
    window's threads first."""
    app.commitDataRequest.connect(win.allow_session_end)
    app.aboutToQuit.connect(win._stop_background)


def _app_icon() -> QIcon:
    if desktop.ICON_SRC.exists():
        return QIcon(str(desktop.ICON_SRC))
    return QIcon.fromTheme("applications-games")


def _excepthook(exc_type, exc, tb) -> None:
    """PyQt6 aborts the whole process on an exception that escapes a slot,
    unless sys.excepthook is replaced. One failed action (a config save, a
    probe) must not take down the window and the session state it shows, so
    the traceback goes to stderr and the message into a dialog."""
    traceback.print_exception(exc_type, exc, tb)
    if QApplication.instance() is not None:
        QMessageBox.critical(None, "podstage", f"{exc_type.__name__}: {exc}")


def _missing_runtime_deps() -> list[str]:
    """Core runtime deps absent from the interpreter ui.sh picked. ui.sh
    selects by PyQt6 alone, so a Python upgrade that moves PyQt6 but not
    tomli-w only surfaces at the first config save otherwise."""
    try:
        import tomli_w  # noqa: F401
    except ImportError:
        return ["tomli-w"]
    return []


def serve_instance(win: MainWindow) -> QLocalServer:
    """Listen for messages from later starts and bring the window up on
    ``show``. The caller owns the returned server."""
    from . import instance
    QLocalServer.removeServer(str(instance.socket_path()))
    server = QLocalServer(win)
    if not server.listen(str(instance.socket_path())):
        print(f"[podstage] instance socket not listening: {server.errorString()}",
              file=sys.stderr)

    def on_connection() -> None:
        sock = server.nextPendingConnection()
        if sock is None:
            return

        def read() -> None:
            cmd, token = instance.decode(bytes(sock.readAll().data()))
            if cmd == "show":
                if token:
                    os.environ["XDG_ACTIVATION_TOKEN"] = token
                win.bring_up()
            sock.disconnectFromServer()

        sock.readyRead.connect(read)
        sock.disconnected.connect(sock.deleteLater)

    server.newConnection.connect(on_connection)
    return server


def _notify_running(tray: bool) -> None:
    from . import instance
    sock = QLocalSocket()
    deadline = time.monotonic() + 2
    while True:
        sock.connectToServer(str(instance.socket_path()))
        if sock.waitForConnected(500):
            break
        if time.monotonic() >= deadline:
            print("[podstage] another podstage is running but did not answer",
                  file=sys.stderr)
            return
        time.sleep(0.2)
    sock.write(instance.encode("tray") if tray else instance.encode(
        "show", os.environ.get("XDG_ACTIVATION_TOKEN", "")))
    sock.waitForBytesWritten(2000)
    sock.disconnectFromServer()


def schedule_questions(win: MainWindow, web: str, tray: bool) -> None:
    """One question at a time: the web service, then the login entry.
    Both wait until the window is shown; a tray start asks the web question
    at the first show (tray click, second start, the window after the tray
    wait) and never offers the login entry."""
    def questions() -> None:
        if web == "ask":
            win.ask_web_service()
        if not tray:
            win.offer_login_start()

    win.when_shown(questions)


def main(argv: list[str] | None = None) -> int:
    log.attach_stdout()
    # Qt plugin dir from ui.sh — deliberately not QT_PLUGIN_PATH: children
    # (xdg-open → kde-open, a host Qt app) would inherit that and abort on
    # the ABI-foreign plugins.
    plugin_path = os.environ.pop("PS_QT_PLUGIN_PATH", "")
    if plugin_path:
        QCoreApplication.addLibraryPath(plugin_path)
    args = list(argv if argv is not None else sys.argv)
    tray = desktop.TRAY_ARG in args
    args = [a for a in args if a != desktop.TRAY_ARG]
    app = QApplication(args)
    app.setApplicationName("podstage")
    app.setDesktopFileName("podstage")  # Wayland maps the window to the .desktop icon
    app.setWindowIcon(_app_icon())
    sys.excepthook = _excepthook
    missing = _missing_runtime_deps()
    if missing:
        QMessageBox.critical(None, "podstage", tr(
            "This Python lacks {pkgs}, so podstage cannot save its settings. "
            "Install it for this interpreter:\n\n{cmd}",
            pkgs=", ".join(missing),
            cmd=f"{sys.executable} -m pip install --user {' '.join(missing)}"))
        return 1
    from ..web import service
    from . import instance
    # Before the instance check on every start: the last-started launcher
    # owns the entries and the unit, also when it only raises a running window.
    try:
        config.pin_sessions_home_root()
        desktop.refresh_entries()
    except (OSError, RuntimeError) as exc:
        print(f"[podstage] startup housekeeping failed: {exc}", file=sys.stderr)
    # Here and not in MainWindow: the offscreen smoke builds the window
    # directly and must not create a unit on the developer's machine.
    web = "off"
    try:
        web = service.ensure_default()
    except (OSError, RuntimeError) as exc:
        print(f"[podstage] web service not set up: {exc}", file=sys.stderr)
    fd = instance.acquire()
    if fd is None:
        _notify_running(tray)
        return 0
    # One source for the Setup page and the tray controller.
    tray_available = QSystemTrayIcon.isSystemTrayAvailable
    win = MainWindow(tray_available=tray_available)
    win.instance_fd = fd
    win.instance_server = serve_instance(win)
    controller = TrayController(win, app, available=tray_available)
    connect_app(win, app)
    if not tray:
        win.show()
    elif not controller.active:
        # Never an invisible app: no tray host within the wait, the window.
        controller.wait_for_tray(win.show)
    schedule_questions(win, web, tray)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
