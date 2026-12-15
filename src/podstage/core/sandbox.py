"""Sandbox HOME inspection and lifecycle (``<homes root>/<client>``).

A sandbox holds a logged-in Steam and grows to gigabytes — everything here is
deliberately conservative: deletion refuses paths outside SESSIONS_HOME_ROOT
and falls back to an elevated ``rm -rf`` only when user-level deletion hits
foreign-owned files (e.g. files a container process wrote as its own root,
which land on the host under a mapped sub-UID).
"""

import json
import os
import shlex
import shutil
import subprocess
import tomllib
from dataclasses import dataclass
from pathlib import Path

from .. import config
from . import backends, elevate, provisioner

SUNSHINE_STATE = ".config/podstage-sunshine/state.json"
# moonshine persists `unique_id`, `clients` (moonlight's fixed 16-char ids)
# and `paired_certs`. It stores no client NAMES, so the paired list reads as
# ids on that backend.
MOONSHINE_STATE = ".local/share/moonshine/state.toml"
LOGINUSERS = ".local/share/Steam/config/loginusers.vdf"

# Steam's launcher resolves its data dir from XDG *before* HOME
# (``STEAM_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"``), so overriding
# HOME alone is not isolation: with XDG_DATA_HOME set, the bootstrap, the
# client and loginusers.vdf all land in the desktop profile and the sandbox
# never sees the login. XDG_RUNTIME_DIR is deliberately absent — the
# compositor and PipeWire sockets live there and are shared with the host.
_XDG_HOME_DIRS = {
    "XDG_DATA_HOME": Path(".local/share"),
    "XDG_CONFIG_HOME": Path(".config"),
    "XDG_CACHE_HOME": Path(".cache"),
    "XDG_STATE_HOME": Path(".local/state"),
}

# Install links the launcher resolves before it ever looks at the XDG data dir.
_STEAM_DATA_LINKS = (".steam/steam", ".steam/root")


def drop_foreign_steam_links(home: Path) -> list[Path]:
    """Unlink sandbox Steam install links that resolve outside ``home``.

    The launcher takes ``~/.steam/steam`` (``readlink -e``) as the install dir
    before it considers ``$XDG_DATA_HOME/Steam``, so a link that resolves into
    the desktop profile launches the desktop client instead of the sandbox
    install. Unlinking it makes the launcher bootstrap a fresh install inside
    ``home``.

    The link the container writes for its own mount (``.steam/steam`` ->
    ``/home/player/.local/share/Steam``) never resolves inside ``home`` from
    the host side, so it is dropped too and ``steam.sh`` recreates it on the
    next launch.

    Returns the links removed. A link resolving inside ``home`` (a healthy
    sandbox) and a missing ``.steam`` are both left untouched.
    """
    root = home.resolve()
    dropped: list[Path] = []
    for rel in _STEAM_DATA_LINKS:
        link = home / rel
        if not link.is_symlink():
            continue
        target = link.resolve()
        if target == root or root in target.parents:
            continue
        link.unlink(missing_ok=True)
        dropped.append(link)
    return dropped


def steam_env(home: Path) -> dict[str, str]:
    """Host-side environment for a Steam that must see only ``home``.

    Inherits the caller's environment — display, session bus, audio,
    XDG_RUNTIME_DIR — and repoints HOME plus every XDG dir at the sandbox.
    """
    env = dict(os.environ)
    env["HOME"] = str(home)
    for key, rel in _XDG_HOME_DIRS.items():
        env[key] = str(home / rel)
    return env


@dataclass
class SandboxInfo:
    exists: bool
    logged_in: bool
    paired: list[str]


def _moonshine_state(home: Path) -> dict:
    try:
        return tomllib.loads((home / MOONSHINE_STATE).read_text())
    except (OSError, tomllib.TOMLDecodeError):
        return {}


def sunshine_devices(home: Path) -> list[dict]:
    """The sandbox's paired-device records (name, cert, uuid, enabled)."""
    try:
        data = json.loads((home / SUNSHINE_STATE).read_text())
    except (OSError, json.JSONDecodeError):
        return []
    devices = data.get("root", {}).get("named_devices", [])
    return [d for d in devices if isinstance(d, dict)] if isinstance(devices, list) else []


def duplicate_cert_uuids(devices: list) -> list[str]:
    """uuids of the records whose certificate a later record repeats.

    sunshine >= v2026.914 refuses a client whose certificate sits in more than
    one record (nvhttp ``is_client_enabled``): the client is paired and
    rejected at the same time, which reaches the user as "client is not
    authorized" (401), a locked host in moonlight and one
    "Client certificate identity is not enabled" per client poll in the
    sunshine log. One moonlight install carries one certificate, so every
    re-pairing of the same client adds such a record. The newest record per
    certificate survives.
    """
    keep: dict[str, str] = {}
    stale: list[str] = []
    for dev in devices:
        if not isinstance(dev, dict):
            continue
        # Whitespace-insensitive: PEM line endings differ between writers.
        cert = "".join(str(dev.get("cert") or "").split())
        uuid = str(dev.get("uuid") or "")
        if not cert or not uuid:
            continue
        if cert in keep:
            stale.append(keep[cert])
        keep[cert] = uuid
    return stale


def prune_duplicate_client_certs(home: Path) -> list[tuple[str, str]]:
    """Drop the duplicate records from the state FILE; returns what went as
    (name, uuid).

    Only valid while sunshine is not running — it owns the file and rewrites it
    on exit. Use the API path (``sunshine_api.pair_verified``) for a live
    instance.
    """
    devices = sunshine_devices(home)
    stale = set(duplicate_cert_uuids(devices))
    if not stale:
        return []
    path = home / SUNSHINE_STATE
    data = json.loads(path.read_text())
    dropped = [(str(d.get("name") or ""), str(d.get("uuid")))
               for d in devices if str(d.get("uuid") or "") in stale]
    data["root"]["named_devices"] = [
        d for d in data["root"]["named_devices"]
        if not (isinstance(d, dict) and str(d.get("uuid") or "") in stale)]
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(data, indent=4))
    tmp.replace(path)
    return dropped


def paired_clients(home: Path, backend: str = backends.DEFAULT) -> list[str]:
    """moonlight clients paired to this sandbox (the state file appears with
    the first pairing).

    sunshine records device names; moonshine only records client ids, so that
    backend's list is ids.
    """
    if backend == backends.MOONSHINE.name:
        clients = _moonshine_state(home).get("clients", [])
        return [str(c) for c in clients if c]
    try:
        data = json.loads((home / SUNSHINE_STATE).read_text())
    except (OSError, json.JSONDecodeError):
        return []
    devices = data.get("root", {}).get("named_devices", [])
    return [d["name"] for d in devices
            if isinstance(d, dict) and d.get("name")
            and str(d.get("enabled", "true")).lower() != "false"]


def paired_device_ids(home: Path, backend: str = backends.DEFAULT) -> set[str]:
    """Stable ids of the paired devices. A pairing mints a fresh uuid/cert
    even when the client is already known, so this detects a re-pairing that
    paired_clients() would miss, which is what the pair_verified helpers in
    sunshine_api/moonshine_api watch."""
    if backend == backends.MOONSHINE.name:
        state = _moonshine_state(home)
        return {str(c) for c in state.get("paired_certs", []) if c}
    try:
        data = json.loads((home / SUNSHINE_STATE).read_text())
    except (OSError, json.JSONDecodeError):
        return set()
    devices = data.get("root", {}).get("named_devices", [])
    return {str(d.get("uuid") or d.get("cert") or d.get("name"))
            for d in devices if isinstance(d, dict)}


def is_bootstrapped(home: Path) -> bool:
    return provisioner.stream_steamapps(home).exists()


def steam_logged_in(home: Path) -> bool:
    """True once the sandbox Steam has a persisted account login.
    loginusers.vdf appears with the first successful login; bootstrapping
    alone (Steam opened and closed without logging in) does not create it."""
    try:
        return '"AccountName"' in (home / LOGINUSERS).read_text(errors="replace")
    except OSError:
        return False


def inspect(cfg: config.SessionConfig) -> SandboxInfo:
    home = cfg.home_dir()
    return SandboxInfo(
        exists=home.is_dir(),
        logged_in=steam_logged_in(home),
        paired=paired_clients(home, cfg.backend),
    )


def _du_bytes(path: Path) -> int | None:
    try:
        # -sB1 (allocated blocks), not -sb: Steam preallocates
        # steamapps/downloading as sparse files, whose apparent size roughly
        # doubles the real footprint.
        p = subprocess.run(["du", "-sB1", str(path)], capture_output=True,
                           text=True, timeout=120, check=False)
        # du exits nonzero when parts are unreadable (overlay work dirs are
        # owned by the container root's sub-UID) but still prints the total.
        return int(p.stdout.split()[0]) if p.stdout.strip() else None
    except (OSError, subprocess.SubprocessError, ValueError, IndexError):
        return None


def size_bytes(home: Path) -> int | None:
    """Disk usage of the sandbox (allocated blocks). Runs ``du`` — seconds
    on a populated sandbox, call off the UI thread."""
    return _du_bytes(home)


def overlay_size_bytes(home: Path) -> int | None:
    """Disk usage of the sandbox's overlay writes onto the shared libraries
    (0 before the first session write)."""
    root = config.overlay_root(home)
    if not root.exists():
        return 0
    return _du_bytes(root)


def clear_overlays(home: Path) -> None:
    """Drop the sandbox's overlay writes; the read-only host libraries stay
    untouched, Steam re-applies updates next session. The caller must ensure
    no session is running on this sandbox."""
    root = config.overlay_root(home)
    shutil.rmtree(root, ignore_errors=True)
    if root.exists():
        # The kernel creates work/work owned by the container root's sub-UID;
        # deleting it needs the user namespace.
        _unshare_rm(root)
    if root.exists():
        raise RuntimeError(f"could not clear the overlay storage at {root}")


def _unshare_rm(path: Path) -> None:
    """``rm -rf`` inside the rootless user namespace, where the container's
    sub-UID files belong to this user: no root step. Failures are left to
    the caller's ``exists()`` check."""
    try:
        subprocess.run(["podman", "unshare", "rm", "-rf", "--", str(path)],
                       capture_output=True, text=True, timeout=120, check=False)
    except (OSError, subprocess.SubprocessError):
        pass


def _guard(home: Path) -> Path:
    """Only sandbox dirs directly under SESSIONS_HOME_ROOT may be deleted."""
    resolved = home.resolve()
    root = config.SESSIONS_HOME_ROOT.resolve()
    if resolved.parent != root or resolved == root:
        raise ValueError(f"refusing to delete {resolved} — not a sandbox under {root}")
    return resolved


def deletable(home: Path) -> Path:
    """The resolved ``home`` when :func:`delete` may remove it; ValueError
    otherwise (only directories directly under SESSIONS_HOME_ROOT). Lets a
    caller refuse before it changes anything."""
    return _guard(home)


def delete(home: Path, *, root_ok: bool = True) -> None:
    """Remove a sandbox HOME. Raises RuntimeError with the reason on failure.

    Files the container wrote under a sub-UID need root, or the rootless
    user namespace. With ``root_ok`` the fallback is pkexec; without it (the
    web service never runs a root step) ``podman unshare rm`` on the guarded
    path, and the RuntimeError names the root command when that fails too.
    The caller is responsible for confirmation AND for ensuring no container
    is using the sandbox (runtime.status()).
    """
    target = _guard(home)
    # Overlay uppers (the sandbox's writes onto shared libraries) die with it.
    clear_overlays(target)
    if not target.exists():
        return
    try:
        shutil.rmtree(target)
        return
    except PermissionError:
        pass  # foreign-owned files (container-written, sub-UID mapped) → elevated fallback
    except OSError as e:
        raise RuntimeError(f"deletion failed: {e}") from e
    command = f"rm -rf -- {shlex.quote(str(target))}"
    if not root_ok:
        _unshare_rm(target)
        if not target.exists():
            return
        raise RuntimeError(f"deletion needs root; run as root: {command}")
    if not elevate.available():
        raise RuntimeError("deletion needs root, but pkexec is missing")
    rc, out = elevate.run_root(command)
    if rc != 0:
        raise RuntimeError(f"elevated deletion failed: {out}")
