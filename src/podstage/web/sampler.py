"""One ``monitor.snapshot`` shared by every viewer of the web service.

A snapshot blocks about 0.4 s and runs podman. Taken per request it would
stall each poll and multiply with the viewers. A daemon thread samples every
``interval`` seconds while :meth:`Sampler.get` was called within
``keepalive`` seconds and ends after that; the next ``get`` starts it again.
"""

import threading
import time
from collections.abc import Callable

from ..core import log, monitor

_log = log.get("web")


class Sampler:
    def __init__(self, sample: Callable[[], monitor.Snapshot] | None = None,
                 interval: float = 2.0, keepalive: float = 10.0) -> None:
        self._sample = sample
        self._interval = interval
        self._keepalive = keepalive
        # A snapshot older than this is not handed out: after an idle spell
        # it describes a session that may have ended long ago.
        self._max_age = 2 * interval
        self._lock = threading.Lock()            # the fields below
        self._snap: monitor.Snapshot | None = None
        self._taken = 0.0
        self._asked = 0.0
        self._thread: threading.Thread | None = None
        # One sample at a time: viewers arriving together wait for it
        # instead of each running podman.
        self._sampling = threading.Lock()

    def get(self) -> monitor.Snapshot:
        """The current snapshot. Samples at once when there is none or the
        last one is older than two intervals; raises what the sample raises
        then."""
        now = time.monotonic()
        with self._lock:
            self._asked = now
            snap = self._snap
            fresh = snap is not None and now - self._taken <= self._max_age
            if self._thread is None:
                self._start()
        if fresh and snap is not None:
            return snap
        return self._refresh(now)

    def running(self) -> bool:
        with self._lock:
            return self._thread is not None

    def _start(self) -> None:
        thread = threading.Thread(target=self._loop, name="podstage-sampler", daemon=True)
        self._thread = thread
        try:
            thread.start()
        except RuntimeError:            # no thread left; get() samples itself
            self._thread = None

    def _take(self) -> monitor.Snapshot:
        # Looked up per call: a test replaces monitor.snapshot.
        return (self._sample or monitor.snapshot)()

    def _refresh(self, asked: float) -> monitor.Snapshot:
        with self._sampling:
            with self._lock:
                if self._snap is not None and self._taken >= asked:
                    return self._snap   # taken while this caller waited
            snap = self._take()
            with self._lock:
                self._snap, self._taken = snap, time.monotonic()
            return snap

    def _loop(self) -> None:
        failing = False
        while True:
            time.sleep(self._interval)
            with self._lock:
                if time.monotonic() - self._asked > self._keepalive:
                    self._thread = None
                    return
            try:
                self._refresh(time.monotonic())
                failing = False
            except Exception:  # noqa: BLE001 - the thread must outlive one bad sample
                if not failing:
                    _log.warning("state sample failed", exc_info=True)
                failing = True
