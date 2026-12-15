"""Host udev rules — the one root-gated setup step of podstage.

The rootless runtime container needs two udev rules and one modules-load
file on the host:

  * ``99-podstage-virtual-inputs.rules`` (static, shipped in ``host/``) — pins
    the streaming input devices to seat9 with MODE=0600 so they never reach
    the desktop seat.
  * ``71-podstage-input-owner.rules`` (generated here, per-user) — chowns the
    same devices plus ``/dev/uinput`` to the user. The container runs with
    ``--userns=keep-id``, so its processes carry this host uid; group access
    does not map through the rootless user namespace, owner-uid does. This is
    the complete DAC story — no groups involved. It also covers ``/dev/uhid``
    and ``/dev/cuse`` (moonshine's per-session uinput proxy).
  * ``/etc/modules-load.d/podstage.conf`` — loads ``cuse`` at boot; without
    the module ``/dev/cuse`` stays the root-only static node.

``podstage setup`` (CLI) prints the sudo install commands; the GUI's Setup
page runs :func:`install_shell` through pkexec. Installing them once is the
only root interaction podstage ever needs — day-to-day start/stop is a plain
rootless ``podman run``.
"""

import getpass
import shlex
import shutil
from pathlib import Path

from .. import config, resources

STAGING_DIR = config.DATA_DIR / "setup"

STATIC_SRC = resources.ROOT / "host/99-podstage-virtual-inputs.rules"
STATIC_DEST = Path("/etc/udev/rules.d/99-podstage-virtual-inputs.rules")
OWNER_DEST = Path("/etc/udev/rules.d/71-podstage-input-owner.rules")
# cuse is a module most distros do not load. /dev/cuse is then only the
# static node kmod pre-creates: root 0600, no sysfs device, so no udev event
# ever applies the owner rule to it and the rootless container cannot open it
# to trigger the autoload either. Loaded at install and on every boot.
MODULES_DEST = Path("/etc/modules-load.d/podstage.conf")
MODULES_TEXT = """\
# podstage: moonshine's per-session uinput proxy is a CUSE device. Without
# the module loaded, /dev/cuse stays root-only (see 71-podstage-input-owner).
cuse
"""
# Re-applies the rules to the static nodes the owner rule covers. Install and
# teardown both need it: the nodes exist before any rule change and udev only
# re-evaluates them on a trigger.
TRIGGER_STATIC = ("udevadm trigger --sysname-match=uinput"
                  " --sysname-match=uhid --sysname-match=cuse")


# Every streaming input device, as matched by BOTH rules: the static one pins
# it to seat9, the generated one owns it. sunshine names its devices
# "Sunshine …", "… passthrough" or "libvirtualhid …" depending on the build;
# Steam's virtual pad goes by Valve's vendor id. A device no match covers
# lands on seat0, root:input: the desktop receives the client's input and the
# container cannot open the device, and nothing reports it. Never match
# vendor 1209 alone, it is the shared pid.codes vendor of real devices.
INPUT_MATCHES = (
    'ATTRS{name}=="Sunshine*"',
    'ATTRS{name}=="libvirtualhid*"',
    'ATTRS{name}=="*passthrough*"',
    'ATTRS{id/vendor}=="28de"',
)
SEAT_ACTION = 'ENV{ID_SEAT}="seat9"'


def owner_action(user: str) -> str:
    return f'OWNER="{user}"'


def missing_matches(text: str, action: str) -> list[str]:
    """The :data:`INPUT_MATCHES` that no rule line of ``text`` pairs with
    ``action`` (comments ignored)."""
    rules = [ln for ln in text.splitlines()
             if ln.strip() and not ln.lstrip().startswith("#")]
    return [m for m in INPUT_MATCHES
            if not any(m in ln and action in ln for ln in rules)]


def unpinned_devices() -> list[str]:
    """The :data:`INPUT_MATCHES` the installed seat rule does not pin to
    seat9; all of them while it is missing or unreadable. File reads only."""
    try:
        text = STATIC_DEST.read_text()
    except OSError:
        text = ""
    return missing_matches(text, SEAT_ACTION)


def seat_rule_refusal() -> str | None:
    """Why a session whose client input arrives as host evdev devices must
    not start, or None. Such a device outside seat9 drives the desktop with
    the client's keyboard, mouse, touch and pen, and nothing reports it, so
    no force flag may skip this."""
    gaps = unpinned_devices()
    if not gaps:
        return None
    if STATIC_DEST.exists():
        state = (f"the installed udev seat rule {STATIC_DEST} does not pin "
                 f"{', '.join(gaps)} to seat9")
    else:
        state = f"the udev seat rule {STATIC_DEST} is not installed"
    return (f"{state}, so the desktop would receive the client's keyboard, "
            "mouse, touch and pen. Install the current rules (podstage "
            "setup, or Install on the GUI's Setup page); --force does not "
            "override this")


def owner_rule_text(user: str | None = None) -> str:
    user = user or getpass.getuser()
    inputs = "".join(f'SUBSYSTEMS=="input", {m}, {owner_action(user)}\n'
                     for m in INPUT_MATCHES)
    return f"""\
# podstage — per-user input DAC for the ROOTLESS runtime container.
# Generated by podstage for user {user}; regenerate via `podstage setup` if
# the user changes. Seat pinning + MODE live in the static rule
# (99-podstage-virtual-inputs.rules) — this file only grants access.
#
# The container runs with --userns=keep-id, so its processes carry this host
# uid. Group access does not map through the rootless user namespace —
# owner-uid does.
#
# Streaming input devices, the same matches as the seat rule. A device no line
# covers stays root:input and the container cannot open it (no client input).
{inputs}# sunshine (in the container, as this uid) creates its virtual devices on the
# REAL /dev/uinput — own it so the rootless container can open it.
KERNEL=="uinput", SUBSYSTEM=="misc", OPTIONS+="static_node=uinput", OWNER="{user}"
# The DualSense feature (gamepad_ds5) additionally creates a kernel HID
# device through /dev/uhid; some distros (Bazzite) already grant the seated
# user via ACL, this covers the rest.
KERNEL=="uhid", SUBSYSTEM=="misc", OPTIONS+="static_node=uhid", OWNER="{user}"
# moonshine hides /dev/uinput from its app sandbox and binds a per-session
# CUSE proxy there instead. Without /dev/cuse the proxy fails, and Steam Input
# in the stream cannot create its virtual controllers (moonshine only warns).
KERNEL=="cuse", SUBSYSTEM=="misc", OPTIONS+="static_node=cuse", OWNER="{user}"
SUBSYSTEM=="cuse", KERNEL=="moonshine-uinput-*", OWNER="{user}"
"""


def stage() -> dict[str, Path]:
    """Write all three files to the staging dir; returns name → path. The
    static rule is copied too: inside the AppImage its source is on a FUSE
    mount that root cannot read, so the pkexec install would fail on it."""
    STAGING_DIR.mkdir(parents=True, exist_ok=True)
    static = STAGING_DIR / STATIC_DEST.name
    shutil.copyfile(STATIC_SRC, static)
    owner = STAGING_DIR / OWNER_DEST.name
    owner.write_text(owner_rule_text())
    modules = STAGING_DIR / MODULES_DEST.name
    modules.write_text(MODULES_TEXT)
    return {"static": static, "owner": owner, "modules": modules}


def _install_steps(staged: dict[str, Path]) -> list[str]:
    static, owner = shlex.quote(str(staged["static"])), shlex.quote(str(staged["owner"]))
    modules = shlex.quote(str(staged["modules"]))
    return [
        f"install -m 644 {static} {shlex.quote(str(STATIC_DEST))}",
        f"install -m 644 {owner} {shlex.quote(str(OWNER_DEST))}",
        f"install -m 644 {modules} {shlex.quote(str(MODULES_DEST))}",
        "udevadm control --reload",
        # After the reload, so the module's add event meets the new rule. A
        # kernel without the module must not fail the rule install: only
        # Steam Input under moonshine needs it, and doctor says so.
        "sh -c 'modprobe cuse || true'",
        # The streaming devices are created fresh per stream and need no
        # trigger.
        TRIGGER_STATIC,
    ]


def install_shell(staged: dict[str, Path]) -> str:
    """The root-side install as ONE shell line — used by the GUI via pkexec
    (single auth dialog)."""
    return " && ".join(_install_steps(staged))


def install_commands(staged: dict[str, Path]) -> list[str]:
    return [f"sudo {step}" for step in _install_steps(staged)]
