"""Worker threads shared by the UI pages.

Every blocking call (telemetry sampling, podman, du, pkexec dialogs, doctor
checks) runs on a QThread so the window never freezes. Pages keep their
workers in a list (``start_action``) so Qt does not garbage-collect a running
thread.
"""

import logging
import threading
import time
from collections.abc import Callable

from PyQt6.QtCore import QThread, pyqtSignal

from ..core import monitor

log = logging.getLogger(__name__)

POLL_MS = 2000
HIDDEN_POLL_MS = 5000


class PollWorker(QThread):
    """Emits a telemetry Snapshot on a timer.

    Visible: every POLL_MS, full snapshot (blocks ~0.4s). Hidden: every
    HIDDEN_POLL_MS, no desktop-conflict scan, and no GPU/CPU sampling unless
    ``set_load(True)``. ``poke()`` cuts the current sleep.

    ``probe`` (set by the tray via ``set_probe``) runs on this thread after a
    snapshot that shows a running session; its result goes to ``probed``. It
    stays unset without a tray: it costs an API call per poll.
    """

    updated = pyqtSignal(object)
    probed = pyqtSignal(object)

    def __init__(self, probe: Callable[[monitor.Snapshot], object] | None = None
                 ) -> None:
        super().__init__()
        self._stop = False
        self._visible = True
        self._load = False
        self._probe = probe
        self._wake = threading.Event()

    def set_visible(self, visible: bool) -> None:
        self._visible = visible
        self._wake.set()

    def set_load(self, load: bool) -> None:
        self._load = load

    def set_probe(self, probe: Callable[[monitor.Snapshot], object] | None) -> None:
        self._probe = probe

    def poke(self) -> None:
        self._wake.set()

    def run(self) -> None:
        while not self._stop:
            self._wake.clear()
            visible = self._visible
            try:
                if visible:
                    snap = monitor.snapshot()
                else:
                    snap = monitor.snapshot(light=not self._load, conflicts=False)
            except Exception as e:  # noqa: BLE001 - a hiccup must not kill polling
                snap = monitor.Snapshot(False, detail=f"monitor error: {e}")
            self.updated.emit(snap)
            probe = self._probe
            if probe is not None and snap.running:
                try:
                    self.probed.emit(probe(snap))
                except Exception as e:  # noqa: BLE001 - a failing probe must not stop polling
                    log.debug("tray probe failed: %s", e)
            self._wake.wait((POLL_MS if visible else HIDDEN_POLL_MS) / 1000)

    def stop(self) -> None:
        self._stop = True
        self._wake.set()


class ActionWorker(QThread):
    """Runs one blocking callable; emits done(ok, message).

    The callable may return a string that becomes the success message
    (otherwise "<label> ok"); raising surfaces the error message.

    With ``reports_progress`` the callable is handed an emitter for the
    ``progress`` signal instead of being called bare. Crossing the thread
    boundary has to go through a signal — a long action (the image build)
    would otherwise leave the window showing the same text for minutes.
    """

    done = pyqtSignal(bool, str)
    progress = pyqtSignal(object)

    def __init__(self, fn: Callable[..., object], label: str,
                 reports_progress: bool = False, background: bool = False) -> None:
        super().__init__()
        self._fn = fn
        self._label = label
        self._reports_progress = reports_progress
        # Read-only work (checks, sizes) that an app restart may wait for
        # instead of refusing.
        self.background = background

    def run(self) -> None:
        try:
            result = (self._fn(self.progress.emit) if self._reports_progress
                      else self._fn())
            msg = result if isinstance(result, str) else f"{self._label} ok"
            self.done.emit(True, msg)
        except Exception as e:  # noqa: BLE001 - surface any failure in the UI
            self.done.emit(False, str(e))


def start_action(pool: list, fn: Callable[..., object], label: str,
                 on_done: Callable[[bool, str], None],
                 on_progress: Callable[[object], None] | None = None,
                 background: bool = False) -> ActionWorker:
    """Start an ActionWorker kept alive in ``pool`` until it finishes.

    ``on_progress`` makes ``fn`` take one argument: the emitter it reports
    through. ``background`` marks read-only work (see ``PoolOwner``).
    """
    worker = ActionWorker(fn, label, reports_progress=on_progress is not None,
                          background=background)
    if on_progress is not None:
        worker.progress.connect(on_progress)

    def _finish(ok: bool, msg: str) -> None:
        if worker in pool:
            pool.remove(worker)
        on_done(ok, msg)

    worker.done.connect(_finish)
    pool.append(worker)
    worker.start()
    return worker


class PoolOwner:
    """Mixin for a page that runs its ActionWorkers in ``self._pool``. A
    QThread destroyed while running aborts the process, so whoever ends the
    app asks here first."""

    _pool: list

    def busy_workers(self) -> int:
        """Running workers that change something; ``background`` ones (checks,
        sizes) are left to :meth:`wait_workers`."""
        return sum(1 for w in self._pool
                   if w.isRunning() and not w.background)

    def wait_workers(self, ms: int) -> bool:
        """Wait up to ``ms`` for every worker; False on a timeout."""
        deadline = time.monotonic() + ms / 1000
        for worker in list(self._pool):
            left = max(0, int((deadline - time.monotonic()) * 1000))
            if not worker.wait(left):
                return False
        return True
