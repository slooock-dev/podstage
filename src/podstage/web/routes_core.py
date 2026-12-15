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


def hello(_req: Request) -> Response:
    return json_response({
        "product": "podstage",
        "version": __version__,
        "api": API_LEVEL,
        "auth": "invite",
        "host": socket.gethostname(),
        "client": _client(),
        "lang": _desktop_language(),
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
    """The invite page with the code and the address the client used. It
    neither checks nor counts the code: a link preview fetching it cannot
    spend a try or burn the invite; only the POST to ``auth/pair`` does."""
    hit = req.app.static.get("invite.html")
    if hit is None or hit.path is None:
        return error(404, "not_found")
    try:
        text = hit.path.read_text()
    except OSError:
        return error(404, "not_found")
    text = (text.replace("{{code}}", html.escape(req.params["code"]))
                .replace("{{host}}", html.escape(host_port(req))))
    # no-store: the page carries a live code.
    return Response(body=text.encode(), ctype=hit.ctype, headers=[("Cache-Control", "no-store")])


# Values templated into install.sh, inside single quotes. The Host guard
# admits only this host's names and addresses and host_port keeps a digit
# port only; the pattern checks again that no quote or shell character
# can reach the script.
_SCRIPT_CODE = re.compile(r"[A-Z2-9]{6}")
_SCRIPT_HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?|\[[0-9a-f:.]+\]):[0-9]{1,5}")


def install_script(req: Request) -> Response:
    """``install.sh`` for the live invite: downloads the client package and
    starts its assistant with host and code filled in. 404 for a code of
    another shape or one that is not the live invite's; a wrong code
    spends a try like a sign-in. Fetching it does not spend the invite.
    The code is taken in any case, as sign-in takes it: the invite page
    renders it as the link carried it."""
    code = req.params["code"].upper()
    if not _SCRIPT_CODE.fullmatch(code) or not auth.invite_live(code):
        return error(404, "not_found")
    host = host_port(req)
    if not _SCRIPT_HOST.fullmatch(host):
        return error(421, "wrong_host")
    try:
        text = (resources.ROOT / "assets" / "client" / "install.sh").read_text()
    except OSError:
        return error(404, "not_found")
    text = text.replace("{{host}}", host, 1).replace("{{code}}", code, 1)
    # no-store: the script carries a live code.
    return Response(body=text.encode(), ctype="text/x-shellscript; charset=utf-8",
                    headers=[("Cache-Control", "no-store")])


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


def static_file(req: Request) -> Response:
    p = req.params
    return _file(req, "/".join(p[k] for k in ("dir", "sub", "name") if k in p))


ROUTES = [
    Route("GET", "/api/v1/hello", hello, auth=False, group="core"),
    Route("GET", "/", index, group="core"),
    Route("GET", "/login", login, auth=False, group="core"),
    Route("GET", "/i/{code}", invite_page, auth=False, group="core"),
    Route("GET", "/i/{code}/install.sh", install_script, auth=False, group="core"),
    Route("GET", "/static/{name}", static_file, auth=False, group="core"),
    Route("GET", "/static/{dir}/{name}", static_file, auth=False, group="core"),
    Route("GET", "/static/{dir}/{sub}/{name}", static_file, auth=False, group="core"),
    # The first is the clients' update and install.sh path.
    Route("GET", "/client/podstage.AppImage", client_package, auth=False, group="core"),
    Route("GET", f"/client/{clientpkg.DOWNLOAD_NAME}", client_package, auth=False, group="core"),
]
