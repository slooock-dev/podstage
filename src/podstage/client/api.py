"""The host's ``/api/v1`` over urllib.

Every call maps the answer onto three exceptions: :class:`Unauthorized`
(401: the token was revoked or never valid, the client asks for a new
code), :class:`HostUnreachable` (no TCP answer, a timeout, a dropped
connection: the client offers a retry) and :class:`ApiError` (any other
status, with the server's error body). A redirect is never followed and no
proxy is used: either would carry the device token to another host.
"""

import http.client
import ipaddress
import json
import os
import re
import tempfile
import time
import urllib.error
import urllib.request
from collections.abc import Callable
from pathlib import Path
from urllib.parse import quote, unquote, urlencode, urlsplit

from .. import API_LEVEL as _API_LEVEL

# The API level this client speaks; hello() answers the host's as ``api``.
API_LEVEL = _API_LEVEL
DEFAULT_PORT = 47800
# The host's streaming backends (core.backends.BACKENDS), in its order.
BACKENDS = ("sunshine", "moonshine")

# The host holds a pairing request open until the device confirms it
# (play.PAIR_CONFIRM_S, 60 s); a shorter read timeout reports a pairing
# that is still waiting as an unreachable host.
PAIR_TIMEOUT = 75.0

_CHUNK = 1 << 16
_HOSTNAME = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*\.?")


class HostUnreachable(Exception):
    """No answer from the host: refused, timed out or dropped."""


class Unauthorized(Exception):
    """401: the token is missing, revoked or unknown to this host."""


class ApiError(Exception):
    """Any other error status. ``code`` and ``detail`` come from the
    server's error body; ``fields`` (422), ``blockers`` (409 ``blocked``)
    and ``job`` (409 ``busy``) when the route sets them. A body that is not
    podstage's error shape gives ``code`` ``bad_response``."""

    def __init__(self, status: int, code: str, detail: str = "", fields: dict | None = None,
                 blockers: list[dict] | None = None, job: str = "") -> None:
        super().__init__(f"{status} {code}: {detail}" if detail else f"{status} {code}")
        self.status = status
        self.code = code
        self.detail = detail
        self.fields = fields or {}
        self.blockers = blockers or []
        self.job = job


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


_opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect())


def normalize_host(text: str) -> str:
    """``http://<host>:<port>`` for what a user typed: an address or name,
    with or without port, with or without ``http://``. Port defaults to
    :data:`DEFAULT_PORT`. Raises ``ValueError`` for another scheme, a path,
    a query, credentials or a malformed host or port."""
    text = text.strip()
    if "://" in text:
        scheme, _, rest = text.partition("://")
        if scheme.lower() != "http":
            raise ValueError(f"only http is supported, not {scheme!r}")
        text = rest
    parts = urlsplit("http://" + text)
    if parts.username is not None or parts.password is not None or "@" in parts.netloc:
        raise ValueError("credentials are not part of a host address")
    if parts.path not in ("", "/") or parts.query or parts.fragment or "?" in text or "#" in text:
        raise ValueError("a host address has no path")
    host = (parts.hostname or "").lower()
    if not host:
        raise ValueError("no host given")
    port = parts.port            # ValueError for a non-numeric or out-of-range port
    if port == 0:
        raise ValueError("port 0 is not a port")
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        if not _HOSTNAME.fullmatch(host):
            raise ValueError(f"not a host name: {host!r}") from None
        shown = host
    else:
        shown = f"[{ip.compressed}]" if ip.version == 6 else ip.compressed
    return f"http://{shown}:{port or DEFAULT_PORT}"


def _path(*segments: str) -> str:
    return "/api/v1/" + "/".join(quote(s, safe="") for s in segments)


def _error(status: int, body: bytes) -> Exception:
    if status == 401:
        return Unauthorized("sign in again with an invite code")
    try:
        err = json.loads(body)["error"]
        code = err["code"]
        if not isinstance(code, str):
            raise TypeError(code)
    except (ValueError, KeyError, TypeError):
        return ApiError(status, "bad_response", f"HTTP {status}")
    fields = err.get("fields")
    blockers = err.get("blockers")
    job = err.get("job")
    return ApiError(status, code, str(err.get("detail") or ""),
                    fields=fields if isinstance(fields, dict) else None,
                    blockers=[b for b in blockers if isinstance(b, dict)]
                    if isinstance(blockers, list) else None,
                    job=job if isinstance(job, str) else "")


class HostApi:
    """One host at ``base``, calling as the device that holds ``token``.
    ``base`` passes :func:`normalize_host` (``ValueError`` otherwise), so the
    token only ever goes to ``http://host:port``. ``timeout`` bounds the
    connect and each read, in seconds."""

    def __init__(self, base: str, token: str = "", timeout: float = 5.0) -> None:
        self.base = normalize_host(base)
        self.token = token
        self.timeout = timeout

    # -- transport ---------------------------------------------------------------

    def _open(self, method: str, path: str, body: dict | None = None,
              headers: dict[str, str] | None = None, timeout: float | None = None):
        """The open response for a 2xx or 304; raises the mapped exception
        for anything else. The caller closes the response."""
        if not path.startswith("/") or path.startswith("//"):
            # base + "@other/x" would name another host with base as credentials.
            raise ValueError(f"not a path on the host: {path!r}")
        req = urllib.request.Request(self.base + path, method=method)
        if self.token:
            req.add_header("Authorization", f"Bearer {self.token}")
        if body is not None:
            req.data = json.dumps(body).encode()
            req.add_header("Content-Type", "application/json")
        for key, value in (headers or {}).items():
            req.add_header(key, value)
        try:
            return _opener.open(req, timeout=self.timeout if timeout is None else timeout)
        except urllib.error.HTTPError as exc:
            with exc:
                if exc.code == 304:
                    raise _NotModified from None
                if exc.code == 302 and exc.headers.get("Location") == "/login":
                    # A page outside /api/ answers a missing token this way.
                    raise Unauthorized("sign in again with an invite code") from None
                try:
                    payload = exc.read()
                except (OSError, http.client.HTTPException):
                    payload = b""
            raise _error(exc.code, payload) from None
        except (urllib.error.URLError, OSError, http.client.HTTPException) as exc:
            raise HostUnreachable(f"{self.base}: {getattr(exc, 'reason', exc)}") from None

    def _call(self, method: str, path: str, body: dict | None = None,
              query: dict[str, str] | None = None, timeout: float | None = None):
        if query:
            path += "?" + urlencode(query)
        resp = self._open(method, path, body, timeout=timeout)
        try:
            with resp:
                payload = resp.read()
                status = resp.status
        except (OSError, http.client.HTTPException) as exc:
            raise HostUnreachable(f"{self.base}: {exc}") from None
        try:
            return json.loads(payload)
        except ValueError:
            raise ApiError(status, "bad_response", "the answer is not JSON") from None

    def _json(self, method: str, path: str, body: dict | None = None,
              query: dict[str, str] | None = None, timeout: float | None = None) -> dict:
        data = self._call(method, path, body, query, timeout)
        if not isinstance(data, dict):
            raise ApiError(200, "bad_response", "the answer is not a JSON object")
        return data

    # -- routes ------------------------------------------------------------------

    def hello(self) -> dict:
        """``product``, ``version``, ``api``, ``auth``, ``host``; no token needed."""
        return self._json("GET", _path("hello"))

    def pair_device(self, code: str, device: str) -> str:
        """Redeem an invite ``code`` as ``device``; the new token, also kept
        on this object."""
        token = self._json("POST", _path("auth", "pair"), {"code": code, "device": device}).get("token")
        if not isinstance(token, str) or not token:
            raise ApiError(200, "bad_response", "no token in the answer")
        self.token = token
        return token

    def request_access(self, device: str) -> dict:
        """Ask the host for access as ``device``, without a code:
        ``{"id", "poll", "check"}``. Only the holder of ``poll`` picks up
        the answer (:meth:`poll_access`); ``check`` is the number the host
        shows beside the request."""
        data = self._json("POST", _path("auth", "request"), {"device": device})
        if not (isinstance(data.get("id"), str) and data["id"]
                and isinstance(data.get("poll"), str) and data["poll"]
                and isinstance(data.get("check"), int)):
            raise ApiError(200, "bad_response", "no request in the answer")
        return data

    def poll_access(self, id: str, poll: str) -> dict:
        """The answer to request ``id``: ``state`` ``pending``, ``allowed``
        (with ``token``, once), ``denied``, ``expired`` or ``unknown``. The
        token is not kept on this object."""
        return self._json("POST", _path("auth", "request", "poll"), {"id": id, "poll": poll})

    def cancel_access(self, id: str, poll: str, timeout: float = 2.0) -> None:
        """Withdraw request ``id``; the host answers the same whether or
        not it knew it."""
        self._json("POST", _path("auth", "request", "cancel"), {"id": id, "poll": poll},
                   timeout=timeout)

    def state(self) -> dict:
        return self._json("GET", _path("state"))

    def check(self, sandbox: str, **answers) -> list[dict]:
        """Blockers of a start with ``answers`` (``force``,
        ``close_sandbox_steam``, ``confirm_desktop_steam``, ``resolution``)."""
        return self._json("POST", _path("session", "check"),
                          {"sandbox": sandbox, **answers}).get("blockers", [])

    def _job_id(self, data: dict) -> str:
        job = data.get("job")
        if not isinstance(job, str) or not job:
            raise ApiError(200, "bad_response", "no job id in the answer")
        return job

    def start(self, sandbox: str, **answers) -> str:
        """Job id of the start; :class:`ApiError` 409 ``blocked`` with the
        blockers, 409 ``busy`` with the running job."""
        return self._job_id(self._json("POST", _path("session", "start"),
                                       {"sandbox": sandbox, **answers}))

    def login(self, sandbox: str, **answers) -> str:
        return self._job_id(self._json("POST", _path("session", "login"),
                                       {"sandbox": sandbox, **answers}))

    def finish_login(self, sandbox: str, **answers) -> str:
        """Replace the running streamed login with the regular session."""
        return self._job_id(self._json("POST", _path("session", "finish-login"),
                                       {"sandbox": sandbox, **answers}))

    def stop(self, sandbox: str) -> str:
        return self._job_id(self._json("POST", _path("session", "stop"), {"sandbox": sandbox}))

    def job(self, id: str) -> dict:
        return self._json("GET", _path("jobs", id))

    def wait_job(self, id: str, on_update: Callable[[dict], None] | None = None,
                 poll: float = 1.0, timeout: float = 600) -> dict:
        """Poll until the job leaves ``running``; its final dict (``state``
        ``done``, ``failed`` or ``blocked``). ``on_update`` gets every polled
        dict, the final one included. Raises ``TimeoutError`` after
        ``timeout`` seconds; the job keeps running on the host."""
        deadline = time.monotonic() + timeout
        while True:
            data = self.job(id)
            if on_update is not None:
                on_update(data)
            if data.get("state") != "running":
                return data
            if time.monotonic() + poll > deadline:
                raise TimeoutError(f"job {id} still running after {timeout:g} s")
            time.sleep(poll)

    def connect(self, sandbox: str) -> dict:
        return self._json("GET", _path("session", "connect"), query={"sandbox": sandbox})

    def pairings(self, sandbox: str) -> list[dict]:
        data = self._call("GET", _path("session", "pairings"), query={"sandbox": sandbox})
        if not isinstance(data, list):
            raise ApiError(200, "bad_response", "the answer is not a list")
        return data

    def pair(self, sandbox: str, pin: str, pairing_id: str = "", client_id: str = "") -> bool:
        """Enter ``pin`` for a waiting Moonlight pairing. ``client_id``:
        Moonlight's id, which moonshine needs (empty: the host's default).
        Waits up to :data:`PAIR_TIMEOUT` for the host's answer."""
        data = self._json("POST", _path("session", "pair"),
                          {"sandbox": sandbox, "pin": pin, "pairing_id": pairing_id,
                           "client_id": client_id},
                          timeout=max(self.timeout, PAIR_TIMEOUT))
        return data.get("paired") is True

    def create_sandbox(self, name: str) -> dict:
        return self._json("POST", _path("sandboxes"), {"name": name})

    def set_backend(self, sandbox: str, backend: str) -> dict:
        """The sandbox as written with ``backend``; the next start uses it.
        Pairings are per backend: the next connect pairs Moonlight again."""
        return self._json("PATCH", _path("sandboxes", sandbox), {"backend": backend})

    def preview(self, sandbox: str, etag: str = "") -> tuple[bytes | None, str]:
        """``(png, etag)`` of the running sandbox's frame. ``(None, etag)``
        when the frame behind ``etag`` is unchanged, ``(None, "")`` when
        there is none (404 ``no_preview``: stopped, or no frame yet). Any
        other 404, such as a host without the route, raises."""
        path = _path("session", "preview.png") + "?" + urlencode({"sandbox": sandbox})
        try:
            resp = self._open("GET", path, headers={"If-None-Match": etag} if etag else None)
        except _NotModified:
            return None, etag
        except ApiError as exc:
            if exc.status == 404 and exc.code == "no_preview":
                return None, ""
            raise
        try:
            with resp:
                return resp.read(), resp.headers.get("ETag", "")
        except (OSError, http.client.HTTPException) as exc:
            raise HostUnreachable(f"{self.base}: {exc}") from None

    def download(self, path: str, dest: Path,
                 on_progress: Callable[[int, int | None], None] | None = None) -> None:
        """Fetch ``path`` on the host into ``dest``, through a temp file in
        the same directory renamed on success: a failed or short download
        leaves no file. ``on_progress(done, total)`` after each chunk;
        ``total`` is None when the host sends no length. ``path`` is a path
        the host named, with an optional query: each segment is quoted once
        (an already quoted one is not quoted again), the query is kept.
        ``dest.parent`` is created."""
        if not path.startswith("/") or path.startswith("//"):
            raise ValueError(f"not a path on the host: {path!r}")
        path, sep, query = path.partition("?")
        url = "/".join(quote(unquote(s), safe="") for s in path.split("/"))
        if sep:
            url += "?" + quote(query, safe="=&%+")
        with self._open("GET", url) as resp:
            dest.parent.mkdir(parents=True, exist_ok=True)
            length = resp.headers.get("Content-Length", "")
            total = int(length) if length.isascii() and length.isdigit() else None
            fd, tmp = tempfile.mkstemp(dir=dest.parent, prefix=f".{dest.name}.")
            try:
                with os.fdopen(fd, "wb") as f:
                    done = 0
                    while chunk := self._read(resp):
                        f.write(chunk)
                        done += len(chunk)
                        if on_progress is not None:
                            on_progress(done, total)
                if total is not None and done != total:
                    raise HostUnreachable(f"{self.base}: download ended at {done} of {total} bytes")
                os.replace(tmp, dest)
            except BaseException:
                Path(tmp).unlink(missing_ok=True)
                raise

    def _read(self, resp) -> bytes:
        try:
            return resp.read(_CHUNK)
        except (OSError, http.client.HTTPException) as exc:
            raise HostUnreachable(f"{self.base}: {exc}") from None


class _NotModified(Exception):
    """304 to a conditional request; :meth:`HostApi.preview` turns it into
    ``(None, etag)``."""
