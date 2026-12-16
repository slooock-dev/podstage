"""Invite codes and device tokens of the web service.

``invite.json`` and ``devices.json`` under :data:`WEB_DIR` are where the
CLI (``podstage web invite``) and the service meet. Both hold sha256
hashes only, never a code or token; files 0600, directory 0700. Every
write happens under ``auth.lock`` through a temp file and a rename, so a
reader sees the old file or the new one. Reads take no lock: the service
reads ``devices.json`` per request, so a revoke from the CLI applies to the
next request.

A device record holds the hash of the token it signed in with in
``hash`` and those of tokens added by link invites in ``linked``. A
record without ``linked`` is a device with one token; a release that
knows only ``hash`` still admits the first token.

``requests.json`` holds the access requests: a device without a code asks
(:func:`request_access`), a signed-in device or the local user answers
(:func:`allow_request`, :func:`deny_request`), and the requester picks the
answer up with the poll secret (:func:`poll_access`). The token is minted
at that pickup, never stored; the file holds the secret's hash only.

Codes, poll secrets and tokens are secrets: nothing here logs them, and
the server never puts one into a ``Location`` header.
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
REQUEST_TTL = 300
REQUEST_INTERVAL = 30
# An allow keeps the request alive at least this long for the pickup: the
# client polls every 2 s, so an allow in the last second would otherwise
# end as "expired" on the device although the host said yes.
PICKUP_GRACE = 15
_COOKIE_MAX_AGE = 31536000
_LOCK_WAIT = 5.0
_ADDRESS_MAX = 64


class AuthError(ActionError):
    """A refused pairing: ``bad_code``, ``no_invite`` or ``bad_device``
    (403), or ``store_invalid`` (500) when ``devices.json`` is unreadable.
    A refused access request: ``bad_device`` (403), ``request_pending``
    (409) or ``too_many`` (429)."""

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


def _hashes(d: dict) -> list[str]:
    """Every token hash of device record ``d``: ``hash`` first, then
    ``linked``. Entries that are no text are dropped."""
    linked = d.get("linked")
    found = [d.get("hash"), *(linked if isinstance(linked, list) else [])]
    return [h for h in found if isinstance(h, str) and h]


# -- invites -------------------------------------------------------------------

def create_invite(now: float | None = None, link: str = "") -> dict:
    """A new code valid for :data:`INVITE_TTL` seconds. Replaces a live
    invite: wrong tries count against the one live invite, since a wrong
    code names none. ``link``, a device id, makes it a link invite: its
    redeem adds a token to that device instead of creating one. Callers
    pass the id of the authenticated device only; any id taken from a
    request would hand that device's access to the code's holder."""
    now = time.time() if now is None else now
    code = "".join(secrets.choice(ALPHABET) for _ in range(CODE_LEN))
    expires = now + INVITE_TTL
    invite: dict = {"hash": _hash(code), "expires": expires, "tries": 0}
    with _lock():
        if link:
            if not any(d.get("id") == link for d in _load_devices()):
                raise AuthError("bad_device", "no device with this id")
            invite["link"] = link
        _write("invite.json", invite)
    return {"code": code, "expires": expires}


def _normalise(code: str) -> str:
    return code.upper().replace(" ", "").replace("-", "")


def redeem(code: str, device: str, now: float | None = None) -> str:
    """Exchange the live invite's code for a new token: of a new device
    named ``device``, or for a link invite of the linked device, which
    keeps its name. A bad device name is refused first and spends no try,
    also for a link invite: the answer must not tell which kind is live. A
    wrong code spends a try; the :data:`MAX_TRIES`-th deletes the invite.
    Success deletes it too, as does a link invite whose device is gone."""
    now = time.time() if now is None else now
    with _lock():
        name = clean_device_name(device)
        devices = _load_devices()
        invite = _match_invite(code, now)
        (WEB_DIR / "invite.json").unlink()
        token = secrets.token_urlsafe(32)
        link = invite.get("link")
        if link is not None:
            target = next((d for d in devices if d.get("id") == link), None)
            if target is None:
                raise AuthError("no_invite", "the device of this invite was revoked")
            target["linked"] = _hashes(target)[1:] + [_hash(token)]
            _save_devices(devices)
            return token
        _add_device(devices, name, token, now)
    return token


def _add_device(devices: list[dict], name: str, token: str, now: float) -> None:
    """Under the lock: store a new device holding ``token``."""
    ids = {d.get("id") for d in devices}
    dev_id = secrets.token_hex(4)
    while dev_id in ids:
        dev_id = secrets.token_hex(4)
    devices.append({"id": dev_id, "name": name, "created": int(now), "hash": _hash(token)})
    _save_devices(devices)


def _match_invite(code: str, now: float) -> dict:
    """Under the lock: the live invite when ``code`` is its code, else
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
    return invite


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


# -- access requests -----------------------------------------------------------
#
# A record: id, name, address, created, expires, poll (sha256 of the poll
# secret), check (shown on both ends), state pending|allowed|denied. "last"
# maps an address to the time until which it may not ask again:
# REQUEST_INTERVAL after an accepted request, REQUEST_TTL after a deny.

def _load_requests(now: float) -> tuple[list[dict], dict[str, float]]:
    """Live records and the addresses still refused, with their end. A missing,
    corrupt or odd file reads as empty: it holds nothing a device needs, and
    the next write replaces it."""
    try:
        data = _read("requests.json")
    except (OSError, ValueError):
        data = None
    if not isinstance(data, dict):
        return [], {}
    found = data.get("requests")
    records = [r for r in found if _live(r, now)] if isinstance(found, list) else []
    last = data.get("last")
    recent = {str(a): float(t) for a, t in last.items()
              if isinstance(t, (int, float)) and now < t} \
        if isinstance(last, dict) else {}
    return records, recent


def _live(r: object, now: float) -> bool:
    return (isinstance(r, dict) and isinstance(r.get("id"), str)
            and isinstance(r.get("poll"), str)
            and isinstance(r.get("expires"), (int, float)) and now < r["expires"])


def _save_requests(records: list[dict], last: dict[str, float]) -> None:
    _write("requests.json", {"requests": records, "last": last})


def request_access(device: str, address: str, now: float | None = None) -> dict:
    """A new request by ``device`` from ``address``, live for
    :data:`REQUEST_TTL` seconds: ``{"id", "poll", "check"}``. Only the
    holder of ``poll`` picks up the answer; the host shows ``id`` and
    ``check``, the requester shows ``check``. Refuses ``bad_device`` (as
    :func:`clean_device_name`, nothing stored), ``too_many`` within
    :data:`REQUEST_INTERVAL` of the last accepted request from ``address``
    and within :data:`REQUEST_TTL` of a deny of one, and
    ``request_pending`` while another request awaits an answer: one
    slot, so the host never answers a request it cannot tell apart. An
    answered request waiting for its pickup holds no slot. A refusal is
    found without the lock first: a flood of requests cannot hold it from
    the writers."""
    now = time.time() if now is None else now
    address = str(address)[:_ADDRESS_MAX]
    clean_device_name(device)
    _refuse_request(*_load_requests(now), address)
    with _lock():
        clean_device_name(device)
        records, last = _load_requests(now)
        _refuse_request(records, last, address)
        ids = {r["id"] for r in records}
        req_id = secrets.token_hex(4)
        while req_id in ids:
            req_id = secrets.token_hex(4)
        poll = secrets.token_urlsafe(24)
        check = secrets.randbelow(90) + 10
        records.append({"id": req_id, "name": device.strip(), "address": address,
                        "created": int(now), "expires": now + REQUEST_TTL,
                        "poll": _hash(poll), "check": check, "state": "pending"})
        last[address] = now + REQUEST_INTERVAL
        _save_requests(records, last)
    return {"id": req_id, "poll": poll, "check": check}


def _refuse_request(records: list[dict], last: dict[str, float], address: str) -> None:
    if address in last:
        raise AuthError("too_many", "wait before asking again", 429)
    if any(r.get("state") == "pending" for r in records):
        raise AuthError("request_pending", "another device is waiting for an answer", 409)


def pending_requests(now: float | None = None) -> list[dict]:
    """``id``, ``name``, ``address``, ``created`` and ``check`` of every
    live request awaiting an answer; never the poll hash. Takes no lock and
    writes nothing (the desktop calls it from a file watcher): an expired
    record is left out here and removed by the next write."""
    now = time.time() if now is None else now
    records, _ = _load_requests(now)
    return [{k: r.get(k) for k in ("id", "name", "address", "created", "check")}
            for r in records if r.get("state") == "pending"]


def _answer(req_id: str, state: str, now: float | None) -> bool:
    now = time.time() if now is None else now
    with _lock():
        records, last = _load_requests(now)
        hit = next((r for r in records if r["id"] == req_id and r.get("state") == "pending"), None)
        if hit is not None:
            hit["state"] = state
            if state == "allowed":
                hit["expires"] = max(hit["expires"], now + PICKUP_GRACE)
            elif isinstance(hit.get("address"), str):
                # A denied device asking again at once would put the same
                # question back in front of the user.
                address = hit["address"]
                last[address] = max(last.get(address, 0.0), now + REQUEST_TTL)
        _save_requests(records, last)
    return hit is not None


def allow_request(req_id: str, now: float | None = None) -> bool:
    """Allow the pending request ``req_id``; its poll then mints the token.
    Callers are a signed-in device or the local user only. The request
    stays live for at least :data:`PICKUP_GRACE` seconds after the allow.
    False when no live request with this id awaits an answer."""
    return _answer(req_id, "allowed", now)


def deny_request(req_id: str, now: float | None = None) -> bool:
    """Deny the pending request ``req_id``; its address may not ask again
    for :data:`REQUEST_TTL` seconds. False when no live request with this id
    awaits an answer."""
    return _answer(req_id, "denied", now)


def deny_all_requests(now: float | None = None) -> int:
    """Deny every pending request; how many. Switching access requests off
    calls it: a waiting device ends at its next poll instead of waiting
    out the expiry."""
    now = time.time() if now is None else now
    with _lock():
        records, last = _load_requests(now)
        hits = [r for r in records if r.get("state") == "pending"]
        for r in hits:
            r["state"] = "denied"
        _save_requests(records, last)
    return len(hits)


def cancel_request(req_id: str, poll: str, now: float | None = None) -> bool:
    """The requester withdraws request ``req_id``: removed, so it frees the
    pending slot and the host stops offering it. Only the holder of its
    poll secret can (compared as :func:`poll_access` does); False for a
    wrong secret or an unknown id alike, with nothing removed."""
    now = time.time() if now is None else now
    if not isinstance(req_id, str) or not isinstance(poll, str) or not poll:
        return False
    if _find_request(req_id, poll) is None:
        return False
    with _lock():
        if _find_request(req_id, poll) is None:
            return False
        records, last = _load_requests(now)
        _save_requests([r for r in records if r["id"] != req_id], last)
    return True


def _find_request(req_id: str, poll: str) -> dict | None:
    """The stored record ``req_id``, expired ones included, when ``poll`` is
    its secret; else None."""
    try:
        data = _read("requests.json")
    except (OSError, ValueError):
        return None
    stored = data.get("requests") if isinstance(data, dict) else None
    if not isinstance(stored, list):
        return None
    hit = next((r for r in stored if isinstance(r, dict) and r.get("id") == req_id
                and isinstance(r.get("poll"), str)), None)
    if hit is None or not hmac.compare_digest(_hash(poll).encode(), hit["poll"].encode()):
        return None
    return hit


def poll_access(req_id: str, poll: str, now: float | None = None) -> dict:
    """The answer to request ``req_id`` for the holder of its poll secret.
    ``{"state": "unknown"}`` for a wrong secret, an unknown id and a request
    already picked up or removed alike: the id is shown on the host and
    proves nothing. ``pending`` while unanswered; ``denied`` and ``expired``
    remove the request. ``allowed`` removes it, creates the device (name
    through :func:`clean_device_name`) and carries its new token: once, as
    the request is gone before the device is written. A wrong secret and a
    pending request take no lock: polls cannot hold it from the writers."""
    now = time.time() if now is None else now
    unknown = {"state": "unknown"}
    if not isinstance(req_id, str) or not isinstance(poll, str) or not poll:
        return unknown
    hit = _find_request(req_id, poll)
    if hit is None:
        return unknown
    if _live(hit, now) and hit.get("state") == "pending":
        return {"state": "pending"}
    with _lock():
        hit = _find_request(req_id, poll)
        if hit is None:
            return unknown
        records, last = _load_requests(now)
        if not _live(hit, now):
            _save_requests(records, last)
            return {"state": "expired"}
        state = hit.get("state")
        if state == "pending":
            return {"state": "pending"}
        rest = [r for r in records if r["id"] != req_id]
        if state != "allowed":
            _save_requests(rest, last)
            return {"state": "denied"}
        # Read before the request is removed: a corrupt device store raises
        # store_invalid and leaves the allow for the next poll.
        devices = _load_devices()
        name = clean_device_name(str(hit.get("name", "")))
        _save_requests(rest, last)
        token = secrets.token_urlsafe(32)
        _add_device(devices, name, token, now)
    return {"state": "allowed", "token": token}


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
    """Remove the device with this id, else the one with this name, and
    with it every token it holds. False when neither exists."""
    with _lock():
        stored = _load_devices()
        hit = next((d for d in stored if d.get("id") == id_or_name), None)
        if hit is None:
            hit = next((d for d in stored if d.get("name") == id_or_name), None)
        if hit is None:
            return False
        _save_devices([d for d in stored if d is not hit])
    return True


def sign_out(token: str) -> bool:
    """Drop ``token`` from its device; the device goes with its last token.
    The device's other tokens (a linked client) stay valid. False when no
    device holds it."""
    want = _hash(token) if token else ""
    with _lock():
        stored = _load_devices()
        for d in stored:
            hashes = _hashes(d)
            if want not in hashes:
                continue
            rest = [h for h in hashes if h != want]
            if not rest:
                stored.remove(d)
            else:
                d["hash"], d["linked"] = rest[0], rest[1:]
            _save_devices(stored)
            return True
    return False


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
        for h in _hashes(d):
            if hmac.compare_digest(want, h) and found is None:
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
