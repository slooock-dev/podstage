"""Cross-process advisory locks on files.

``flock`` binds to the open file description: every ``file_lock`` opens the
file afresh, so a second holder is refused whether it is another process or
another thread of this one. The kernel drops the lock when the holder exits,
crashed or not; nothing stale is left to clean up. Keep lock files in place:
unlinking one while held lets the next opener lock a fresh inode beside the
held one, and both hold "the" lock.
"""

import fcntl
import time
from collections.abc import Iterator
from contextlib import AbstractContextManager, contextmanager
from pathlib import Path

from .. import config

SESSION_LOCK = config.DATA_DIR / "runtime" / "session.lock"
SESSION_BUSY = "another podstage process is starting or stopping the session"
_POLL = 0.1
# What a session start, stop or maintenance step waits for the session lock.
# session_busy() holds it for microseconds; taken with no wait, a start that
# coincides with such a probe (a web state poll) is refused as busy with no
# other starter. A real start holds the lock for minutes, so busy stays busy.
SESSION_WAIT = 0.5


class LockBusy(RuntimeError):
    """The lock is held elsewhere and did not come free within ``wait``."""


@contextmanager
def _held(path: Path, wait: float, busy: str) -> Iterator[None]:
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "a") as f:            # closing releases the lock
        deadline = time.monotonic() + wait
        while True:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise LockBusy(busy) from None
                time.sleep(_POLL)
        yield


def file_lock(path: Path, *, wait: float = 0.0) -> AbstractContextManager[None]:
    """Hold an exclusive lock on ``path`` (parents created). Polls every
    0.1 s for up to ``wait`` seconds, then raises :class:`LockBusy`."""
    return _held(path, wait, f"{path} is locked by another process")


def session_lock(*, wait: float = 0.0) -> AbstractContextManager[None]:
    """The lock around session start and stop. Raises :class:`LockBusy`
    naming the session."""
    return _held(SESSION_LOCK, wait, SESSION_BUSY)


def session_busy() -> bool:
    """True while the session lock is held, by this process included. Takes
    and releases it at once; creates nothing when no lock file exists
    (nobody can hold it)."""
    if not SESSION_LOCK.exists():
        return False
    try:
        with session_lock():
            return False
    except LockBusy:
        return True
