"""Progress output of the core, routed through the ``podstage`` logger.

The CLI and the GUI call :func:`attach_stdout` once, so the text reaches the
terminal as before. A job runner collects the same lines with
:func:`capture`. The logger level is INFO: below that, ``info`` records are
dropped before any handler sees them, and a capture stays empty without an
error.
"""

import logging
import threading
from collections.abc import Iterator
from contextlib import contextmanager

ROOT = "podstage"


def _root() -> logging.Logger:
    logger = logging.getLogger(ROOT)
    logger.setLevel(logging.INFO)
    logger.propagate = False
    return logger


class _StdoutHandler(logging.Handler):
    """Writes through ``print`` so ``capsys`` and a redirected stdout see it."""

    def emit(self, record: logging.LogRecord) -> None:
        print(self.format(record))


class _ListHandler(logging.Handler):
    def __init__(self, lines: list[str], thread_id: int | None) -> None:
        super().__init__(logging.INFO)
        self.lines = lines
        self.thread_id = thread_id

    def emit(self, record: logging.LogRecord) -> None:
        if self.thread_id is None or record.thread == self.thread_id:
            self.lines.append(self.format(record))


_stdout_handler: _StdoutHandler | None = None
_lock = threading.Lock()


def get(name: str) -> logging.Logger:
    """Child logger of ``podstage``."""
    _root()
    return logging.getLogger(f"{ROOT}.{name}")


def attach_stdout() -> None:
    """Print every record to stdout; a second call does nothing."""
    global _stdout_handler
    with _lock:
        if _stdout_handler is not None:
            return
        handler = _StdoutHandler(logging.INFO)
        handler.setFormatter(logging.Formatter("%(message)s"))
        _root().addHandler(handler)
        _stdout_handler = handler


def detach_stdout() -> None:
    """Undo :func:`attach_stdout`."""
    global _stdout_handler
    with _lock:
        if _stdout_handler is not None:
            _root().removeHandler(_stdout_handler)
            _stdout_handler = None


@contextmanager
def capture(lines: list[str], thread_id: int | None = None) -> Iterator[None]:
    """Append each record's message to ``lines``; with ``thread_id`` only
    those logged from that thread."""
    handler = _ListHandler(lines, thread_id)
    handler.setFormatter(logging.Formatter("%(message)s"))
    root = _root()
    root.addHandler(handler)
    try:
        yield
    finally:
        root.removeHandler(handler)
