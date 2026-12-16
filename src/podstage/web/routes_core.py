"""Routes outside play and manage: hello, the pages and their static files,
the client package and its install script."""

import html
import re
import socket

from .. import API_LEVEL, __version__, config, resources
from ..core.actions import app_config
from ..ui import i18n
from . import auth, clientpkg
from .router import Request, Response, Route, error, host_port, json_response


def _desktop_language() -> str | None:
    """The language the desktop app set explicitly, None for ``auto``, an
    unknown code or an unreadable config: hello answers on every config,
    and the browser's language stands in then."""
    try:
        code = str(app_config().language).strip().lower()
    except config.ConfigInvalid:
        return None
    return code if code in i18n.AVAILABLE else None


def _client() -> dict | None:
    pkg = clientpkg.locate()
    if pkg is None:
        return None
    return {"version": pkg.version, "sha256": pkg.sha256, "size": pkg.size}


def access_requests_on() -> bool:
    """``[web] access_requests`` for hello; False for an unreadable config,
    on which the request route answers 500."""
    try:
        return app_config().web.access_requests
    except config.ConfigInvalid:
        return False


def hello(_req: Request) -> Response:
    return json_response({
        "product": "podstage",
        "version": __version__,
        "api": API_LEVEL,
        "auth": "invite",
        "host": socket.gethostname(),
        "client": _client(),
        "lang": _desktop_language(),
        "access_requests": access_requests_on(),
    })


def _file(req: Request, name: str) -> Response:
    hit = req.app.static.get(name)
    if hit is None:
        return error(404, "not_found")
    # no-cache: the browser revalidates by ETag, so a new release is picked
    # up on the next load instead of after a heuristic expiry.
    headers = [("ETag", hit.etag), ("Cache-Control", "no-cache")]
    if req.headers.get("If-None-Match") == hit.etag:
        return Response(304, ctype=hit.ctype, headers=headers)
    if hit.body is not None:
        return Response(body=hit.body, ctype=hit.ctype, headers=headers)
    return Response(ctype=hit.ctype, headers=headers, file=hit.path)


def index(req: Request) -> Response:
    return _file(req, "index.html")


def login(req: Request) -> Response:
    return _file(req, "login.html")


def invite_page(req: Request) -> Response:
    """The invite page with the code (upper case, as the host shows it) and
    the address the client used. It neither checks nor counts the code: a
    link preview fetching it cannot spend a try or burn the invite; only the
    POST to ``auth/pair`` does."""
    hit = req.app.static.get("invite.html")
    if hit is None or hit.path is None:
        return error(404, "not_found")
    try:
        text = hit.path.read_text()
    except OSError:
        return error(404, "not_found")
    text = (text.replace("{{code}}", html.escape(req.params["code"].upper()))
                .replace("{{host}}", html.escape(host_port(req))))
    # no-store: the page carries a live code.
    return Response(body=text.encode(), ctype=hit.ctype, headers=[("Cache-Control", "no-store")])


# Values templated into install.sh, inside single quotes. The Host guard
# admits only this host's names and addresses and host_port keeps a digit
# port only; the pattern checks again that no quote or shell character
# can reach the script.
_SCRIPT_CODE = re.compile(r"[A-Z2-9]{6}")
_SCRIPT_HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?|\[[0-9a-f:.]+\]):[0-9]{1,5}")
# install.sh for a code that is not the live invite. Answered with 200: a
# 404 under `curl -fsSL … | sh` hands sh an empty script, which ends with 0
# and nothing printed. Carries neither the code nor the host.
_DEAD_SCRIPT = (
    "#!/bin/sh\n"
    "echo 'podstage: this invite code expired or was used. "
    "Create a new invite on the host (Add device).' >&2\n"
    "exit 1\n")
_SCRIPT_TYPE = "text/x-shellscript; charset=utf-8"


def _live_code(req: Request) -> str:
    """The request's code in upper case when it is the live invite's, else
    ``""``. A wrong code of the right shape spends a try like a sign-in
    (``auth.invite_live``); the live code spends nothing. Taken in any
    case, as sign-in takes it: a link may carry it in lower case."""
    code = req.params["code"].upper()
    return code if _SCRIPT_CODE.fullmatch(code) and auth.invite_live(code) else ""


def install_script(req: Request) -> Response:
    """``install.sh`` for the live invite: downloads the client package and
    starts its assistant with host and code filled in. Any other code gets
    a script that names the dead invite on stderr and exits 1. Fetching it
    does not spend the invite."""
    code = _live_code(req)
    # no-store: the script carries a live code.
    no_store = [("Cache-Control", "no-store")]
    if not code:
        return Response(body=_DEAD_SCRIPT.encode(), ctype=_SCRIPT_TYPE, headers=no_store)
    host = host_port(req)
    if not _SCRIPT_HOST.fullmatch(host):
        return error(421, "wrong_host")
    try:
        text = (resources.ROOT / "assets" / "client" / "install.sh").read_text()
    except OSError:
        return error(404, "not_found")
    text = text.replace("{{host}}", host, 1).replace("{{code}}", code, 1)
    return Response(body=text.encode(), ctype=_SCRIPT_TYPE, headers=no_store)


def client_package(_req: Request) -> Response:
    """The located client package, streamed by the server. Open like
    hello: a Deck installs before it is paired. The routes capture nothing,
    so no request can name another file. The download is named
    ``podstage-client.AppImage``: AppRun starts the client for a file name
    that contains ``client``, the desktop app otherwise."""
    pkg = clientpkg.locate()
    if pkg is None:
        return error(404, "no_client_package")
    return Response(ctype="application/octet-stream", file=pkg.path,
                    headers=[("Content-Disposition", f'attachment; filename="{clientpkg.DOWNLOAD_NAME}"')])


def invite_client(req: Request) -> Response:
    """The client package named after host, port and the live invite's code
    (:func:`clientpkg.invite_name`): the downloaded client signs in without
    typing either. 404 for any other code, which spends a try like
    ``install.sh``; without a package the code is not looked at. The host
    part is the address the browser used, which reaches this host."""
    pkg = clientpkg.locate()
    if pkg is None:
        return error(404, "no_client_package")
    code = _live_code(req)
    if not code:
        return error(404, "not_found")
    host, _, port = host_port(req).rpartition(":")
    # host_port keeps any run of digits; invite_name refuses a port past 5.
    name = clientpkg.invite_name(host, int(port) if len(port) <= 5 else 0, code)
    # no-store: the file name carries a live code.
    return Response(ctype="application/octet-stream", file=pkg.path,
                    headers=[("Content-Disposition", f'attachment; filename="{name}"'),
                             ("Cache-Control", "no-store")])


def static_file(req: Request) -> Response:
    p = req.params
    return _file(req, "/".join(p[k] for k in ("dir", "sub", "name") if k in p))


ROUTES = [
    Route("GET", "/api/v1/hello", hello, auth=False, group="core"),
    Route("GET", "/", index, group="core"),
    Route("GET", "/login", login, auth=False, group="core"),
    Route("GET", "/i/{code}", invite_page, auth=False, group="core"),
    Route("GET", "/i/{code}/install.sh", install_script, auth=False, group="core"),
    Route("GET", "/i/{code}/client", invite_client, auth=False, group="core"),
    Route("GET", "/static/{name}", static_file, auth=False, group="core"),
    Route("GET", "/static/{dir}/{name}", static_file, auth=False, group="core"),
    Route("GET", "/static/{dir}/{sub}/{name}", static_file, auth=False, group="core"),
    # The first is the clients' update and install.sh path.
    Route("GET", "/client/podstage.AppImage", client_package, auth=False, group="core"),
    Route("GET", f"/client/{clientpkg.DOWNLOAD_NAME}", client_package, auth=False, group="core"),
    Route("GET", "/client", client_package, auth=False, group="core"),
]
