"""Request, response and the fixed route table.

A route pattern is a path whose brace segments capture exactly one segment
of ``[A-Za-z0-9._-]{1,64}``, never ``.`` or ``..``. Nothing is
percent-decoded: an encoded segment cannot match a capture, so a captured
value is safe to use as a dict key and never reaches a path join.
"""

import json
import re
from collections.abc import Callable, Iterator, Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING

from .. import config
from ..core import locks, log
from ..core.actions.types import ActionError, Blocked, FieldErrors

if TYPE_CHECKING:
    from .server import App

_SEGMENT = re.compile(r"[A-Za-z0-9._-]{1,64}")

_log = log.get("web")


class Headers(Mapping[str, str]):
    """Read-only request headers, keys case-insensitive. A repeated header
    keeps its first value."""

    def __init__(self, items: list[tuple[str, str]] | None = None) -> None:
        self._d: dict[str, str] = {}
        for key, value in items or []:
            self._d.setdefault(key.lower(), value)

    def __getitem__(self, key: str) -> str:
        return self._d[key.lower()]

    def __iter__(self) -> Iterator[str]:
        return iter(self._d)

    def __len__(self) -> int:
        return len(self._d)


class HttpError(Exception):
    """Answer with ``status`` and the error body ``code``/``detail``/``extra``."""

    def __init__(self, status: int, code: str, detail: str = "", **extra) -> None:
        super().__init__(detail or code)
        self.status = status
        self.code = code
        self.detail = detail
        self.extra = extra


@dataclass
class Request:
    """``peer`` is the address of the connected socket, never a header: no
    client can name another address for itself."""
    method: str
    path: str
    query: dict[str, str]
    headers: Mapping[str, str]
    body: bytes
    params: dict[str, str]
    device: dict | None
    app: "App"
    peer: str = ""

    def json(self) -> dict:
        """The body as a JSON object; anything else is 400 ``bad_json``."""
        try:
            data = json.loads(self.body)
        except (ValueError, UnicodeDecodeError) as exc:
            raise HttpError(400, "bad_json", "body is not JSON") from exc
        if not isinstance(data, dict):
            raise HttpError(400, "bad_json", "body must be a JSON object")
        return data


@dataclass
class Response:
    status: int = 200
    body: bytes = b""
    ctype: str = "application/json"
    headers: list[tuple[str, str]] = field(default_factory=list)
    file: Path | None = None


def json_response(data, status: int = 200) -> Response:
    return Response(status, json.dumps(data).encode())


def error(status: int, code: str, detail: str = "", **extra) -> Response:
    return json_response({"error": {"code": code, "detail": detail, **extra}}, status)


def split_host(value: str) -> tuple[str, str]:
    """``(host, port)`` of a ``Host`` value, IPv6 brackets removed, host
    lower case; port ``""`` when absent."""
    value = value.strip()
    if value.startswith("["):
        end = value.find("]")
        if end < 0:
            return value.lower(), ""
        rest = value[end + 1:]
        return value[1:end].lower(), rest[1:] if rest.startswith(":") else ""
    if value.count(":") == 1:
        host, port = value.split(":")
        return host.lower(), port
    return value.lower(), ""


def host_port(req: Request) -> str:
    """``host:port`` the client reached this server on, rebuilt from the
    checked ``Host`` header. The port part is not checked by the Host guard
    and may hold any text: it is kept only when it is digits, else the
    listening port stands in."""
    host, port = split_host(req.headers.get("Host", ""))
    if ":" in host:
        host = f"[{host}]"
    if not (port.isascii() and port.isdigit()):
        port = str(req.app.port)
    return f"{host}:{port}"


_INVITE_PATH = re.compile(r"/i/[^/?\s'\"]+")


def redact(text: str) -> str:
    """``text`` with the code of every ``/i/<code>`` path replaced. Every log
    line naming a request path or line goes through this: the invite code
    is a secret like a token."""
    return _INVITE_PATH.sub("/i/<code>", text)


@dataclass(frozen=True)
class Route:
    """``max_body`` (0: the server's ``MAX_BODY``) and ``body_types`` (empty:
    ``application/json``) relax the body rules for one route, an upload;
    every other route keeps the JSON cap."""
    method: str
    pattern: str
    handler: Callable[[Request], Response]
    auth: bool = True
    action: str = ""
    group: str = "manage"
    max_body: int = 0
    body_types: tuple[str, ...] = ()


def _match(pattern: str, path: str) -> dict[str, str] | None:
    want = pattern.split("/")
    got = path.split("/")
    if len(want) != len(got):
        return None
    params: dict[str, str] = {}
    for w, g in zip(want, got, strict=True):
        if w.startswith("{") and w.endswith("}"):
            if g in (".", "..") or not _SEGMENT.fullmatch(g):
                return None
            params[w[1:-1]] = g
        elif w != g:
            return None
    return params


def find(routes: list[Route], method: str, path: str) -> tuple[Route, dict[str, str]]:
    """The route for ``method`` and ``path`` and its captures. Raises
    :class:`HttpError` 404 for an unknown path, 405 for a known path with
    another method."""
    allowed: list[str] = []
    for route in routes:
        params = _match(route.pattern, path)
        if params is None:
            continue
        if route.method == method:
            return route, params
        allowed.append(route.method)
    if allowed:
        raise HttpError(405, "method_not_allowed", allow=sorted(set(allowed)))
    raise HttpError(404, "not_found")


def call(route: Route, req: Request) -> Response:
    """Run the handler; every exception becomes an error response. The
    detail of an unexpected one is logged, never returned: it can name
    paths and internals of the host."""
    try:
        return route.handler(req)
    except HttpError as exc:
        return error(exc.status, exc.code, exc.detail, **exc.extra)
    except ActionError as exc:
        extra = dict(exc.extra)
        if isinstance(exc, FieldErrors):
            extra["fields"] = exc.fields
        if isinstance(exc, Blocked):
            extra["blockers"] = [b.to_dict() for b in exc.blockers]
        return error(exc.status, exc.code, exc.detail, **extra)
    except config.ConfigInvalid as exc:
        return error(500, "config_invalid", str(exc))
    except locks.LockBusy:
        # The message names the lock file's path; the code is enough.
        return error(503, "busy", "state is locked by another process, try again")
    except Exception:  # noqa: BLE001 - every request gets an answer
        _log.exception("%s %s failed", req.method, redact(req.path))
        return error(500, "internal")


def dispatch(routes: list[Route], req: Request) -> Response:
    try:
        route, req.params = find(routes, req.method, req.path)
    except HttpError as exc:
        return error(exc.status, exc.code, exc.detail, **exc.extra)
    return call(route, req)
