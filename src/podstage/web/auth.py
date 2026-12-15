"""Invite codes and device tokens of the web service.

``invite.json`` and ``devices.json`` under :data:`WEB_DIR` are where the
CLI (``podstage web invite``) and the service meet. Both hold sha256
hashes only, never a code or token; files 0600, directory 0700. Every
write happens under ``auth.lock`` through a temp file and a rename, so a
reader sees the old file or the new one. Reads take no lock: the service
reads ``devices.json`` per request, so a revoke from the CLI applies to the
next request.

Codes and tokens are secrets: nothing here logs them, and the server
never puts one into a ``Location`` header.
"""

import hashlib
import hmac
import json
import os
import secrets
import tempfile
import time
import unicodedata
from collections.abc import Mapping
from pathlib import Path

from .. import config
from ..core import locks
from ..core.actions.types import ActionError

WEB_DIR = config.DATA_DIR / "web"

ALPHABET = "ABCDEFGHJKMNPQRSTUVWXYZ23456789"
CODE_LEN = 6
INVITE_TTL = 900
MAX_TRIES = 5
COOKIE = "podstage_token"
DEVICE_NAME_MAX = 40
_COOKIE_MAX_AGE = 31536000
_LOCK_WAIT = 5.0


class AuthError(ActionError):
    """A refused pairing: ``bad_code``, ``no_invite`` or ``bad_device``
    (403), or ``store_invalid`` (500) when ``devices.json`` is unreadable."""

    def __init__(self, code: str, detail: str = "", status: int = 403) -> None:
        super().__init__(code, detail, status)


def _hash(secret: str) -> str:
    return hashlib.sha256(secret.encode()).hexdigest()


# -- files ---------------------------------------------------------------------

def _dir() -> Path:
    """:data:`WEB_DIR`, created 0700; a pre-existing looser one is tightened."""
    WEB_DIR.mkdir(mode=0o700, parents=True, exist_ok=True)
    WEB_DIR.chmod(0o700)
    return WEB_DIR


def _lock():
    return locks.file_lock(_dir() / "auth.lock", wait=_LOCK_WAIT)


def _write(name: str, data) -> None:
    """Replace ``name`` atomically; mkstemp creates the temp file 0600."""
    fd, tmp = tempfile.mkstemp(dir=_dir(), prefix=f".{name}.")
    try:
        with os.fdopen(fd, "w") as f:
            json.dump(data, f)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, WEB_DIR / name)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise


def _read(name: str):
    """Parsed ``name``; None when missing. Raises ValueError when corrupt."""
    try:
        text = (WEB_DIR / name).read_text()
    except FileNotFoundError:
        return None
    return json.loads(text)


def _load_devices() -> list[dict]:
    """Stored device records. A corrupt store raises instead of reading as
    empty: a writer would then replace every device with one."""
    try:
        data = _read("devices.json")
    except (OSError, ValueError) as exc:
        raise AuthError("store_invalid", "devices.json is unreadable", 500) from exc
    if data is None:
        return []
    if not isinstance(data, dict) or not isinstance(data.get("devices"), list):
        raise AuthError("store_invalid", "devices.json has an unknown shape", 500)
    return data["devices"]


def _save_devices(devices: list[dict]) -> None:
    _write("devices.json", {"devices": devices})


def _public(d: dict) -> dict:
    return {"id": d["id"], "name": d["name"], "created": d["created"]}


# -- invites -------------------------------------------------------------------

def create_invite(now: float | None = None) -> dict:
    """A new code valid for :data:`INVITE_TTL` seconds. Replaces a live
    invite: wrong tries count against the one live invite, since a wrong
    code names none."""
    now = time.time() if now is None else now
    code = "".join(secrets.choice(ALPHABET) for _ in range(CODE_LEN))
    expires = now + INVITE_TTL
    with _lock():
        _write("invite.json", {"hash": _hash(code), "expires": expires, "tries": 0})
    return {"code": code, "expires": expires}


def _normalise(code: str) -> str:
    return code.upper().replace(" ", "").replace("-", "")


def redeem(code: str, device: str, now: float | None = None) -> str:
    """Exchange the live invite's code for a new device token. A bad device
    name is refused first and spends no try. A wrong code spends one; the
    :data:`MAX_TRIES`-th deletes the invite. Success deletes it too."""
    now = time.time() if now is None else now
    with _lock():
        name = clean_device_name(device)
        devices = _load_devices()
        _match_invite(code, now)
        (WEB_DIR / "invite.json").unlink()
        token = secrets.token_urlsafe(32)
        ids = {d.get("id") for d in devices}
        dev_id = secrets.token_hex(4)
        while dev_id in ids:
            dev_id = secrets.token_hex(4)
        devices.append({"id": dev_id, "name": name, "created": int(now), "hash": _hash(token)})
        _save_devices(devices)
    return token


def _match_invite(code: str, now: float) -> None:
    """Under the lock: return when ``code`` is the live invite's, else
    raise. A wrong code spends a try, the :data:`MAX_TRIES`-th deletes the
    invite; an expired or unreadable one is deleted."""
    invite_path = WEB_DIR / "invite.json"
    try:
        invite = _read("invite.json")
    except (OSError, ValueError):
        invite = None
    if (not isinstance(invite, dict) or not isinstance(invite.get("hash"), str)
            or not isinstance(invite.get("expires"), (int, float))
            or now >= invite["expires"]):
        invite_path.unlink(missing_ok=True)
        raise AuthError("no_invite", "no live invite; create one with podstage web invite")
    if not hmac.compare_digest(_hash(_normalise(code)), invite["hash"]):
        tries = int(invite.get("tries", 0)) + 1
        if tries >= MAX_TRIES:
            invite_path.unlink(missing_ok=True)
        else:
            _write("invite.json", {**invite, "tries": tries})
        raise AuthError("bad_code", "wrong code")


def invite_live(code: str, now: float | None = None) -> bool:
    """Whether ``code`` is the live invite's, without spending it. A wrong
    code spends a try as in :func:`redeem`: a free check would let an
    unauthenticated caller guess codes past :data:`MAX_TRIES`."""
    now = time.time() if now is None else now
    with _lock():
        try:
            _match_invite(code, now)
        except AuthError:
            return False
    return True


# -- devices -------------------------------------------------------------------

def clean_device_name(name: str) -> str:
    """``name`` stripped, made unique with `` 2``, `` 3`` ... (compared case
    blind) and kept within :data:`DEVICE_NAME_MAX`. Refuses an empty or too
    long name and any control, format or unassigned character (Unicode
    category ``C*``): those reach HTML and terminals, a bidi override
    included."""
    if not isinstance(name, str):
        raise AuthError("bad_device", "device name must be text")
    name = name.strip()
    if not name or len(name) > DEVICE_NAME_MAX:
        raise AuthError("bad_device", f"device name must be 1 to {DEVICE_NAME_MAX} characters")
    if any(unicodedata.category(ch).startswith("C") for ch in name):
        raise AuthError("bad_device", "device name holds a control character")
    taken = {str(d.get("name", "")).casefold() for d in _load_devices()}
    candidate, n = name, 1
    while candidate.casefold() in taken:
        n += 1
        suffix = f" {n}"
        candidate = name[:DEVICE_NAME_MAX - len(suffix)].rstrip() + suffix
    return candidate


def devices() -> list[dict]:
    """``id``, ``name``, ``created`` of every device; never the hash."""
    return [_public(d) for d in _load_devices()]


def revoke(id_or_name: str) -> bool:
    """Remove the device with this id, else the one with this name. False
    when neither exists."""
    with _lock():
        stored = _load_devices()
        hit = next((d for d in stored if d.get("id") == id_or_name), None)
        if hit is None:
            hit = next((d for d in stored if d.get("name") == id_or_name), None)
        if hit is None:
            return False
        _save_devices([d for d in stored if d is not hit])
    return True


def check(token: str) -> dict | None:
    """The device holding ``token``, or None. Compares every stored hash in
    constant time; an unreadable store admits nobody."""
    if not token:
        return None
    try:
        stored = _load_devices()
    except AuthError:
        return None
    want = _hash(token)
    found = None
    for d in stored:
        if hmac.compare_digest(want, str(d.get("hash", ""))) and found is None:
            found = d
    return None if found is None else _public(found)


# -- HTTP ----------------------------------------------------------------------

def token_from(headers: Mapping[str, str]) -> str:
    """``Authorization: Bearer <t>`` first, else the :data:`COOKIE` value;
    ``""`` when neither is sent."""
    scheme, _, value = (headers.get("Authorization") or "").strip().partition(" ")
    if scheme.lower() == "bearer" and value.strip():
        return value.strip()
    for part in (headers.get("Cookie") or "").split(";"):
        key, sep, value = part.strip().partition("=")
        if sep and key == COOKIE:
            return value.strip()
    return ""


def cookie_header(token: str) -> str:
    return f"{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={_COOKIE_MAX_AGE}"


def clear_cookie_header() -> str:
    return f"{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"
