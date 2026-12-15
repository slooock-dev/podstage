"""Uninstall — detection-based teardown of everything podstage set up.

Artifacts are detected at runtime (no install manifest, so this works for any
existing install): root-gated steps collapse into ONE shell line (pkexec or
printed sudo commands, mirroring setup), user-level steps run directly.
Shared artifacts (the mDNS firewall service, the NVIDIA CDI spec) are other
software's infrastructure too — listed, but only removed on request.
"""

import shutil
import subprocess
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

from .. import config
from . import desktop, runtime, sandbox, udev
from .doctor import (
    CDI_SPEC,
    MDNS_PORT,
    stream_ports,
    ufw_applied_ports,
    ufw_enabled,
    ufw_mdns_applied,
    ufw_open_ranges,
)


@dataclass
class Artifact:
    key: str
    label: str
    present: bool
    detail: str = ""
    root: bool = False   # removal needs the elevated shell
    shared: bool = False  # other software uses it — keep unless asked


def _run(cmd: list[str], timeout: int = 15) -> tuple[int, str]:
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                           check=False)
        return p.returncode, (p.stdout + p.stderr).strip()
    except (OSError, subprocess.SubprocessError) as e:
        return 127, str(e)


def _firewall_kind() -> str | None:
    """Which host firewall podstage manages here. firewalld wins when both
    respond: setup adds firewalld rules on such a host."""
    rc, state = _run(["firewall-cmd", "--state"])
    if rc == 0 and state.strip() == "running":
        return "firewalld"
    return "ufw" if ufw_enabled() else None


def _open_stream_ports() -> list[str]:
    """podstage's moonlight stream ports to remove from the host firewall.

    Ownership comes from podstage's own fix record, never from the rules: an
    allow that matches a stream port may be the user's (or another package's),
    so a matching rule is not evidence that podstage added it. Only exact
    single-port tokens are returned, because ``ufw delete allow <port>`` never
    matches a broad range.
    """
    tcp, udp = stream_ports()
    ports = [f"{p}/tcp" for p in tcp] + [f"{p}/udp" for p in udp]
    kind = _firewall_kind()
    if kind == "firewalld":
        _, out = _run(["firewall-cmd", "--list-ports"])
        toks = set(out.split())
        return [p for p in ports if p in toks]
    if kind == "ufw":
        recorded = ufw_applied_ports()
        if not recorded:
            # Nothing podstage applied, so there is nothing of ours to delete.
            return []
        ranges = ufw_open_ranges()
        if ranges is None:
            # ufw keeps /etc/ufw/user.rules root-only on Arch, Debian and
            # Ubuntu, so an unprivileged uninstall cannot cross-check. The
            # record says these are ours, so emit them instead of silently
            # leaving them behind.
            return list(recorded)
        found = []
        for token in recorded:
            num, _, proto = token.partition("/")
            try:
                port = int(num)
            except ValueError:
                continue
            if (port, port) in ranges.get(proto, []):
                found.append(token)
        return found
    return []


def _mdns_allowed() -> bool:
    kind = _firewall_kind()
    if kind == "firewalld":
        rc, out = _run(["firewall-cmd", "--query-service=mdns"])
        return rc == 0 and out.strip().endswith("yes")
    if kind == "ufw":
        # Same rule as the stream ports: a 5353 allow in the rule file may be
        # the user's own, so only the record says podstage added it.
        if not ufw_mdns_applied():
            return False
        ranges = ufw_open_ranges()
        if ranges is None:
            # Root-only rule file: trust the record.
            return True
        return any(lo <= MDNS_PORT <= hi for lo, hi in ranges.get("udp", []))
    return False


def _image_present() -> bool:
    rc, _ = _run(["podman", "image", "exists", runtime.DEFAULT_IMAGE])
    return rc == 0


def sandbox_dirs() -> list[Path]:
    root = config.SESSIONS_HOME_ROOT
    if not root.is_dir():
        return []
    return sorted(d for d in root.iterdir() if d.is_dir())


def _data_detail() -> str:
    held = [what for root, what in ((config.SAVES_ROOT, "save sync snapshots"),
                                    (config.OWN_ROOT, "own copies of game files"))
            if root.is_dir()]
    return str(config.DATA_DIR) + (f", incl. {', '.join(held)}" if held else "")


def inventory() -> list[Artifact]:
    ports = _open_stream_ports()
    boxes = sandbox_dirs()
    integration = desktop.installed_paths()
    return [
        Artifact("udev", "udev rules",
                 udev.STATIC_DEST.exists() or udev.OWNER_DEST.exists()
                 or udev.MODULES_DEST.exists(),
                 f"{udev.STATIC_DEST.name}, {udev.OWNER_DEST.name}", root=True),
        Artifact("ports", "firewall stream ports", bool(ports),
                 " ".join(ports), root=True),
        Artifact("mdns", "firewall mDNS service", _mdns_allowed(),
                 "printers/Chromecast use it too", root=True, shared=True),
        Artifact("cdi", "NVIDIA CDI spec", CDI_SPEC.exists(),
                 "serves all GPU containers", root=True, shared=True),
        Artifact("image", "runtime image", _image_present(), runtime.DEFAULT_IMAGE),
        Artifact("sandboxes", "sandboxes", bool(boxes),
                 ", ".join(b.name for b in boxes)),
        # Also under --keep-sandboxes: the save sync vaults and own copies
        # live here, not in the sandbox homes.
        Artifact("data", "runtime data", config.DATA_DIR.exists(),
                 _data_detail()),
        Artifact("config", "configuration", config.CONFIG_DIR.exists(),
                 str(config.CONFIG_DIR)),
        Artifact("desktop", "desktop integration", bool(integration),
                 ", ".join(str(p) for p in integration)),
    ]


def root_steps(arts: list[Artifact], include_shared: bool = False) -> list[str]:
    """Root-side removal steps, no sudo prefix (pkexec runs them as root)."""
    a = {x.key: x for x in arts}
    kind = _firewall_kind()
    steps: list[str] = []
    if a["udev"].present:
        steps += [f"rm -f {udev.STATIC_DEST} {udev.OWNER_DEST} {udev.MODULES_DEST}",
                  "udevadm control --reload",
                  # restore the distro-default ownership of the static nodes
                  udev.TRIGGER_STATIC]
    if a["ports"].present:
        if kind == "ufw":
            steps.append(" && ".join(f"ufw delete allow {p}"
                                     for p in a["ports"].detail.split()))
        else:
            remove = " ".join(f"--remove-port={p}" for p in a["ports"].detail.split())
            steps.append(f"firewall-cmd --permanent {remove}")
    if include_shared and a["mdns"].present:
        if kind == "ufw":
            steps.append(f"ufw delete allow {MDNS_PORT}/udp")
        else:
            steps.append("firewall-cmd --permanent --remove-service=mdns")
    if (kind != "ufw"   # ufw applies a delete immediately, firewalld needs it
            and (a["ports"].present or (include_shared and a["mdns"].present))):
        steps.append("firewall-cmd --reload")
    if include_shared and a["cdi"].present:
        steps.append(f"rm -f {CDI_SPEC}")
    return steps


def remove_user_artifacts(keep_sandboxes: bool = False) -> list[tuple[str, str]]:
    """User-level removal: session, sandboxes, image, data, config.
    Returns (label, outcome) pairs; never raises."""
    results: list[tuple[str, str]] = []
    try:
        if runtime.stop():
            results.append(("session", "stopped"))
    except RuntimeError as e:
        results.append(("session", f"stop failed: {e}"))
    if not keep_sandboxes:
        for box in sandbox_dirs():
            try:
                sandbox.delete(box)
                results.append((f"sandbox {box.name}", "removed"))
            except (RuntimeError, ValueError) as e:
                results.append((f"sandbox {box.name}", str(e)))
        try:
            config.SESSIONS_HOME_ROOT.rmdir()  # only if now empty
        except OSError:
            pass
    if _image_present():
        rc, out = _run(["podman", "rmi", runtime.DEFAULT_IMAGE], timeout=120)
        results.append(("image", "removed" if rc == 0 else out))
    for label, path in (("runtime data", config.DATA_DIR),
                        ("configuration", config.CONFIG_DIR)):
        if path.exists():
            shutil.rmtree(path, ignore_errors=True)
            results.append((label, "removed"))
    try:
        gone = desktop.remove_all()
    except OSError as e:
        results.append(("desktop integration", str(e)))
    else:
        if gone:
            results.append(("desktop integration", "removed " + ", ".join(gone)))
    return results


def uninstall(include_shared: bool = False,
              keep_sandboxes: bool = False,
              guard: Callable[[list[str]], None] | None = None,
              ) -> tuple[list[str], list[tuple[str, str]]]:
    """Plan the root steps, then remove the user-level artifacts.

    Returns ``(steps, results)``. The order is the whole point: DATA_DIR holds
    the ufw fix record that says which rules are podstage's, and CONFIG_DIR the
    profiles the stream ports come from, so the plan has to be made while they
    still exist. Deleting first silently turns every ufw delete into a no-op.

    ``guard`` sees the plan and may raise to abort the uninstall: a removal that
    cannot be finished must not start, or it destroys the data and config the
    root steps were going to clean up (the GUI aborts when pkexec is missing).
    """
    steps = root_steps(inventory(), include_shared=include_shared)
    if guard is not None:
        guard(steps)
    return steps, remove_user_artifacts(keep_sandboxes=keep_sandboxes)


def leftovers(include_shared: bool = False) -> list[Artifact]:
    """Re-scan after removal — what is still present (kept shared artifacts
    excluded unless they were meant to go)."""
    return [a for a in inventory() if a.present and (include_shared or not a.shared)]
