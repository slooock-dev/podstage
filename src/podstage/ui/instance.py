"""Single-instance primitives for the GUI (stdlib only, no PyQt6).

The flock on ``ui.lock`` decides who is primary, not the socket, so two starts
at login cannot both become primary. The socket carries one line per message
from a second start to the primary. A stale socket file is removed by the
primary only. A second start retries the connect for about 2 s and prints one
stderr line when nothing was delivered; the primary prints one stderr line when
``listen`` fails, so a lost raise is never silent. The lock fd must stay open for the process
lifetime; closing it hands the primary role to the next start.
"""

import fcntl
import os
from pathlib import Path

from .. import config

SOCKET_NAME = "ui.sock"
_LOCK_NAME = "ui.lock"
_CMDS = ("show", "tray")


def runtime_dir() -> Path:
    """``$XDG_RUNTIME_DIR/podstage-ui``, else ``DATA_DIR/ui-runtime``, mode 0700.
    Never ``config.RUNTIME_SHARE_DIR``: that one is bind-mounted rw into the
    session container, where sandbox code could drop the lock or inject
    messages."""
    base = os.environ.get("XDG_RUNTIME_DIR")
    path = Path(base) / "podstage-ui" if base else config.DATA_DIR / "ui-runtime"
    path.mkdir(parents=True, exist_ok=True)
    path.chmod(0o700)
    return path


def socket_path() -> Path:
    return runtime_dir() / SOCKET_NAME


def acquire(path: Path | None = None) -> int | None:
    """Take the instance lock. The fd on success, None when another process
    holds it."""
    lock = path if path is not None else runtime_dir() / _LOCK_NAME
    fd = os.open(lock, os.O_RDWR | os.O_CREAT, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(fd)
        return None
    return fd


def release(fd: int) -> None:
    """Drop the lock so the next start becomes primary."""
    try:
        os.close(fd)
    except OSError:
        pass


def encode(cmd: str, token: str = "") -> bytes:
    if cmd == "show" and token:
        return f"show {token}\n".encode()
    return f"{cmd}\n".encode()


def decode(data: bytes) -> tuple[str, str]:
    """``(cmd, token)``; unknown or malformed input gives ``("", "")``."""
    try:
        line = data.decode("ascii").split("\n", 1)[0].strip()
    except UnicodeDecodeError:
        return "", ""
    cmd, _, token = line.partition(" ")
    if cmd not in _CMDS or (cmd == "tray" and token):
        return "", ""
    if token and not all(c.isalnum() or c in "-_." for c in token):
        token = ""
    return cmd, token
