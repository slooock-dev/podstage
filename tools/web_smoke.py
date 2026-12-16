"""Web UI smoke test: serves the real asset tree and route table on
127.0.0.1 with throwaway state, signs in with an invite and fetches every
page, every static file and every GET route without captures.

    python tools/web_smoke.py

Checks status 200 and the content type of each answer, and that every
relative module import and every ``/static/`` reference in a page names a
served file. Covers what pytest does not: a module that imports a file the
manifest lacks fails only in the browser, silently for the server.

Then tools/web_browser_smoke.py (phone width, ghost taps) under this
Python or ``PS_QT_PYTHON``, when that one has PyQt6 with QtWebEngine;
skipped with a note otherwise.
"""

import http.client
import os
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile
import threading

# Before the podstage imports: the config and data paths derive from the
# XDG variables at import time.
_STATE = tempfile.mkdtemp(prefix="podstage-web-smoke-")
for _var, _sub in (("XDG_CONFIG_HOME", "c"), ("XDG_DATA_HOME", "d"), ("XDG_RUNTIME_DIR", "r")):
    os.environ[_var] = os.path.join(_STATE, _sub)
    os.makedirs(os.environ[_var], mode=0o700)

from podstage.core import monitor
from podstage.web import auth, server

# GET routes that take a required ?sandbox= query: without a session they
# answer 404/422 by design and are not part of this check.
NEEDS_QUERY = {"/api/v1/session/connect", "/api/v1/session/pairings",
               "/api/v1/session/preview.png"}
# GET routes that answer a file, not JSON; 404 when the host has none.
FILES = {"/client/podstage.AppImage": "application/octet-stream",
         "/client/podstage-client.AppImage": "application/octet-stream",
         "/client": "application/octet-stream"}
# GET routes left out: the doctor and the setup plan start jobs that run
# podman probes.
SKIPPED = {"/api/v1/doctor", "/api/v1/setup/plan"}

_IMPORT = re.compile(r"""(?:\bimport|\bexport)\s[^;"']*?\bfrom\s*["']([^"']+)["']"""
                     r"""|\bimport\s*\(?\s*["']([^"']+)["']""")
_STATIC_REF = re.compile(r"""(?:src|href)=["']/static/([^"']+)["']""")


class _NotRunning:
    """Sampler stand-in: a stopped session, no podman call."""

    def get(self):
        return monitor.Snapshot(False)


def _get(port: int, path: str, token: str | None) -> tuple[int, str, bytes]:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    try:
        conn.request("GET", path, headers=headers)
        resp = conn.getresponse()
        return resp.status, resp.getheader("Content-Type", ""), resp.read()
    finally:
        conn.close()


def main() -> int:
    httpd = server.make_server("127.0.0.1", 0, server.App(sampler=_NotRunning()))
    port = httpd.server_address[1]
    threading.Thread(target=httpd.serve_forever, kwargs={"poll_interval": 0.05},
                     daemon=True).start()
    failures: list[str] = []

    def check(path: str, want_type: str, token: str | None) -> bytes:
        status, ctype, body = _get(port, path, token)
        if status != 200 or not ctype.startswith(want_type):
            failures.append(f"{path}: {status} {ctype}")
        return body

    try:
        token = auth.redeem(auth.create_invite()["code"], "laptop")
        manifest = httpd.app.static
        names = set(manifest.names())
        code = auth.create_invite()["code"]
        pages = {"/": "index.html", "/login": "login.html", f"/i/{code}": "invite.html"}
        for path, name in pages.items():
            text = check(path, "text/html", token).decode(errors="replace")
            for ref in _STATIC_REF.findall(text):
                if ref not in names:
                    failures.append(f"{name}: /static/{ref} is not served")
        for name in sorted(names):
            entry = manifest.get(name)
            assert entry is not None
            body = check(f"/static/{name}", entry.ctype, None)
            if name.endswith(".mjs"):
                for spec in (a or b for a, b in _IMPORT.findall(body.decode(errors="replace"))):
                    target = posixpath.normpath(posixpath.join(posixpath.dirname(name), spec))
                    if not spec.startswith(".") or target not in names:
                        failures.append(f"{name}: import {spec!r} is not a served module")
        check(f"/i/{code}/install.sh", "text/x-shellscript", None)
        routes = {r.pattern for r in httpd.app.routes if r.method == "GET" and "{" not in r.pattern}
        for missing in sorted((NEEDS_QUERY | set(FILES) | SKIPPED) - routes):
            failures.append(f"NEEDS_QUERY, FILES or SKIPPED names {missing}, "
                            "which is no GET route")
        for pattern in sorted(routes - NEEDS_QUERY - set(FILES) - SKIPPED - set(pages)):
            check(pattern, "application/json", token)
        for path, ctype in [*FILES.items(), (f"/i/{code}/client", "application/octet-stream")]:
            status, got, _ = _get(port, path, None)
            if not (status == 200 and got.startswith(ctype) or status == 404):
                failures.append(f"{path}: {status} {got}")
    finally:
        httpd.shutdown()
        httpd.server_close()
        shutil.rmtree(_STATE, ignore_errors=True)

    for line in failures:
        print(f"FAIL {line}")
    if failures:
        return 1
    print(f"{len(names)} files, {len(routes)} GET routes")
    print("web smoke: OK", flush=True)
    return browser_smoke()


def browser_smoke() -> int:
    """tools/web_browser_smoke.py in a fresh process (its own throwaway
    tree, Qt in offscreen mode); 0 with a note when no Python has QtWebEngine."""
    python = os.environ.get("PS_QT_PYTHON") or sys.executable
    probe = subprocess.run([python, "-c", "import PyQt6.QtWebEngineWidgets"],
                           capture_output=True, check=False)
    if probe.returncode != 0:
        print("web browser smoke: skipped, no PyQt6 with QtWebEngine "
              "(set PS_QT_PYTHON to a Python that has it)")
        return 0
    src = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "src")
    env = dict(os.environ, QT_QPA_PLATFORM="offscreen",
               PYTHONPATH=os.pathsep.join(filter(None, [src, os.environ.get("PYTHONPATH")])))
    script = os.path.join(os.path.dirname(os.path.abspath(__file__)), "web_browser_smoke.py")
    return subprocess.run([python, script], env=env, check=False).returncode


if __name__ == "__main__":
    sys.exit(main())
