"""``podstage serve``: the LAN web service on the stdlib HTTP server.

A connection over the cap is answered 503 before anything is read and
released within the drain deadline; past a hard ceiling it is closed
without a thread. Each served request passes the guards in this order:
header count (431), ``Host`` (421), route lookup (404/405), the device
token on an ``auth`` route (401, a page redirects to ``/login``), then for
POST/PATCH/DELETE a ``Content-Length`` of at most :data:`MAX_BODY`
(411/413), ``Content-Type: application/json`` (415) and, when sent, an
``Origin`` naming the same host (403). An upload route names its own cap
and types (``Route.max_body``/``body_types``); the length is checked before
a byte is read either way. The token check runs before the body
is read: an unknown client cannot make the server read a megabyte. The
``Host`` check is what stops DNS rebinding: a page on another name reaching
this port gets 421. No response carries an ``Access-Control-*`` header, so
no other origin can read one; every response forbids framing, so no other
page can overlay the signed-in UI.
"""

import errno
import os
import signal
import socket
import socketserver
import sys
import threading
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import cast
from urllib.parse import parse_qsl, urlsplit

from ..core import log, runtime
from ..core.actions import app_config
from ..core.jobs import JobRunner
from . import auth, router, routes_core, routes_manage, routes_play, service
from .router import HttpError, Request, Response, Route, split_host
from .sampler import Sampler
from .static import Manifest

MAX_BODY = 1048576
MAX_HEADERS = 64
SOCKET_TIMEOUT = 15
MAX_CONNECTIONS = 32
FILE_CHUNK = 65536

# Over-cap connections that still get a thread for their 503; beyond
# max_connections plus these the socket is closed unanswered. Without the
# ceiling a peer opening connections grows the thread count without bound.
_OVER_CAP_THREADS = 32
# Unread request body drained after a refusal before the socket closes.
# Closing with unread input sends a reset, and the client then loses the
# answer it was about to read (it sees a broken connection, not the 413).
_DRAIN_MAX = 2 * MAX_BODY
_DRAIN_SECONDS = 5.0
_HOSTS_TTL = 30.0
_STATE_CHANGING = frozenset({"POST", "PATCH", "DELETE"})
_STDLIB_CODES = {400: "bad_request", 408: "timeout", 414: "uri_too_long",
                 431: "too_many_headers", 501: "not_implemented",
                 505: "version_not_supported"}

# On every response. frame-ancestors/X-Frame-Options: no other page may
# frame this one (clickjacking a signed-in device). script-src 'self' via
# default-src: no inline or foreign script, a front-end rule the browser
# now enforces. Inline styles stay allowed; they run no code.
_SECURITY_HEADERS = (
    ("X-Content-Type-Options", "nosniff"),
    ("X-Frame-Options", "DENY"),
    ("Content-Security-Policy", ("default-src 'self'; style-src 'self' 'unsafe-inline'; "
                                 "object-src 'none'; base-uri 'none'; form-action 'self'; "
                                 "frame-ancestors 'none'")),
    # The invite page's URL holds a code; no request may carry it onwards.
    ("Referrer-Policy", "no-referrer"),
)

_log = log.get("web")


def default_routes() -> list[Route]:
    return list(routes_core.ROUTES) + list(routes_play.ROUTES) + list(routes_manage.ROUTES)


class App:
    """What a handler reaches through ``Request.app``."""

    def __init__(self, routes: list[Route] | None = None, jobs: JobRunner | None = None,
                 static: Manifest | None = None, bind: str = "", port: int = 0,
                 sampler: Sampler | None = None) -> None:
        self.routes: list[Route] = default_routes() if routes is None else routes
        self.jobs: JobRunner = jobs or JobRunner()
        self.static: Manifest = static or Manifest()
        self.sampler: Sampler = sampler or Sampler()
        self.bind = bind
        self.port = port
        # Set once the uninstall unit is scheduled (routes_manage.uninstall).
        self.uninstall_scheduled = False


# -- Host check ----------------------------------------------------------------

_hosts_lock = threading.Lock()
_hosts: tuple[float, frozenset[str]] | None = None


def _hosts_cache_clear() -> None:
    global _hosts
    with _hosts_lock:
        _hosts = None


def allowed_hosts() -> set[str]:
    """Names and addresses a request may use in ``Host``. Recomputed after
    30 s: a cache kept for the process lifetime would answer 421 to every
    request on an address the host got after the start (DHCP, a second
    interface)."""
    global _hosts
    now = time.monotonic()
    with _hosts_lock:
        if _hosts is not None and now - _hosts[0] <= _HOSTS_TTL:
            return set(_hosts[1])
    names = {"localhost", "127.0.0.1", "::1", *runtime.lan_ips()}
    hostname = socket.gethostname()
    if hostname:
        names |= {hostname, f"{hostname}.local"}
    names = {n.lower() for n in names}
    with _hosts_lock:
        _hosts = (now, frozenset(names))
    return names


def host_ok(header: str | None) -> bool:
    if not header:
        return False
    host, _ = split_host(header)
    return bool(host) and host in allowed_hosts()


def _same_origin(origin: str, host: str) -> bool:
    try:
        parts = urlsplit(origin)
    except ValueError:  # e.g. an unclosed IPv6 bracket
        return False
    if parts.scheme not in ("http", "https") or not parts.netloc:
        return False
    o_host, o_port = split_host(parts.netloc)
    h_host, h_port = split_host(host)
    default = "443" if parts.scheme == "https" else "80"
    return (o_host, o_port or default) == (h_host, h_port or "80")


def _is_length(value: str) -> bool:
    value = value.strip()
    return value.isascii() and value.isdigit()


def resolve_bind(value: str) -> str:
    """Listen address for the ``[web] bind`` value."""
    if value == "lan":
        return "0.0.0.0"
    if value == "127.0.0.1":
        return value
    raise ValueError(f"bind must be 'lan' or '127.0.0.1', not {value!r}")


# -- server --------------------------------------------------------------------

class _Handler(BaseHTTPRequestHandler):
    server_version = "podstage"
    sys_version = ""
    protocol_version = "HTTP/1.1"

    @property
    def srv(self) -> "Server":
        return cast("Server", self.server)

    def setup(self) -> None:
        super().setup()
        # Read per connection, not at class creation: tests shorten it.
        self.connection.settimeout(SOCKET_TIMEOUT)
        self.over_cap = self.srv.active > self.srv.max_connections
        self._body_read = False
        self._drain_max = _DRAIN_MAX

    def handle(self) -> None:
        if self.over_cap:
            self._refuse_busy()
        else:
            super().handle()

    def _refuse_busy(self) -> None:
        """503 without reading the request: parsing it would let a client
        that trickles bytes hold this thread for as long as it likes."""
        resp = router.error(503, "busy", "too many connections")
        head = (f"HTTP/1.1 503 Service Unavailable\r\nServer: {self.server_version}\r\n"
                f"Content-Type: {resp.ctype}\r\nContent-Length: {len(resp.body)}\r\n"
                "X-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n"
                "Connection: close\r\n\r\n")
        try:
            self.wfile.write(head.encode() + resp.body)
        except OSError:
            return
        self._drain(_DRAIN_MAX)

    def version_string(self) -> str:
        return self.server_version

    def log_message(self, format: str, *args) -> None:
        _log.debug("%s %s", self.address_string(), router.redact(format % args))

    def send_error(self, code: int, message: str | None = None,
                   explain: str | None = None) -> None:
        """Errors the stdlib raises while parsing, in the JSON error shape."""
        self.close_connection = True
        self._send(router.error(code, _STDLIB_CODES.get(code, "bad_request"), message or ""),
                   "")

    def do_GET(self) -> None:
        self._handle()

    do_POST = do_PATCH = do_DELETE = do_GET

    def _handle(self) -> None:
        path, _, qs = self.path.partition("?")
        try:
            resp = self._process(path, qs)
        except HttpError as exc:
            resp = router.error(exc.status, exc.code, exc.detail, **exc.extra)
            if exc.status == 405:
                resp.headers.append(("Allow", ", ".join(exc.extra["allow"])))
        pending = 0 if self._body_read else self._declared_length()
        if pending:
            self.close_connection = True
        self._send(resp, path)
        if pending:
            self._drain(pending)

    def _process(self, path: str, qs: str) -> Response:
        if len(self.headers) > MAX_HEADERS:
            self.close_connection = True
            raise HttpError(431, "too_many_headers")
        hosts = self.headers.get_all("Host") or []
        if len(hosts) != 1 or not host_ok(hosts[0]):
            raise HttpError(421, "wrong_host")
        self._drain_max = _DRAIN_MAX
        route, params = router.find(self.srv.app.routes, self.command, path)
        headers = router.Headers(list(self.headers.items()))
        device = None
        if route.auth:
            device = auth.check(auth.token_from(headers))
            if device is None:
                return self._unauthorized(path)
        body = self._read_body(hosts[0], route) if self.command in _STATE_CHANGING else b""
        req = Request(method=self.command, path=path,
                      query=dict(parse_qsl(qs, keep_blank_values=True)),
                      headers=headers, body=body, params=params, device=device,
                      app=self.srv.app, peer=str(self.client_address[0]))
        return router.call(route, req)

    def _unauthorized(self, path: str) -> Response:
        """A page sends the browser to the login, an API call gets 401."""
        if self.command == "GET" and not path.startswith("/api/"):
            return Response(302, ctype="text/plain; charset=utf-8",
                            headers=[("Location", "/login")])
        resp = router.error(401, "unauthorized", "sign in with an invite code")
        resp.headers.append(("WWW-Authenticate", 'Bearer realm="podstage"'))
        return resp

    def _read_body(self, host: str, route: Route) -> bytes:
        if self.headers.get("Transfer-Encoding") is not None:
            raise HttpError(411, "length_required", "send Content-Length, not chunked")
        lengths = self.headers.get_all("Content-Length") or []
        if not lengths:
            raise HttpError(411, "length_required")
        if len(lengths) > 1 or not _is_length(lengths[0]):
            self.close_connection = True
            raise HttpError(400, "bad_length")
        n = int(lengths[0])
        cap = route.max_body or MAX_BODY
        # An authorised upload's refusal drains up to twice its cap, so the
        # client reads the 413 instead of a reset.
        self._drain_max = max(_DRAIN_MAX, 2 * cap)
        if n > cap:
            raise HttpError(413, "too_large", f"at most {cap} bytes")
        # Type and origin before the read: a refused upload is not read.
        ctype = self.headers.get("Content-Type", "").split(";")[0].strip().lower()
        types = route.body_types or ("application/json",)
        if ctype not in types:
            raise HttpError(415, "unsupported_type",
                            "Content-Type must be " + " or ".join(types))
        origin = self.headers.get("Origin")
        if origin is not None and not _same_origin(origin, host):
            raise HttpError(403, "bad_origin")
        body = self.rfile.read(n)
        self._body_read = True
        if len(body) < n:
            self.close_connection = True
            raise HttpError(400, "short_body")
        return body

    def _declared_length(self) -> int:
        """Bytes of request body still on the socket, capped for draining.
        An unreadable length closes the connection: the next request on it
        could not be framed."""
        headers = getattr(self, "headers", None)
        if headers is None:
            return 0
        if headers.get("Transfer-Encoding") is not None:
            return self._drain_max
        value = headers.get("Content-Length") or "0"
        if not _is_length(value):
            self.close_connection = True
            return 0
        return min(int(value), self._drain_max)

    def _drain(self, n: int) -> None:
        """Finish sending, then read and drop up to ``n`` bytes so the close
        does not reset the connection under the client. Returns within
        ``_DRAIN_SECONDS`` in total, however the client trickles."""
        try:
            self.wfile.flush()
            self.connection.shutdown(socket.SHUT_WR)
            deadline = time.monotonic() + _DRAIN_SECONDS
            while n > 0:
                left = deadline - time.monotonic()
                if left <= 0:
                    break
                self.connection.settimeout(left)
                chunk = self.rfile.read1(min(n, 65536))
                if not chunk:
                    break
                n -= len(chunk)
        except OSError:
            pass

    def _send(self, resp: Response, path: str) -> None:
        with ExitStack() as stack:
            f = None
            length = len(resp.body)
            if resp.file is not None:
                try:
                    f = stack.enter_context(open(resp.file, "rb"))
                    length = os.fstat(f.fileno()).st_size
                except OSError:
                    resp = router.error(404, "not_found")
                    length = len(resp.body)
            self.send_response(resp.status)
            self.send_header("Content-Type", resp.ctype)
            no_body = resp.status in (204, 304)
            if not no_body:
                self.send_header("Content-Length", str(length))
            for key, value in _SECURITY_HEADERS:
                self.send_header(key, value)
            # An API answer is never stored unless the route says otherwise
            # (the preview revalidates by ETag, which no-store would defeat).
            if path.startswith("/api/") and not any(
                    k.lower() == "cache-control" for k, _ in resp.headers):
                self.send_header("Cache-Control", "no-store")
            for key, value in resp.headers:
                self.send_header(key, value)
            if self.close_connection:
                self.send_header("Connection", "close")
            self.end_headers()
            if no_body:
                return
            if f is not None:
                self._send_file(f, length)
            else:
                self.wfile.write(resp.body)

    def _send_file(self, f, length: int) -> None:
        """Exactly ``length`` bytes in chunks of :data:`FILE_CHUNK`, never
        the whole file in memory. A file growing after the ``fstat`` (a build
        rewriting it) would otherwise overrun ``Content-Length`` and misframe
        the next answer on the connection; one that shrank closes it, as the
        client still waits for the promised bytes."""
        while length > 0:
            chunk = f.read(min(length, FILE_CHUNK))
            if not chunk:
                self.close_connection = True
                return
            self.wfile.write(chunk)
            length -= len(chunk)


class Server(ThreadingHTTPServer):
    """One thread per connection; at most ``max_connections`` get served,
    the rest answer 503."""

    daemon_threads = True

    def __init__(self, address: tuple[str, int], app: App) -> None:
        self.app = app
        self.max_connections = MAX_CONNECTIONS
        self.active = 0
        self._active_lock = threading.Lock()
        super().__init__(address, _Handler)

    def server_bind(self) -> None:
        # HTTPServer.server_bind resolves the FQDN of the address, a DNS
        # lookup that can stall the start; the name is never used here.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = str(self.server_address[0]), self.server_address[1]

    def process_request(self, request, client_address) -> None:
        with self._active_lock:
            full = self.active >= self.max_connections + _OVER_CAP_THREADS
            if not full:
                self.active += 1
        if full:
            self.shutdown_request(request)
            return
        slot = _Slot(self)
        thread = threading.Thread(target=self._run_connection,
                                  args=(request, client_address, slot), daemon=True)
        try:
            thread.start()
        except BaseException:
            slot.release()
            raise

    def _run_connection(self, request, client_address, slot: "_Slot") -> None:
        try:
            self.process_request_thread(request, client_address)
        finally:
            slot.release()

    def handle_error(self, request, client_address) -> None:
        # A client that went away mid-answer; the stdlib prints a traceback.
        _log.debug("connection from %s failed", client_address, exc_info=True)


class _Slot:
    """One counted connection. Released once: the thread's exit and a failed
    or interrupted start may both release it, and a second decrement would
    raise the cap for good."""

    def __init__(self, httpd: Server) -> None:
        self._httpd = httpd
        self._held = True

    def release(self) -> None:
        with self._httpd._active_lock:
            if self._held:
                self._held = False
                self._httpd.active -= 1


def make_server(bind: str, port: int, app: App | None = None) -> Server:
    """Bound and listening; ``port=0`` picks a free one."""
    app = app or App()
    httpd = Server((bind, port), app)
    app.bind = bind
    app.port = httpd.server_address[1]
    return httpd


class _Stop(BaseException):
    """Raised by the SIGTERM handler. Not an Exception: socketserver hands
    those raised while accepting to handle_error, which would swallow the
    stop and leave the service running until SIGKILL."""


def _stop(_signum, _frame) -> None:
    raise _Stop


def serve(bind: str | None = None, port: int | None = None) -> int:
    """Run until SIGINT or SIGTERM. ``bind``/``port`` default to ``[web]``.
    SIGTERM (a service stop) ends the loop like Ctrl-C does; with the
    default action the process dies without running cleanup or flushing
    buffered output, and the mDNS publisher outlives a manual run."""
    if bind is None or port is None:
        web = app_config().web
        bind = web.bind if bind is None else bind
        port = web.port if port is None else port
    try:
        addr = resolve_bind(bind)
    except ValueError as exc:
        print(f"podstage serve: {exc}", file=sys.stderr)
        return 2
    if not 0 < port < 65536:
        print(f"podstage serve: port {port} is out of range", file=sys.stderr)
        return 2
    try:
        httpd = make_server(addr, port)
    except OSError as exc:
        if exc.errno == errno.EADDRINUSE:
            print(f"podstage serve: port {port} is in use", file=sys.stderr)
        else:
            print(f"podstage serve: cannot listen on {addr}:{port}: {exc.strerror}",
                  file=sys.stderr)
        return 1
    _log.info("podstage serve: listening on http://%s:%d", addr, port)
    service.record_served()
    previous = signal.signal(signal.SIGTERM, _stop)
    mdns = None
    try:
        mdns = service.start_mdns(port, bind)
        httpd.serve_forever()
    except (KeyboardInterrupt, _Stop):
        pass
    finally:
        signal.signal(signal.SIGTERM, previous)
        httpd.server_close()
        service.stop_mdns(mdns)
    return 0
