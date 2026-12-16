"""The client package: lookup, checksum cache, release fetch, download route."""

import hashlib
import io
import os

import pytest

from podstage import __version__
from podstage.web import clientpkg

ASSET = clientpkg.asset_name(__version__)


def _write(path, data: bytes):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return path


def test_asset_name():
    assert clientpkg.asset_name("1.2.3") == "podstage-1.2.3-x86_64.AppImage"


def test_locate_order(tmp_path, monkeypatch):
    assert clientpkg.locate() is None
    fetched = _write(clientpkg.FETCH_DIR / ASSET, b"fetched")
    assert clientpkg.locate().path == fetched
    dist = _write(clientpkg.DIST_DIR / ASSET, b"dist")
    assert clientpkg.locate().path == dist
    running = _write(tmp_path / "run" / ASSET, b"running")
    monkeypatch.setenv("APPIMAGE", str(running))
    pkg = clientpkg.locate()
    assert pkg.path == running and pkg.version == __version__
    assert clientpkg.source(pkg) == "running AppImage"


def test_locate_skips_a_missing_appimage_path(tmp_path, monkeypatch):
    monkeypatch.setenv("APPIMAGE", str(tmp_path / "gone.AppImage"))
    assert clientpkg.locate() is None
    dist = _write(clientpkg.DIST_DIR / ASSET, b"dist")
    assert clientpkg.locate().path == dist


@pytest.mark.parametrize("name", ["Krita-5.2-x86_64.AppImage", "podstage.AppImage",
                                  clientpkg.asset_name("0.0.1")])
def test_locate_ignores_an_appimage_that_is_not_this_package(tmp_path, monkeypatch, name):
    """``$APPIMAGE`` inherited from another AppImage program: the open route
    must not serve it."""
    monkeypatch.setenv("APPIMAGE", str(_write(tmp_path / "apps" / name, b"foreign")))
    assert clientpkg.locate() is None
    dist = _write(clientpkg.DIST_DIR / ASSET, b"dist")
    assert clientpkg.locate().path == dist


def test_locate_ignores_other_versions():
    _write(clientpkg.FETCH_DIR / clientpkg.asset_name("0.0.1"), b"old")
    _write(clientpkg.DIST_DIR / clientpkg.asset_name("0.0.1"), b"old")
    assert clientpkg.locate() is None


def test_sha256_and_size_cached_while_mtime_and_size_hold(monkeypatch):
    data = os.urandom(200 * 1024)
    path = _write(clientpkg.DIST_DIR / ASSET, data)
    calls = []
    real = hashlib.sha256

    def counting(*a, **kw):
        calls.append(1)
        return real(*a, **kw)

    monkeypatch.setattr(clientpkg.hashlib, "sha256", counting)
    pkg = clientpkg.locate()
    assert pkg.sha256 == real(data).hexdigest() and pkg.size == len(data)
    assert clientpkg.locate() == pkg and clientpkg.locate() == pkg
    assert len(calls) == 1
    # Same size, new mtime: hashed again.
    new = os.urandom(len(data))
    path.write_bytes(new)
    st = path.stat()
    os.utime(path, ns=(st.st_atime_ns, st.st_mtime_ns + 1_000_000_000))
    assert clientpkg.locate().sha256 == real(new).hexdigest()
    assert len(calls) == 2


class FakeOpener:
    """Stands in for ``urllib.request.urlopen``: serves ``files`` by URL and
    records each URL; never reaches the network."""

    def __init__(self, files: dict[str, bytes]) -> None:
        self.files = files
        self.urls: list[str] = []

    def __call__(self, url, timeout=None):
        self.urls.append(url)
        return io.BytesIO(self.files[url])


def _release(data: bytes, checksum: str | None = None, version: str = __version__) -> FakeOpener:
    asset = clientpkg.asset_name(version)
    url = f"https://github.com/slooock-dev/podstage/releases/download/v{version}/{asset}"
    digest = checksum if checksum is not None else hashlib.sha256(data).hexdigest()
    return FakeOpener({url: data, url + ".sha256": (digest + "\n").encode()})


def test_fetch_stores_and_verifies():
    data = os.urandom(150 * 1024)
    opener = _release(data)
    pkg = clientpkg.fetch(opener=opener)
    assert all(u.startswith("https://github.com/slooock-dev/podstage/releases/download/")
               for u in opener.urls)
    assert pkg.path == clientpkg.FETCH_DIR / ASSET and pkg.path.read_bytes() == data
    assert pkg.sha256 == hashlib.sha256(data).hexdigest() and pkg.size == len(data)
    assert sorted(p.name for p in clientpkg.FETCH_DIR.iterdir()) == [ASSET, ASSET + ".sha256"]
    assert clientpkg.locate() == pkg


def test_fetch_replaces_an_older_fetched_version():
    _write(clientpkg.FETCH_DIR / clientpkg.asset_name("0.0.1"), b"old")
    _write(clientpkg.FETCH_DIR / (clientpkg.asset_name("0.0.1") + ".sha256"), b"x")
    clientpkg.fetch(opener=_release(b"new"))
    assert sorted(p.name for p in clientpkg.FETCH_DIR.iterdir()) == [ASSET, ASSET + ".sha256"]


@pytest.mark.parametrize("checksum", ["0" * 64, "not a checksum", ""])
def test_fetch_with_a_wrong_checksum_raises_and_keeps_nothing(checksum):
    with pytest.raises(RuntimeError):
        clientpkg.fetch(opener=_release(os.urandom(4096), checksum))
    assert not clientpkg.FETCH_DIR.exists() or not any(clientpkg.FETCH_DIR.iterdir())
    assert clientpkg.locate() is None


def test_fetch_cleans_up_after_a_broken_download():
    class Broken(io.BytesIO):
        def read(self, n=-1):
            raise OSError("connection reset")

    data = b"payload"
    opener = _release(data)
    url = next(u for u in opener.files if not u.endswith(".sha256"))
    real = opener.__call__

    def call(u, timeout=None):
        return Broken() if u == url else real(u, timeout)

    with pytest.raises(OSError):
        clientpkg.fetch(opener=call)
    assert not any(clientpkg.FETCH_DIR.iterdir())


def test_fetch_removes_temp_files_of_a_killed_fetch():
    stale = _write(clientpkg.FETCH_DIR / f".{ASSET}.abc123.part", b"half")
    stale_sum = _write(clientpkg.FETCH_DIR / f".{ASSET}.sha256.def456.part", b"x")
    other = _write(clientpkg.FETCH_DIR / ".unrelated.part", b"keep")
    clientpkg.fetch(opener=_release(b"new"))
    assert not stale.exists() and not stale_sum.exists() and other.exists()


def test_cli_fetch_client_reports_a_cut_download(capsys, monkeypatch):
    import http.client

    class Cut(io.BytesIO):
        def read(self, n=-1):
            raise http.client.IncompleteRead(b"part", 100)

    opener = _release(b"payload")
    url = next(u for u in opener.files if not u.endswith(".sha256"))
    real_open, real_fetch = opener.__call__, clientpkg.fetch
    monkeypatch.setattr(clientpkg, "fetch", lambda: real_fetch(
        opener=lambda u, timeout=None: Cut() if u == url else real_open(u, timeout)))
    from podstage import cli
    assert cli.main(["web", "fetch-client"]) == 1
    err = capsys.readouterr().err
    assert err.startswith("podstage web fetch-client: IncompleteRead") and "Traceback" not in err
    assert not any(clientpkg.FETCH_DIR.iterdir())


def test_cli_fetch_client(capsys, monkeypatch):
    from podstage import cli
    data = b"appimage"
    real = clientpkg.fetch
    monkeypatch.setattr(clientpkg, "fetch", lambda: real(opener=_release(data)))
    assert cli.main(["web", "fetch-client"]) == 0
    assert str(clientpkg.FETCH_DIR / ASSET) in capsys.readouterr().out
    monkeypatch.setattr(clientpkg, "fetch", lambda: real(opener=_release(data, "0" * 64)))
    assert cli.main(["web", "fetch-client"]) == 1
    assert "podstage web fetch-client:" in capsys.readouterr().err


# -- web -----------------------------------------------------------------------

def test_hello_names_the_package(srv):
    assert srv.call("GET", "/api/v1/hello")[2]["client"] is None
    data = os.urandom(70 * 1024)
    _write(clientpkg.DIST_DIR / ASSET, data)
    client = srv.call("GET", "/api/v1/hello")[2]["client"]
    assert client == {"version": __version__, "sha256": hashlib.sha256(data).hexdigest(),
                      "size": len(data)}


@pytest.mark.parametrize("path", ["/client/podstage.AppImage", "/client/podstage-client.AppImage"])
def test_download_route_streams_the_package_without_a_token(srv, path):
    """Both paths; the download is named so that AppRun starts the client."""
    data = os.urandom(200 * 1024 + 3)
    _write(clientpkg.DIST_DIR / ASSET, data)
    st, h, body = srv.call("GET", path)
    assert st == 200 and body == data
    assert h["Content-Length"] == str(len(data))
    assert h["Content-Type"] == "application/octet-stream"
    assert h["Content-Disposition"] == 'attachment; filename="podstage-client.AppImage"'


def test_download_route_serves_a_signed_in_browser(srv):
    """Manage → Devices links the route; the browser sends its cookie and
    the Host check still applies."""
    from podstage.web import auth
    tok = auth.redeem(auth.create_invite()["code"], "notebook")
    _write(clientpkg.DIST_DIR / ASSET, b"pkg")
    cookie = {"Cookie": f"{auth.COOKIE}={tok}"}
    assert srv.call("GET", "/client/podstage.AppImage", headers=cookie)[:3:2] == (200, b"pkg")
    st, _, body = srv.call("GET", "/client/podstage.AppImage", headers={**cookie, "Host": "192.0.2.77"})
    assert st == 421 and body["error"]["code"] == "wrong_host"


def test_download_route_and_hello_without_a_package(srv):
    from podstage.web import auth
    tok = auth.redeem(auth.create_invite()["code"], "notebook")
    cookie = {"Cookie": f"{auth.COOKIE}={tok}"}
    st, _, body = srv.call("GET", "/client/podstage.AppImage", headers=cookie)
    assert st == 404 and body["error"]["code"] == "no_client_package"
    assert srv.call("GET", "/api/v1/hello", headers=cookie)[2]["client"] is None


def test_download_route_404_without_a_package(srv):
    st, _, body = srv.call("GET", "/client/podstage.AppImage")
    assert st == 404 and body["error"]["code"] == "no_client_package"


def test_download_route_hands_the_file_to_the_server_unread():
    """The handler names the file; the server streams it in chunks, so a
    large AppImage never sits in memory whole."""
    from podstage.web import routes_core
    _write(clientpkg.DIST_DIR / ASSET, b"x" * 1024)
    resp = routes_core.client_package(None)
    assert resp.file == clientpkg.DIST_DIR / ASSET and resp.body == b""


def test_download_route_takes_no_path_from_the_request(srv):
    routes = [r for r in srv.app.routes if r.pattern.startswith("/client/")]
    assert [(r.method, r.pattern) for r in routes] == [("GET", "/client/podstage.AppImage"),
                                                           ("GET", "/client/podstage-client.AppImage")]
    _write(clientpkg.DIST_DIR / ASSET, b"pkg")
    assert srv.call("GET", "/client/podstage-0.0.1-x86_64.AppImage")[0] == 404
    assert srv.call("GET", "/client/../static/index.html")[0] == 404



@pytest.mark.parametrize("host,port,want", [
    ("192.168.1.50", 47800, "podstage-client_192.168.1.50_47800_ABC234.AppImage"),
    ("host.local", 8080, "podstage-client_host.local_8080_ABC234.AppImage"),
    # Anything the client's file-name parser would refuse: the plain name.
    ("[::1]", 47800, clientpkg.DOWNLOAD_NAME),
    ("::1", 47800, clientpkg.DOWNLOAD_NAME),
    ("my_host", 47800, clientpkg.DOWNLOAD_NAME),
    ("", 47800, clientpkg.DOWNLOAD_NAME),
    ("192.168.1.50", 0, clientpkg.DOWNLOAD_NAME),
    ("192.168.1.50", 65536, clientpkg.DOWNLOAD_NAME),
])
def test_invite_name(host, port, want):
    assert clientpkg.invite_name(host, port, "ABC234") == want


def test_invite_name_refuses_a_code_outside_the_alphabet():
    assert clientpkg.invite_name("192.168.1.50", 47800, "ABC23O") == clientpkg.DOWNLOAD_NAME
    assert clientpkg.invite_name("192.168.1.50", 47800, "abc234") == clientpkg.DOWNLOAD_NAME
