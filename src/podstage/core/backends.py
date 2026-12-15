"""Everything that differs between the sunshine and moonshine backends.

Each difference is a :class:`Backend` field, read by ``core/runtime.py``; do
not branch on the backend name at call sites. The per-profile choice lives in
``config.SessionConfig.backend``.

The hard constraint: moonshine needs a GPU with a Vulkan video-encode queue
(NVIDIA RTX, AMD RDNA2+, Intel Arc), so every older GPU that streams fine
through sunshine's VAAPI path cannot use it at all.
"""

from dataclasses import dataclass

DEFAULT = "sunshine"

# moonlight derives its whole port block from one base port with fixed
# offsets, so shifting the base moves every port with it and a client still
# reaches the set by entering "IP:<base>". Both backends use these offsets,
# they are moonlight's, not the server's.
PORT_OFFSETS: dict[str, int] = {
    "https": -5,     # 47984
    "http": 0,       # 47989  (the base port moonlight is pointed at)
    "video": 9,      # 47998/udp
    "control": 10,   # 47999/udp
    "audio": 11,     # 48000/udp
    "rtsp": 21,      # 48010
}


def ports(base: int) -> dict[str, int]:
    """The moonlight port block for a base port."""
    return {name: base + off for name, off in PORT_OFFSETS.items()}


# Every port a stream uses, as offsets from the base: TCP https/http/rtsp,
# UDP video/control/audio plus two more (+111, +211) that PORT_OFFSETS does
# not name. The firewall check opens these and the sandbox port rule keeps
# two profiles' sets apart; a set without the UDP extras lets an automatic
# base share the audio port of the profile below it.
STREAM_TCP_OFFSETS = (-5, 0, 21)
STREAM_UDP_OFFSETS = (9, 10, 11, 111, 211)


def stream_ports(base: int) -> set[int]:
    """Every TCP and UDP port a stream on ``base`` uses."""
    return {base + off for off in STREAM_TCP_OFFSETS + STREAM_UDP_OFFSETS}


# Moonlight-qt drops a session whose mDNS name contains an underscore,
# without logging anything; moonlight-android accepts it, so a phone
# test proves nothing. safe_name keeps only alphanumerics (unicode
# letters included) and "-".
_NAME_KEEP = "-"


def safe_name(name: str) -> str:
    """A session name moonlight will list. See above for why this is narrow."""
    kept = "".join(c if (c.isalnum() or c in _NAME_KEEP) else "-" for c in name)
    while "--" in kept:
        kept = kept.replace("--", "-")
    return kept.strip("-") or "podstage"


@dataclass(frozen=True)
class Backend:
    """One streaming backend and the handful of host-side decisions it drives.

    name          key in the config and on the CLI
    label         human-facing name (GUI/CLI output)
    image         podman image tag
    src_subdir    repo-relative image sources, hashed into the image label so
                  doctor and session start can flag a forgotten rebuild
    derives_from  image this one is built FROM, so a build can bring the base
                  up first; None for a self-contained image
    port_env      container env var carrying the moonlight base port
    name_env      container env var carrying the advertised session name
    web_port_off  offset of a management web UI from the base port; None for
                  a backend without one
    host_mdns     needs runtime.start_publisher (the host's avahi) to be
                  discoverable. moonshine answers mDNS itself
    live_config   has an API that applies config changes to a running session
    res_locked    with dynamic resolution, renders at the FIRST client's mode
                  and keeps it until the container restarts. moonshine
                  relaunches compositor and app per session, so there the mode
                  follows every reconnect
    full_dev      needs the host /dev bound wholesale (inputtino creates its
                  gamepads through /dev/uhid and Steam Input needs the
                  /dev/hidraw* node appearing with them, which cannot be
                  pre-mounted)
    seat_rules    client keyboard, mouse, touch and pen arrive as host evdev
                  devices that only the installed udev seat rule keeps off the
                  desktop; runtime.start refuses while it misses a device
                  match (moonshine feeds them into its own Wayland seat)
    vulkan_video  requires a Vulkan video-encode queue on the GPU
    needs_kcmp    moonshine imports frames via kcmp; see SECCOMP_PROFILE in
                  core/runtime.py
    nested_procfs runs a bwrap sandbox that mounts a fresh procfs in a nested
                  user namespace. The kernel refuses that while any mount
                  covers part of /proc, so the container gets
                  ``unmask=/proc/*`` and, on NVIDIA, a CDI spec without the
                  hook that mounts over /proc/driver/nvidia/params (see
                  CDI_SPEC_DIR in core/runtime.py)
    """

    name: str
    label: str
    image: str
    src_subdir: str
    derives_from: str | None
    port_env: str
    name_env: str
    web_port_off: int | None
    host_mdns: bool
    live_config: bool
    res_locked: bool
    full_dev: bool
    seat_rules: bool
    vulkan_video: bool
    needs_kcmp: bool
    nested_procfs: bool

    def web_port(self, base: int) -> int | None:
        return None if self.web_port_off is None else base + self.web_port_off

    def advertised_name(self, profile: str = "") -> str:
        """What moonlight shows for this profile on this backend.

        The backend belongs in the name: the two servers keep separate
        pairings, so two identically named entries silently connect to the
        wrong one. Runs through `safe_name`, which is not cosmetic (see
        there). The suffix is lower-cased so both read alike in the client
        list.
        """
        return safe_name(f"{profile or 'podstage'}-{self.label.lower()}")


SUNSHINE = Backend(
    name="sunshine",
    label="sunshine",
    image="podstage-runtime:latest",
    src_subdir="containers/runtime",
    derives_from=None,
    port_env="PS_SUNSHINE_PORT",
    name_env="PS_SUNSHINE_NAME",
    web_port_off=1,          # sunshine's web UI, 47990 by default
    host_mdns=True,          # no avahi in the container
    live_config=True,        # POST /api/config + /api/restart
    res_locked=True,         # the first client's mode, until the container restarts
    full_dev=False,          # /dev/uinput + /dev/input suffice
    seat_rules=True,         # client input as evdev devices on the host
    vulkan_video=False,
    needs_kcmp=False,
    nested_procfs=False,     # labwc + sunshine mount no procfs of their own
)

MOONSHINE = Backend(
    name="moonshine",
    label="moonshine",
    image="podstage-moonshine:latest",
    src_subdir="containers/moonshine",
    # Built FROM the runtime image: same base, same CDI GPU injection, same
    # rootless user, and Steam and gamescope come along.
    derives_from=SUNSHINE.image,
    port_env="PS_MOONSHINE_PORT",
    name_env="PS_MOONSHINE_NAME",
    web_port_off=None,       # config.toml on disk, no management UI
    host_mdns=False,         # built-in mDNS responder (--network host)
    live_config=False,       # config changes need a session restart
    res_locked=False,        # compositor and app are relaunched per session
    full_dev=True,           # inputtino: /dev/uhid + the hidraw node
    seat_rules=False,        # mouse and keyboard go into its Wayland seat
    vulkan_video=True,
    needs_kcmp=True,         # kcmp(2) for the DMA-BUF import cache
    nested_procfs=True,      # moonshine's app sandbox: bwrap --unshare-pid --proc
)

BACKENDS: dict[str, Backend] = {b.name: b for b in (SUNSHINE, MOONSHINE)}


def names() -> list[str]:
    return list(BACKENDS)


def get(name: str = "") -> Backend:
    """Look a backend up by name; empty falls back to the default.

    Raises ValueError for an unknown name. Callers that must not fail on a
    config written by a newer podstage should use :func:`get_or_default`.
    """
    if not name:
        return BACKENDS[DEFAULT]
    try:
        return BACKENDS[name]
    except KeyError:
        raise ValueError(
            f"unknown streaming backend {name!r}, use one of: "
            + ", ".join(names())
        ) from None


def base_of(spec: Backend) -> Backend | None:
    """The backend whose image ``spec`` is built FROM, if any."""
    if not spec.derives_from:
        return None
    return next((b for b in BACKENDS.values() if b.image == spec.derives_from),
                None)


def get_or_default(name: str = "") -> Backend:
    """Like :func:`get`, but an unknown name silently yields the default,
    for read paths (status lines, GUI lists) that must not crash on a config
    from a newer or older podstage."""
    return BACKENDS.get(name) or BACKENDS[DEFAULT]
