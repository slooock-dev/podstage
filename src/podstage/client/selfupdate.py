"""The client's self-update from the host's client package.

Files in :data:`state.DATA_DIR`: ``podstage.AppImage`` (what ``launch.sh``
runs), ``podstage.AppImage.prev`` (the one before the last update),
``podstage.AppImage.new`` (a download under check), ``update-pending`` (the
rollback marker) and ``launch.sh``.

The running AppImage is never written to: a write fails with ETXTBSY, and
the process keeps its FUSE mount of the old file anyway. The new file is
renamed over it on the same filesystem and the caller re-executes
``launch.sh`` by path; a re-exec through ``/proc/self/exe`` would start the
old, deleted file again. ``launch.sh`` rolls back to ``.prev`` when the new
client never got to :func:`confirm_started`.
"""

import contextlib
import hashlib
import os
import shutil
import subprocess
import tempfile
from collections.abc import Callable
from pathlib import Path

from . import state
from .api import HostApi
from .state import ClientState

PACKAGE_PATH = "/client/podstage.AppImage"
CURRENT = "podstage.AppImage"
PREV = "podstage.AppImage.prev"
NEW = "podstage.AppImage.new"
MARKER = "update-pending"
LAUNCHER = "launch.sh"

# The trial run starts the whole AppImage (FUSE mount, Python start).
TRIAL_TIMEOUT = 60


class UpdateError(Exception):
    """The update was not installed; the current client is untouched."""


class NoLauncher(UpdateError):
    """``launch.sh`` is missing: nothing could start the new client."""


def _dir(data_dir: Path | None) -> Path:
    return state.DATA_DIR if data_dir is None else data_dir


def decide(own_version: str, own_api: int, hello: dict, st: ClientState) -> str:
    """``"none"``, ``"offer"`` (another version, same API level: the user may
    postpone) or ``"required"`` (another API level: this client cannot talk
    to the host). Any other version counts, a downgrade too: the client
    runs the host's release. A version whose update failed (``apply``'s
    check, or a rollback seen by :func:`note_start`) is not offered again;
    a required one is. "Later" is not stored here: the window keeps it for
    the running client only."""
    if not isinstance(hello.get("client"), dict):
        return "none"
    version = hello.get("version")
    if version == own_version:
        return "none"
    if hello.get("api") != own_api:
        return "required"
    if version in st.declined_versions:
        return "none"
    return "offer"


def menu_version(own_version: str, own_api: int, hello: dict, st: ClientState) -> str:
    """The host's version for the menu's update entry, "" for none: the
    versions :func:`decide` offers or requires, a postponed one included."""
    if decide(own_version, own_api, hello, st) == "none":
        return ""
    return str(hello.get("version") or "")


def note_start(own_version: str, st: ClientState) -> None:
    """At start: a pending update that is not the running version did not
    come up (``launch.sh`` rolled back), so it is declined for good. On the
    pending version itself ``pending_version`` stays set until
    :func:`confirm_started`: a new client that crashes before that is rolled
    back, and the old one then declines it here."""
    if st.pending_version and st.pending_version != own_version:
        st.decline(st.pending_version)
        st.pending_version = ""
        st.save()


def confirm_started(st: ClientState, data_dir: Path | None = None) -> None:
    """The client runs and reached its host: the update came up, no rollback
    on the next launch. ``pending_version`` is cleared first: a crash
    before the marker goes rolls back without declining, since this
    version did come up."""
    if st.pending_version:
        st.pending_version = ""
        st.save()
    (_dir(data_dir) / MARKER).unlink(missing_ok=True)


def clean(data_dir: Path | None = None) -> None:
    """Remove a leftover ``.new`` and the temp files of a killed download or
    ``.prev`` copy."""
    d = _dir(data_dir)
    (d / NEW).unlink(missing_ok=True)
    if d.is_dir():
        for tmp in d.glob(f".{CURRENT}.*"):
            tmp.unlink(missing_ok=True)


def _keep_prev(current: Path, prev: Path) -> None:
    """``prev`` holds the bytes of ``current``; ``current`` stays in place
    throughout, so ``launch.sh`` always finds a client."""
    prev.unlink(missing_ok=True)
    try:
        os.link(current, prev)
        return
    except OSError:
        pass
    # No hard links on this filesystem: a copy, never a rename of current.
    fd, tmp = tempfile.mkstemp(dir=prev.parent, prefix=f".{prev.name}.")
    os.close(fd)
    try:
        shutil.copy(current, tmp)
        os.replace(tmp, prev)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise


def _sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def _check(new: Path, pkg: dict, version: str, run) -> None:
    size = new.stat().st_size
    if size != pkg.get("size"):
        raise UpdateError(f"the package has {size} bytes, the host announced {pkg.get('size')}")
    if _sha256(new) != pkg.get("sha256"):
        raise UpdateError("the package does not match the host's sha256")
    new.chmod(0o755)
    try:
        # errors="replace": undecodable output fails the version check
        # below instead of escaping as UnicodeDecodeError.
        out = run([str(new), "--version"], capture_output=True, text=True, errors="replace",
                  timeout=TRIAL_TIMEOUT, check=False)
    except (OSError, subprocess.SubprocessError) as exc:
        raise UpdateError(f"the package does not run: {exc}") from None
    # Last word, not a suffix: "podstage 10.9.1" is not version 0.9.1.
    words = (out.stdout or "").split()
    if out.returncode != 0 or words[-1:] != [version]:
        raise UpdateError(f"the package reports {' '.join(words[-2:]) or 'nothing'} "
                          f"(exit {out.returncode}), not {version}")


def apply(api: HostApi, hello: dict, st: ClientState,
          on_progress: Callable[[int, int | None], None] | None = None,
          run: Callable[..., subprocess.CompletedProcess] = subprocess.run,
          data_dir: Path | None = None) -> Path:
    """Download, check and install the host's client package; the path of
    ``launch.sh`` for the caller to ``os.execv``.

    The package must match ``hello["client"]`` in size and sha256 and print
    ``hello["version"]`` for ``--version``. A failed check deletes ``.new``,
    leaves the current client untouched, declines the version and raises
    :class:`UpdateError`. A failed download (:class:`HostUnreachable` and
    the other API errors) propagates without declining: the user may retry.
    On success the old client stays as ``.prev``, ``update-pending`` holds
    ``0`` and ``st.pending_version`` the new version (saved). Both are
    written before the rename: a failure after it (ENOSPC on a full disk)
    would leave the new client installed without a rollback. A failure
    before it undoes both and propagates (``OSError``), undeclined; the
    current client stays."""
    d = _dir(data_dir)
    pkg = hello.get("client")
    version = hello.get("version")
    if not isinstance(pkg, dict) or not isinstance(version, str) or not version:
        raise UpdateError("the host serves no client package")
    launcher = d / LAUNCHER
    if not launcher.is_file():
        # Nothing could restart the new client after the swap.
        raise NoLauncher(f"{launcher} is missing: install the client with install.sh")
    current, prev, new = d / CURRENT, d / PREV, d / NEW
    clean(d)
    try:
        api.download(PACKAGE_PATH, new, on_progress)
        _check(new, pkg, version, run)
    except UpdateError:
        new.unlink(missing_ok=True)
        st.decline(version)
        st.save()
        raise
    except BaseException:
        new.unlink(missing_ok=True)
        raise
    marker = d / MARKER
    before = st.pending_version
    try:
        if current.exists():
            _keep_prev(current, prev)
        marker.write_text("0\n")
        st.pending_version = version
        st.save()
        os.replace(new, current)
    except BaseException:
        marker.unlink(missing_ok=True)
        new.unlink(missing_ok=True)
        if st.pending_version != before:
            st.pending_version = before
            # The original error matters more; the file is replaced
            # atomically, so a failed save leaves the previous one.
            with contextlib.suppress(OSError):
                st.save()
        raise
    return launcher
