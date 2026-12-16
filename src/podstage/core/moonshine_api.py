"""Thin client for the moonshine backend's HTTP endpoints.

Pairing is ``POST http://…:<base>/submit-pin``, plain HTTP, no auth, form
body. A failed attempt honestly returns ``400 Failed to register PIN.``, but
``pair_verified`` still confirms against state.toml in the sandbox HOME rather
than trusting the response, so both backends report the same kind of truth.

The PIN counts only for the ``uniqueid`` of the Moonlight that asks; any
other id gets the same 400 as no request at all. Moonlight 6.2 keeps a random
id per install (``uniqueid`` in Moonlight.conf), which the podstage client
reads and passes on; the host reads it from the log (``waiting_client_id``).
Callers with neither submit ``MOONLIGHT_CLIENT_ID``, which matches only a
Moonlight that still sends it.

There is no config endpoint: settings live in config.toml and need a restart,
which is why ``Backend.live_config`` is False. The PIN endpoint sits on the
port moonlight talks to and takes anyone's PIN, which is moonshine's model and
nothing podstage can tighten.
"""

import re
import time
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Iterable
from pathlib import Path

from . import sandbox

# The legacy fixed Moonlight id; the default when the caller knows no other.
MOONLIGHT_CLIENT_ID = "0123456789ABCDEF"


_WAITING = re.compile(
    r"Waiting for pin to be sent at \S*[?&]uniqueid=([0-9a-fA-F]{16})\b")


class MoonshineApiError(RuntimeError):
    pass


def waiting_client_id(lines: Iterable[str]) -> str:
    """The ``uniqueid`` of the newest "Waiting for pin to be sent at" line of
    moonshine's log, ``""`` without one. Moonlight 6 keeps a random id per
    install, which the host reads here instead of from the client. A change
    of moonshine's log wording yields ``""`` silently, and the caller falls
    back to the fixed id."""
    found = ""
    for line in lines:
        if m := _WAITING.search(line):
            found = m.group(1)
    return found


def _post(path: str, port: int, form: dict[str, str],
          timeout: float = 5.0) -> tuple[int, str]:
    """``(http_status, body)``. Raises MoonshineApiError if unreachable."""
    req = urllib.request.Request(
        f"http://localhost:{port}{path}",
        data=urllib.parse.urlencode(form).encode(),
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, resp.read().decode(errors="replace")
    except urllib.error.HTTPError as e:
        # A 400 is a real answer here ("no pairing attempt pending"), not a
        # transport failure, so hand it back instead of raising.
        return e.code, e.read().decode(errors="replace")
    except (urllib.error.URLError, OSError, TimeoutError) as e:
        raise MoonshineApiError(f"moonshine unreachable on port {port} ({e})") from e


def pair(pin: str, port: int, unique_id: str = MOONLIGHT_CLIENT_ID) -> bool:
    """Submit the 4-digit PIN Moonlight is showing. False when moonshine has
    no pairing attempt pending for ``unique_id`` (it answers an honest 400
    for that, unlike sunshine); raises MoonshineApiError if it cannot be reached at all."""
    status, body = _post("/submit-pin", port, {"uniqueid": unique_id, "pin": pin})
    if status == 400:
        return False
    if status >= 300:
        raise MoonshineApiError(f"pairing failed (http {status}): {body[:200]}")
    return True


def pair_verified(pin: str, home: Path, port: int,
                  unique_id: str = MOONLIGHT_CLIENT_ID,
                  timeout: float = 10.0) -> bool:
    """Submit a PIN and wait for a new entry in the sandbox pairing state.

    A wrong PIN is accepted by the endpoint and only fails during the
    handshake, so the persisted certificate is the reliable signal, the same
    approach as ``sunshine_api.pair_verified``. Compared by certificate, so
    re-pairing an already known client counts as success.

    False: never completed. Raises: unreachable, or no attempt pending.
    """
    before = sandbox.paired_device_ids(home, backend="moonshine")
    if not pair(pin, port, unique_id):
        raise MoonshineApiError("no pairing attempt pending; start it in "
                                "Moonlight first")
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if sandbox.paired_device_ids(home, backend="moonshine") - before:
            return True
        time.sleep(0.5)
    return False
