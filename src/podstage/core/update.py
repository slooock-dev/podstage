"""Release update check against the GitHub releases API.

On demand only (Setup-page button): one anonymous GET, no telemetry.
"""

import json
import re
import ssl
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path

from .. import __version__

REPO = "slooock-dev/podstage"
RELEASES_API = f"https://api.github.com/repos/{REPO}/releases/latest"
RELEASES_URL = f"https://github.com/{REPO}/releases"

# The host's CA bundle, by distro family. The AppImage's OpenSSL looks only
# in /etc/pki/tls (its build host's layout), so on Debian or Arch (SteamOS)
# every request would fail certificate verification.
CA_BUNDLES = (
    Path("/etc/pki/tls/certs/ca-bundle.crt"),       # Fedora, RHEL
    Path("/etc/ssl/certs/ca-certificates.crt"),     # Debian, Ubuntu, Arch
    Path("/etc/ssl/ca-bundle.pem"),                 # openSUSE
    Path("/etc/ssl/cert.pem"),                      # Alpine, Arch link
)


def _ca_bundle() -> Path | None:
    return next((p for p in CA_BUNDLES if p.is_file()), None)


@dataclass
class UpdateInfo:
    current: str
    latest: str            # latest release tag without the leading "v"
    is_newer: bool
    url: str               # release page of the latest version
    mentions_image_rebuild: bool


def parse_version(tag: str) -> tuple[int, ...]:
    """"v0.1.3" / "0.1.3" → (0, 1, 3); non-numeric parts are ignored."""
    return tuple(int(n) for n in re.findall(r"\d+", tag or "")) or (0,)


def _mentions_image_rebuild(notes: str) -> bool:
    """Heuristic for "Requires an image rebuild" in the release notes."""
    text = notes.lower()
    return "rebuild" in text and "image" in text


def check_latest(timeout: float = 8.0) -> UpdateInfo:
    """Latest release vs. the running version. Raises RuntimeError on
    network/API failure (offline is a reportable case, not a crash)."""
    req = urllib.request.Request(RELEASES_API, headers={
        "Accept": "application/vnd.github+json",
        "User-Agent": f"podstage/{__version__}",
    })
    bundle = _ca_bundle()
    ctx = ssl.create_default_context(cafile=str(bundle) if bundle else None)
    try:
        with urllib.request.urlopen(req, timeout=timeout, context=ctx) as resp:
            data = json.loads(resp.read().decode())
    except (urllib.error.URLError, OSError, TimeoutError, ValueError) as e:
        raise RuntimeError(f"update check failed: {e}") from e
    tag = str(data.get("tag_name") or "")
    if not tag:
        raise RuntimeError("update check failed: no release found")
    notes = str(data.get("body") or "")
    return UpdateInfo(
        current=__version__,
        latest=tag.lstrip("v"),
        is_newer=parse_version(tag) > parse_version(__version__),
        url=str(data.get("html_url") or RELEASES_URL),
        mentions_image_rebuild=_mentions_image_rebuild(notes),
    )
