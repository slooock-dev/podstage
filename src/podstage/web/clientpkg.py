"""The client package: the podstage AppImage this host hands to its clients.

Clients install and update from ``GET /client/podstage.AppImage`` (browsers
download ``/client/podstage-client.AppImage``) and check
the file against ``hello.client.sha256``. The package is always this host's
own version: a client never runs another release than the host it talks to.
:func:`fetch` is the only code path that reaches the network, and it runs
only on the explicit command ``podstage web fetch-client``.
"""

import hashlib
import os
import re
import tempfile
import threading
import urllib.request
from dataclasses import dataclass
from pathlib import Path

from .. import __version__, config, resources

FETCH_DIR = config.DATA_DIR / "web" / "client"
# A checkout's tools/build_appimage.sh output. Under a wheel the directory
# does not exist and the lookup moves on.
DIST_DIR = resources.ROOT / "dist"
RELEASE_URL = "https://github.com/slooock-dev/podstage/releases/download"
# The browser download's file name; AppRun starts the client for it.
DOWNLOAD_NAME = "podstage-client.AppImage"
CHUNK = 65536
_TIMEOUT = 30
_SHA256 = re.compile(r"[0-9a-f]{64}")
# What client.setup.prefill_from_name reads back: a host of these
# characters (no IPv6, no "_", the field separator) and a code of the
# invite alphabet (auth.ALPHABET).
_NAME_HOST = re.compile(r"[A-Za-z0-9.-]+")
_NAME_CODE = re.compile(r"[A-HJKMNP-Z2-9]{6}")


def asset_name(version: str) -> str:
    return f"podstage-{version}-x86_64.AppImage"


def invite_name(host: str, port: int, code: str) -> str:
    """``podstage-client_<host>_<port>_<CODE>.AppImage``: the download of an
    invite, whose client fills in host and code from its own file name.
    :data:`DOWNLOAD_NAME` for a host, port or code the client cannot read
    back (IPv6, ``_``): the user then types them."""
    if not (_NAME_HOST.fullmatch(host) and 0 < port < 65536 and _NAME_CODE.fullmatch(code)):
        return DOWNLOAD_NAME
    return f"podstage-client_{host}_{port}_{code}.AppImage"


@dataclass(frozen=True)
class ClientPackage:
    path: Path
    version: str
    sha256: str
    size: int


# path -> (mtime_ns, size, sha256). One entry per lookup path: a rebuilt
# file replaces its entry instead of adding one.
_hashes: dict[Path, tuple[int, int, str]] = {}
_hashes_lock = threading.Lock()


def _cache_clear() -> None:
    with _hashes_lock:
        _hashes.clear()


def candidates() -> list[tuple[str, Path]]:
    """``(source, path)`` in lookup order: the running AppImage, the
    checkout's build, the fetched release. Resolved per call: the module
    paths are patched under test. ``$APPIMAGE`` counts only under this
    version's asset name: a process started from another AppImage inherits
    the variable, and the open download route would serve that program."""
    name = asset_name(__version__)
    found = []
    running = os.environ.get("APPIMAGE")
    if running and Path(running).name == name:
        found.append(("running AppImage", Path(running)))
    found += [("checkout build", DIST_DIR / name), ("fetched release", FETCH_DIR / name)]
    return found


def _digest(path: Path) -> tuple[int, str] | None:
    """``(size, sha256)`` of ``path``, hashed once per ``(mtime_ns, size)``.
    None when the file changed while it was hashed (a build writing it): a
    hash of a half-written file would be cached and served as valid."""
    with open(path, "rb") as f:
        st = os.fstat(f.fileno())
        key = (st.st_mtime_ns, st.st_size)
        with _hashes_lock:
            hit = _hashes.get(path)
        if hit is not None and hit[:2] == key:
            return st.st_size, hit[2]
        h = hashlib.sha256()
        while chunk := f.read(1 << 20):
            h.update(chunk)
        after = os.fstat(f.fileno())
    if (after.st_mtime_ns, after.st_size) != key:
        return None
    sha = h.hexdigest()
    with _hashes_lock:
        _hashes[path] = (*key, sha)
    return st.st_size, sha


def locate() -> ClientPackage | None:
    """The first existing package of :func:`candidates`, None without one."""
    for _, path in candidates():
        if not path.is_file():
            continue
        try:
            got = _digest(path)
        except OSError:
            continue
        if got is not None:
            return ClientPackage(path, __version__, got[1], got[0])
    return None


def source(pkg: ClientPackage) -> str:
    """Where ``pkg`` came from, for the doctor."""
    return next((s for s, p in candidates() if p == pkg.path), "unknown")


def fetch(version: str = __version__, opener=urllib.request.urlopen) -> ClientPackage:
    """Download the release asset and its ``.sha256`` into :data:`FETCH_DIR`
    and verify it. Both land under temporary names and are renamed only once
    the checksum matches; on any failure nothing new stays in the directory.
    Other fetched versions are removed after a success: the host serves its
    own version only."""
    asset = asset_name(version)
    url = f"{RELEASE_URL}/v{version}/{asset}"
    with opener(url + ".sha256", timeout=_TIMEOUT) as resp:
        words = resp.read(4096).decode("ascii", "replace").split()
    want = words[0].lower() if words else ""
    if not _SHA256.fullmatch(want):
        raise RuntimeError(f"{asset}.sha256 holds no sha256 checksum")
    dest = FETCH_DIR
    dest.mkdir(parents=True, exist_ok=True)
    # Temp files of a fetch that was killed; nothing else removes them.
    for stale in dest.glob(".podstage-*-x86_64.AppImage*.part"):
        stale.unlink(missing_ok=True)
    temps: list[Path] = []
    try:
        fd, name = tempfile.mkstemp(dir=dest, prefix=f".{asset}.", suffix=".part")
        temps.append(Path(name))
        h = hashlib.sha256()
        size = 0
        with os.fdopen(fd, "wb") as out, opener(url, timeout=_TIMEOUT) as resp:
            while chunk := resp.read(CHUNK):
                out.write(chunk)
                h.update(chunk)
                size += len(chunk)
        got = h.hexdigest()
        if got != want:
            raise RuntimeError(f"{asset}: sha256 {got} does not match the release's {want}")
        fd, name = tempfile.mkstemp(dir=dest, prefix=f".{asset}.sha256.", suffix=".part")
        temps.append(Path(name))
        with os.fdopen(fd, "w") as out:
            out.write(want + "\n")
        os.replace(temps[0], dest / asset)
        os.replace(temps[1], dest / f"{asset}.sha256")
    except BaseException:
        for tmp in temps:
            tmp.unlink(missing_ok=True)
        raise
    for old in dest.glob("podstage-*-x86_64.AppImage*"):
        if old.name not in (asset, f"{asset}.sha256"):
            old.unlink(missing_ok=True)
    return ClientPackage(dest / asset, version, want, size)
