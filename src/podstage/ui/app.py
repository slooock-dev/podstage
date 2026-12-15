"""podstage server management window (PyQt6).

A single main window — no tray — with sidebar navigation:

  Session    start/stop, live telemetry, stream quality
  Sandboxen  client profiles + isolated Steam HOMEs (create/login/delete)
  Games      non-Steam games per sandbox, folder scan
  Setup      doctor checks with one-click (pkexec) fixes, udev rules install
  Logs       journald tail of the runtime container

Backend logic lives in ``core.*``; the UI only wires it to widgets and keeps
every blocking call on worker threads (see ``ui.workers``). Root-gated steps
go through pkexec — the GUI never needs a terminal.

Started by ``ui.sh`` in a checkout (it picks a Python with PyQt6), by the
``podstage-ui`` script of a pip install, or by the AppImage.
"""

import os
import sys
import traceback

try:
    from PyQt6.QtCore import QCoreApplication, QObject, QTimer, pyqtSignal
    from PyQt6.QtGui import QIcon
    from PyQt6.QtWidgets import (
        QApplication,
        QFrame,
        QHBoxLayout,
        QLabel,
        QListWidget,
        QMainWindow,
        QMessageBox,
        QStackedWidget,
        QVBoxLayout,
        QWidget,
    )
except ImportError:
    print("PyQt6 is not installed. Run via ./ui.sh in a checkout, or: "
          "pip install 'podstage[ui]'", file=sys.stderr)
    raise SystemExit(1)

from .. import __version__, config
from ..config import AppConfig
from ..core import locks, log, monitor, runtime
from . import theme
from .i18n import tr
from .pages.games_page import GamesPage
from .pages.logs_page import LogsPage
from .pages.sandbox_page import SandboxPage
from .pages.session_page import SessionPage
from .pages.setup_page import SetupPage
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


class MainWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("podstage")
        # Start roomy enough that no button/label is clipped, and never let it
        # shrink below where the wider rows (setup checks, session controls +
        # preview) still fit.
        self.resize(1000, 800)
        self.setMinimumSize(920, 680)
        self._ctx = AppContext()
        self._poll: PollWorker | None = None
        self._pool: list = []          # keeps the quit-teardown worker alive
        self._quitting = False         # a quit sequence has started
        self._teardown_done = False    # the container-stop worker finished

        self._session_page = SessionPage(self._ctx)
        self._sandbox_page = SandboxPage(self._ctx)
        self._games_page = GamesPage(self._ctx)
        self._setup_page = SetupPage(self._ctx)
        self._logs_page = LogsPage(self._ctx)
        self._build()

        self._start_poll()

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
        self._nav = QListWidget()
        self._nav.setObjectName("nav")
        self._nav.addItems([tr("Session"), tr("Sandboxes"), tr("Games"), tr("Setup"),
                            tr("Logs")])
        self._nav.currentRowChanged.connect(self._on_nav)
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
                     self._setup_page, self._logs_page):
            self._stack.addWidget(page)
        h.addWidget(self._stack, 1)

        self.setCentralWidget(central)
        self.setStyleSheet(theme.qss())
        self._nav.setCurrentRow(0)

    def _on_nav(self, row: int) -> None:
        self._stack.setCurrentIndex(row)

    # -- polling ---------------------------------------------------------
    def _start_poll(self) -> None:
        self._poll = PollWorker()
        self._poll.updated.connect(self._on_snapshot)
        self._poll.start()

    def _on_snapshot(self, snap: monitor.Snapshot) -> None:
        # Not under a modal dialog: the page that opened it holds config
        # objects from before and writes into them when it returns.
        if QApplication.activeModalWidget() is None:
            self._ctx.reload_if_changed()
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
        # A running session is stopped on a worker so the window stays
        # responsive during ``podman stop``; the window closes once it finishes.
        if self._quitting:
            if self._teardown_done:
                super().closeEvent(event)
            else:
                event.ignore()  # teardown in progress; the worker finalizes
            return
        st = runtime.status()
        if not self._confirm_quit(st):
            event.ignore()
            return
        event.ignore()
        self._quitting = True
        if self._poll is not None:
            self._poll.stop()
            self._poll.wait(1500)
        self._logs_page.shutdown()
        if not st.running:
            self._teardown_done = True
            self.close()
            return
        self._global_state.setText(tr("stopping …"))
        start_action(self._pool, self._stop_container, "Stop",
                     self._on_teardown_done)

    def _confirm_quit(self, st) -> bool:
        """True when the window may close (and stop a running session).

        Refused while a start or stop is in flight: the teardown stop gets
        LockBusy and swallows it, so a container the start brings up keeps
        running after the window closed, without a word.
        """
        if self._session_page.busy() or locks.session_busy():
            QMessageBox.information(
                self, tr("Quit podstage?"),
                tr("A session is starting or stopping. Quit once it has "
                   "finished."))
            return False
        if not st.running:
            return True
        if st.client:
            text = tr("The session of sandbox '{name}' is running. Quitting "
                      "stops the container and ends the stream for whoever "
                      "plays there.\n\nStop it and quit?", name=st.client)
        else:
            text = tr("A streaming session is running. Quitting stops the "
                      "container and ends the stream.\n\nStop it and quit?")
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
            tr("Enable the web service? Devices on your network can then "
               "control podstage after signing in with a one-time code."),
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


def _app_icon() -> QIcon:
    from ..core import desktop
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


def main(argv: list[str] | None = None) -> int:
    log.attach_stdout()
    # Qt plugin dir from ui.sh — deliberately not QT_PLUGIN_PATH: children
    # (xdg-open → kde-open, a host Qt app) would inherit that and abort on
    # the ABI-foreign plugins.
    plugin_path = os.environ.pop("PS_QT_PLUGIN_PATH", "")
    if plugin_path:
        QCoreApplication.addLibraryPath(plugin_path)
    app = QApplication(argv if argv is not None else sys.argv)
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
    from ..core import desktop
    from ..web import service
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
    win = MainWindow()
    win.show()
    if web == "ask":
        QTimer.singleShot(0, win.ask_web_service)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
