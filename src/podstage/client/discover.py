"""Hosts announcing ``_podstage._tcp`` on the LAN, through ``avahi-browse``.

SteamOS ships avahi; without the tool, or when it hangs, the result is
empty and the user types the address instead.
"""

import ipaddress
import re
import subprocess

SERVICE = "_podstage._tcp"

_ESCAPE = re.compile(rb"\\(\d{3}|.)")


def _unescape(label: str) -> str:
    """An avahi label with ``\\DDD`` (decimal byte) and ``\\c`` escapes
    resolved. A non-ASCII name arrives as escaped UTF-8 bytes."""
    def one(m: re.Match[bytes]) -> bytes:
        if len(m[1]) == 3:
            n = int(m[1])
            return bytes([n]) if n < 256 else m[0]
        return m[1]                     # \c, a lone digit included, is c
    return _ESCAPE.sub(one, label.encode()).decode("utf-8", "replace")


def parse(text: str) -> list[dict]:
    """``[{"name", "address", "port"}]`` from ``avahi-browse -rtp`` output:
    resolved lines (``=``) on IPv4 only, one entry per address and port."""
    hosts, seen = [], set()
    for line in text.splitlines():
        parts = line.split(";")
        if len(parts) < 9 or parts[0] != "=" or parts[2] != "IPv4":
            continue
        try:
            address = str(ipaddress.IPv4Address(parts[7]))
        except ValueError:
            continue
        port = parts[8]
        if not (port.isascii() and port.isdigit() and 0 < int(port) < 65536):
            continue
        key = (address, int(port))
        if key in seen:
            continue
        seen.add(key)
        hosts.append({"name": _unescape(parts[3]), "address": address, "port": int(port)})
    return hosts


def find_hosts(timeout: float = 4.0) -> list[dict]:
    """Hosts found within ``timeout`` seconds; ``[]`` when ``avahi-browse``
    is missing, fails or does not finish in time."""
    try:
        out = subprocess.run(["avahi-browse", "-rtp", SERVICE], capture_output=True,
                             text=True, timeout=timeout, check=False)
    except (OSError, subprocess.SubprocessError):
        return []
    return parse(out.stdout or "")
