"""Web UI checks in a real browser (QtWebEngine) against the demo fixture
(tools/demo_fixture.py), run by tools/web_smoke.py when a PyQt6 with
QtWebEngine is at hand:

    QT_QPA_PLATFORM=offscreen PYTHONPATH=src <qt-python> tools/web_browser_smoke.py [--width 360]

Width: every page and dialog at a phone's 412x915 CSS px has no horizontal
scroll, neither of the page nor inside a dialog. An element that crosses
the edge is named; overflow-x hidden is allowed (ellipsis).

Access request: the login page asks without a code, shows the check
number, and once the host allows it lands signed in on the app, the token
in the HttpOnly cookie only.

Fix all: with two fixable checks the Setup page offers Fix all; the user
fix runs on the host (a recorder in place of the shell), the root one comes
back as its command to copy.

Ghost activation: with the desktop Steam open a Play tile opens the
question whose answer closes it. One tap on the tile, a double tap and a
held Enter must not send a start; a deliberate tap on the answer must. The
start request is answered in the page, it never reaches the server.

Runs in the throwaway tree and under the audit guard of
tools/screenshots.py (web service on 127.0.0.1:47801 only, no
subprocess); the input comes through the DevTools protocol on a loopback
port.
"""

import base64
import json
import os
import socket
import struct
import sys
import threading
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))

import screenshots as shots

# A Pixel 8 in portrait; --width narrows it (360 is the smallest phone kept).
WIDTH, HEIGHT = 412, 915

# Names the crossing elements; inputs scroll their own text.
MEASURE = r"""(() => {
  if (!document.getElementById("no-bars")) {
    const s = document.createElement("style"); s.id = "no-bars";
    s.textContent = "::-webkit-scrollbar { display: none; }"; document.head.append(s);
  }
  const vw = document.documentElement.clientWidth;
  const bad = [];
  if (document.documentElement.scrollWidth > vw) bad.push(`page scrollWidth ${document.documentElement.scrollWidth} > ${vw}`);
  const name = (n) => n.tagName.toLowerCase() + (n.id ? "#" + n.id : "")
    + (n.classList.length ? "." + [...n.classList].join(".") : "");
  const path = (e) => { const p = []; for (let n = e; n && n !== document.body && p.length < 4; n = n.parentElement) p.unshift(name(n)); return p.join(">"); };
  const clipOf = (e) => { for (let n = e.parentElement; n && n !== document.documentElement; n = n.parentElement) if (getComputedStyle(n).overflowX !== "visible") return n; return null; };
  const limitOf = (c) => { if (!c) return vw; const r = c.getBoundingClientRect(); return Math.min(vw, r.left + c.clientLeft + c.clientWidth); };
  for (const e of document.body.querySelectorAll("*")) {
    if (!e.getClientRects().length) continue;
    if (/(auto|scroll)/.test(getComputedStyle(e).overflowX) && e.scrollWidth > e.clientWidth + 1
        && !["INPUT", "TEXTAREA", "SELECT"].includes(e.tagName)) bad.push(`scrolls sideways: ${path(e)}`);
    const c = clipOf(e);
    if (c && /(hidden|clip)/.test(getComputedStyle(c).overflowX)) continue;
    const lim = limitOf(c);
    if (e.getBoundingClientRect().right > lim + 1) {
      const p = e.parentElement;
      if (p === c || p === document.body || p.getBoundingClientRect().right <= limitOf(clipOf(p)) + 1)
        bad.push(`crosses the edge: ${path(e)} ${JSON.stringify((e.textContent || "").trim().slice(0, 30))}`);
    }
  }
  return bad;
})()"""

# The invite page's arrangement after hello (assets/web/js/invite.mjs).
INVITE_LAYOUT = r"""(() => {
  const shown = (n) => Boolean(n) && !n.closest("[hidden]") && n.getClientRects().length > 0;
  const section = document.getElementById("deck-install");
  const fold = document.getElementById("browser-details");
  const form = document.getElementById("invite-form");
  return {
    client: shown(section),
    folded: shown(fold) && !fold.open,
    formInFold: fold.contains(form),
    clientFirst: Boolean(section.compareDocumentPosition(fold) & Node.DOCUMENT_POSITION_FOLLOWING),
    code: document.querySelector('[data-role="code"]').textContent,
  };
})()"""

# The fetch the page makes for a start answers here: nothing starts.
# Script errors of every page land in window.__errors.
SPY = r"""(() => {
  window.__starts = [];
  window.__errors = [];
  window.addEventListener("error", (e) => window.__errors.push(String(e.message)));
  window.addEventListener("unhandledrejection", (e) => window.__errors.push(String(e.reason)));
  const real = window.fetch;
  window.fetch = (url, init) => {
    if (init && init.method === "POST" && String(url).endsWith("/session/start")) {
      window.__starts.push(init.body);
      return Promise.resolve(new Response(JSON.stringify({ error: { code: "busy", detail: "smoke" } }),
        { status: 409, headers: { "Content-Type": "application/json" } }));
    }
    return real(url, init);
  };
})();"""

# Clicks the picker entry or dialog button with this text.
PICK = ("((text) => [...document.querySelectorAll('.m-dialog button')]"
        ".find((b) => b.textContent === text).click())")
GAMES = ("nav('games');",
         ("const pick = document.querySelector('.m-content select');"
          " pick.value = 'handheld'; pick.dispatchEvent(new Event('change'));"))
# (name, steps): JS run in turn on the signed-in page (nav(page) switches
# the Manage page); each step waits for the page to settle.
PAGES = [
    ("play tiles", ["localStorage.setItem('podstage.mode', 'play'); location.reload();",
                    # The fixture's sandboxes follow their client.
                    ("if (![...document.querySelectorAll('.tile-meta')]"
                     ".some((e) => e.textContent === 'Auto')) throw new Error('no Auto on a tile');")]),
    # The longest name a sandbox can have (sandboxes.NAME_MAX) wraps.
    ("play tiles, long name", [("document.querySelector('.tile .tile-name').textContent"
                                " = 'living-room-sandbox-for-guests-1';")]),
    ("play session", ["document.querySelector('[data-key=\"tile:handheld\"]').click();"]),
    ("play PIN pad", ["document.querySelector('[data-key=\"pair\"]').click();"]),
    ("play other session", ["location.reload();",
                            "document.querySelector('[data-key=\"tile:guest\"]').click();"]),
    ("play new sandbox", ["location.reload();",
                          "document.querySelector('[data-key=\"tile:+\"]').click();"]),
    ("manage session", ["localStorage.setItem('podstage.mode', 'manage'); location.reload();",
                        # The fixture's NVIDIA GPU holds one NVENC session.
                        ("const n = document.querySelector('[data-role=\"nvenc-sessions\"]');"
                         " if (!n || n.closest('[hidden]') || n.textContent !== '1 session(s)')"
                         " throw new Error('NVENC row: ' + (n && n.textContent));")]),
    ("manage pair", ["document.querySelectorAll('.m-content button')[2].click();"]),
    ("manage sandboxes", ["location.reload();", "nav('sandboxes');"]),
    ("sandbox new", ["document.querySelector('.m-content button').click();"]),
    ("sandbox edit", ["location.reload();", "nav('sandboxes');",
                      "document.querySelector('.m-content .m-card button').click();"]),
    ("sandbox delete", ["location.reload();", "nav('sandboxes');",
                        ("[...document.querySelector('.m-content .m-card')"
                         ".querySelectorAll('button')].pop().click();"),
                        "document.querySelector('[value=data]').click();"]),
    ("manage games", ["location.reload();", *GAMES]),
    ("games take over", ["document.querySelectorAll('.m-content .m-row button')[1].click();"]),
    ("games add", ["location.reload();", *GAMES,
                   "document.querySelectorAll('.m-content .m-row button')[2].click();"]),
    ("games scan", ["location.reload();", *GAMES,
                    "document.querySelectorAll('.m-content .m-row button')[3].click();"]),
    ("games editor, saves", ["location.reload();", *GAMES,
                             "document.querySelectorAll('.m-tile')[2].click();"]),
    ("games editor, shared prefix", ["location.reload();", *GAMES,
                                     "document.querySelectorAll('.m-tile')[3].click();"]),
    ("games own copy", ["document.querySelector('.m-own-row button:nth-of-type(2)').click();"]),
    # Sample Quest has no own copies yet; its umu prefix is shared live.
    ("games own add", ["location.reload();", *GAMES,
                       "document.querySelectorAll('.m-tile')[2].click();",
                       "document.querySelector('[data-key=\"own-add\"]').click();",
                       f"{PICK}('Up');", f"{PICK}('prefixes/');", f"{PICK}('sample-quest/');",
                       f"{PICK}('user.reg');",
                       ("if (![...document.querySelectorAll('.m-own-row')]"
                        ".some((r) => r.textContent.includes('user.reg')))"
                        " throw new Error('no own copy row after Add file');")]),
    ("manage setup", ["location.reload();", "nav('setup');"]),
    ("manage logs", ["nav('logs');"]),
    ("manage devices", ["nav('devices');"]),
    ("add device", ["document.querySelector('.m-content button').click();"]),
]
NAV = "var nav = (p) => document.querySelector(`.m-nav [data-page=\"${p}\"]`).click();"


class Guard(shots.Guard):
    """The screenshot guard plus the DevTools port."""

    def __init__(self, root: Path, private: list[str], devtools: int) -> None:
        super().__init__(root, private)
        self.devtools = devtools

    def __call__(self, event: str, args: tuple) -> None:
        if event == "socket.connect" and args[1] == ("127.0.0.1", self.devtools):
            return
        super().__call__(event, args)


def _http_complete(data: bytes) -> bool:
    head, sep, body = data.partition(b"\r\n\r\n")
    if not sep:
        return False
    for line in head.split(b"\r\n")[1:]:
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            return len(body) >= int(value)
    return False


class DevTools:
    """A DevTools protocol client for the page, over a plain WebSocket.
    Never blocks: Chromium answers on this thread's Qt event loop, so every
    read pumps it."""

    def __init__(self, port: int) -> None:
        self.port = port
        self.buf = b""
        self.next_id = 0
        with self._connect() as sock:
            sock.sendall(f"GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                         "Connection: close\r\n\r\n".encode())
            reply = self._read(sock, _http_complete)
        pages = json.loads(reply.split(b"\r\n\r\n", 1)[1])
        url = next(p["webSocketDebuggerUrl"] for p in pages if p["type"] == "page")
        path = url.split(f":{port}", 1)[1]
        self.sock = self._connect()
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall((f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                           "Upgrade: websocket\r\nConnection: Upgrade\r\n"
                           f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        head = self._read(self.sock, lambda b: b"\r\n\r\n" in b)
        head, self.buf = head.split(b"\r\n\r\n", 1)
        if b" 101 " not in head.split(b"\r\n", 1)[0]:
            raise RuntimeError(f"DevTools refused the WebSocket: {head[:80]!r}")

    def _connect(self) -> socket.socket:
        # The kernel completes a loopback connect; only reads wait on Qt.
        sock = socket.create_connection(("127.0.0.1", self.port), timeout=5)
        sock.setblocking(False)
        return sock

    @staticmethod
    def _read(sock: socket.socket, enough) -> bytes:
        """Bytes until ``enough(data)`` or the peer closes; 10 s at most."""
        data = b""
        for _ in range(500):
            try:
                chunk = sock.recv(65536)
            except BlockingIOError:
                chunk = None
            if chunk == b"":
                return data
            if chunk:
                data += chunk
                if enough(data):
                    return data
            shots.wait(20)
        raise TimeoutError("DevTools did not answer")

    def _frame(self) -> bytes | None:
        if len(self.buf) < 2:
            return None
        n, pos = self.buf[1] & 0x7F, 2
        if n == 126:
            if len(self.buf) < 4:
                return None
            (n,), pos = struct.unpack(">H", self.buf[2:4]), 4
        elif n == 127:
            if len(self.buf) < 10:
                return None
            (n,), pos = struct.unpack(">Q", self.buf[2:10]), 10
        if len(self.buf) < pos + n:
            return None
        data, self.buf = self.buf[pos:pos + n], self.buf[pos + n:]
        return data

    def call(self, method: str, **params) -> dict:
        self.next_id += 1
        msg = json.dumps({"id": self.next_id, "method": method, "params": params}).encode()
        mask = os.urandom(4)
        n = len(msg)
        head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else
                                bytes([0x80 | 126]) + struct.pack(">H", n))
        self.sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(msg)))
        for _ in range(500):
            try:
                self.buf += self.sock.recv(65536)
            except BlockingIOError:
                pass
            while (data := self._frame()) is not None:
                reply = json.loads(data)
                if reply.get("id") == self.next_id:
                    return reply
            shots.wait(20)
        raise TimeoutError(method)

    def tap(self, x: float, y: float) -> None:
        self.call("Input.dispatchTouchEvent", type="touchStart", touchPoints=[{"x": x, "y": y}])
        shots.wait(60)
        self.call("Input.dispatchTouchEvent", type="touchEnd", touchPoints=[])

    def enter(self, repeat: bool) -> None:
        self.call("Input.dispatchKeyEvent", type="keyDown", key="Enter", code="Enter",
                  windowsVirtualKeyCode=13, text="\r", autoRepeat=repeat)


def run(root: Path, home: Path, width: int) -> list[str]:
    import demo_fixture as fx
    from PyQt6.QtCore import QUrl
    from PyQt6.QtWebEngineCore import QWebEngineScript
    from PyQt6.QtWebEngineWidgets import QWebEngineView
    from PyQt6.QtWidgets import QApplication

    from podstage.core import monitor, runtime
    from podstage.core.session import Session
    from podstage.web import auth, server

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        devtools = s.getsockname()[1]
    os.environ["QTWEBENGINE_REMOTE_DEBUGGING"] = f"127.0.0.1:{devtools}"
    app = QApplication(sys.argv[:1])
    fx.freeze()
    fx.build(home)
    # A file in Sample Quest's prefix for "games own add".
    (home / "Games/prefixes/sample-quest/user.reg").write_text("REGEDIT4\n")
    stray = shots.refuse_real_paths(root)
    if stray:
        return ["paths outside the throwaway tree: " + ", ".join(stray)]
    fx.install([])
    guard = Guard(root, shots.private_names(socket.gethostname()), devtools)
    sys.addaudithook(guard)

    stopped = []

    class Sampler:
        def get(self):
            return monitor.Snapshot(False) if stopped else fx.snapshot()

    httpd = server.make_server("127.0.0.1", shots.PORT, server.App(sampler=Sampler()))
    threading.Thread(target=httpd.serve_forever, kwargs={"poll_interval": 0.05},
                     daemon=True).start()
    view = QWebEngineView()
    view.page().profile().setHttpAcceptLanguage("en")
    spy = QWebEngineScript()
    spy.setName("start-spy")
    spy.setInjectionPoint(QWebEngineScript.InjectionPoint.DocumentCreation)
    spy.setWorldId(QWebEngineScript.ScriptWorldId.MainWorld)
    spy.setSourceCode(SPY)
    view.page().scripts().insert(spy)
    view.resize(width, HEIGHT)
    view.show()
    base = f"http://127.0.0.1:{shots.PORT}"
    failures: list[str] = []

    def load(path: str) -> None:
        done: list = []
        view.loadFinished.connect(lambda ok: done.append(ok))
        view.load(QUrl(base + path))
        for _ in range(100):
            if done:
                break
            shots.wait(100)
        view.loadFinished.disconnect()
        shots.wait(1500)

    def js(code: str, ms: int = 0) -> object:
        result: list = []
        view.page().runJavaScript(code, lambda value: result.append(value))
        for _ in range(100):
            if result:
                break
            shots.wait(50)
        shots.wait(ms)
        return result[0] if result else None

    try:
        load("/login")
        failures += [f"login: {b}" for b in js(MEASURE) or []]
        failures += request_flow(js, auth)
        code = auth.create_invite()["code"]
        load(f"/i/{code}")
        failures += [f"invite: {b}" for b in js(MEASURE) or []]
        # QtWebEngine names Linux and the fixture serves a package: the
        # client comes first, the browser sign-in is folded below it.
        layout = js(INVITE_LAYOUT)
        want = {"client": True, "folded": True, "formInFold": True, "clientFirst": True,
                "code": code}
        if layout != want:
            failures.append(f"invite: layout {layout}, want {want}")
        js("document.getElementById('browser-details').open = true;", 300)
        failures += [f"invite opened: {b}" for b in js(MEASURE) or []]
        js("document.querySelector('[name=device]').value = 'phone';"
           "document.querySelector('#invite-form button[type=submit]').click();", 2500)
        for name, steps in PAGES:
            for step in steps:
                err = js(f"(() => {{ try {{ {NAV} {step} return null; }}"
                         " catch (e) { return String(e); } })()",
                         2500 if "reload" in step or "setup" in step else 1200)
                if err:
                    failures.append(f"{name}: step failed: {err}")
            failures += [f"{name}: {b}" for b in js(MEASURE) or []]
        failures += fix_all_flow(js)

        # The desktop Steam is open, no session runs: a tile opens the
        # question whose answer closes the desktop Steam.
        stopped.append(True)
        runtime.STATE_FILE.unlink()
        runtime._container_running = lambda *a, **k: False
        Session._host_steam_running = lambda self: True
        Session.desktop_steam_conflict = lambda self, close=False: False
        cdp = DevTools(devtools)
        cdp.call("Emulation.setTouchEmulationEnabled", enabled=True, maxTouchPoints=5)
        tile = "[data-key=\"tile:living-room\"]"
        answer = "[data-key=\"confirm_start\"]"

        def centre(sel: str) -> tuple[float, float]:
            r = js(f"(() => {{ const r = document.querySelector('{sel}').getBoundingClientRect();"
                   " return [r.left + r.width / 2, r.top + r.height / 2, r.bottom]; })()")
            return r[0], r[1] if sel != tile else r[2] - 12

        def fresh() -> None:
            js("localStorage.setItem('podstage.mode', 'play'); location.reload();", 2500)

        def starts() -> list:
            return js("window.__starts") or []

        fresh()
        cdp.tap(*centre(tile))
        shots.wait(1500)
        if starts():
            failures.append("one tap on a tile sent a start")
        if not js(f"Boolean(document.querySelector('{answer}'))"):
            failures.append("one tap on a tile did not show the desktop Steam question")
        elif js("document.activeElement.dataset.key") != "cancel":
            failures.append("the desktop Steam question does not start on Cancel")
        fresh()
        x, y = centre(tile)
        cdp.tap(x, y)
        shots.wait(120)
        cdp.tap(x, y)
        shots.wait(1500)
        if starts():
            failures.append("a double tap on a tile sent a start")
        fresh()
        js(f"document.querySelector('{tile}').focus();")
        cdp.enter(False)
        shots.wait(700)
        for _ in range(3):
            cdp.enter(True)
            shots.wait(40)
        shots.wait(1500)
        if starts():
            failures.append("a held Enter on a tile sent a start")
        fresh()
        cdp.tap(*centre(tile))
        shots.wait(1200)
        cdp.tap(*centre(answer))
        shots.wait(1500)
        if len(starts()) != 1:
            failures.append("a deliberate tap on the answer sent no start")
    finally:
        httpd.shutdown()
        httpd.server_close()
        view.close()
        app.processEvents()
    if guard.violations:
        print("web browser smoke: refused host access (fixture gap, pages show an error): "
              + "; ".join(sorted(set(guard.violations))))
    return failures


# The login page's access request section (assets/web/js/login.mjs).
REQUEST_STATE = r"""(() => {
  const s = document.getElementById("request-access");
  const q = (r) => s.querySelector(`[data-role="${r}"]`);
  return {
    shown: !s.hidden, ask: !q("request").hidden, cancel: !q("cancel").hidden,
    check: q("check").hidden ? "" : q("check").textContent,
    error: q("request-error").textContent, path: location.pathname,
    live: ["waiting", "check"].every((r) => Boolean(q(r).closest('[role="status"]'))),
    errors: window.__errors || [],
  };
})()"""


def request_flow(js, auth) -> list[str]:
    """On /login: ask, cancel, ask again, the host allows, the page lands
    on / signed in. No script error on the way."""
    fails: list[str] = []
    # Cancel removes a request; the same address may ask again only after
    # REQUEST_INTERVAL, which this throwaway process does not wait out.
    auth.REQUEST_INTERVAL = 0
    got = js(REQUEST_STATE)
    if not (got and got["shown"] and got["ask"] and not got["cancel"]):
        return [f"login request: section not offered: {got}"]
    if not got["live"]:
        fails.append("login request: the waiting line and the check number are no live region")
    js("document.querySelector('[name=device]').value = 'steamdeck';"
       "document.querySelector('[data-role=request]').click();", 800)
    got = js(REQUEST_STATE)
    fails += [f"login request: {b}" for b in js(MEASURE) or []]
    pending = auth.pending_requests()
    if len(pending) != 1 or got["check"] != f"Compare on the host: {pending[0]['check']}" \
            or not got["cancel"] or got["ask"]:
        fails.append(f"login request: asking shows {got}, host has {pending}")
    js("document.querySelector('[data-role=cancel]').click();", 800)
    got = js(REQUEST_STATE)
    if auth.pending_requests() or not got["ask"] or got["cancel"] or got["check"]:
        fails.append(f"login request: cancel left {got}, host has {auth.pending_requests()}")
    js("document.querySelector('[data-role=request]').click();", 800)
    pending = auth.pending_requests()
    if len(pending) != 1:
        return fails + [f"login request: second ask filed {pending}, page {js(REQUEST_STATE)}"]
    errors = js("window.__errors") or []
    if errors:
        fails.append(f"login request: script errors {errors}")
    auth.allow_request(pending[0]["id"])
    shots.wait(3500)
    got = js("({path: location.pathname, errors: window.__errors})")
    if not got or got["path"] != "/" or got["errors"]:
        fails.append(f"login request: allowed, page shows {got}")
    if not any(d["name"] == "steamdeck" for d in auth.devices()):
        fails.append(f"login request: no device 'steamdeck' after the allow: {auth.devices()}")
    return fails


# The Setup page's checks card (assets/web/js/manage/setup.mjs).
FIX_ALL_STATE = r"""(() => {
  const b = document.querySelector('[data-key="fix-all"]');
  const box = document.querySelector(".m-commands-panel textarea");
  return {
    shown: Boolean(b) && !b.hidden, enabled: Boolean(b) && !b.disabled,
    commands: box ? box.value : "",
    status: document.querySelector(".m-content > p[role=status]").textContent,
    errors: window.__errors || [],
  };
})()"""


def fix_all_flow(js) -> list[str]:
    """Setup with a user and a root fix: Fix all runs the user fix, shows
    the root command and the count. Nothing runs as root."""
    import demo_fixture as fx

    from podstage.core import doctor
    from podstage.core.actions import setup

    root_fix = "sudo modprobe ntsync"
    rows = [*fx.doctor_results(),
            doctor.CheckResult("web linger", doctor.Status.WARN, "off",
                               fix="loginctl enable-linger", group=doctor.GROUP_WEB),
            doctor.CheckResult("ntsync", doctor.Status.WARN, "not loaded", fix=root_fix,
                               group=doctor.GROUP_HOST)]
    ran: list[str] = []
    real_run_all, real_shell = doctor.run_all, setup._shell
    doctor.run_all = lambda: list(rows)
    setup._shell = lambda line: ran.append(line) or (0, "")
    fails: list[str] = []
    try:
        js("location.reload();", 2500)
        js("document.querySelector('.m-nav [data-page=\"setup\"]').click();", 4000)
        got = js(FIX_ALL_STATE)
        if not (got and got["shown"] and got["enabled"]):
            return [f"fix all: not offered: {got}"]
        js("document.querySelector('[data-key=\"fix-all\"]').click();", 4000)
        got = js(FIX_ALL_STATE)
        if ran != ["loginctl enable-linger"]:
            fails.append(f"fix all: ran {ran}")
        if not got or got["commands"] != root_fix or got["status"] != "Fixed 1." \
                or got["errors"]:
            fails.append(f"fix all: page shows {got}")
        fails += [f"fix all: {b}" for b in js(MEASURE) or []]
    finally:
        doctor.run_all, setup._shell = real_run_all, real_shell
    return fails


def main() -> int:
    width = int(sys.argv[sys.argv.index("--width") + 1]) if "--width" in sys.argv else WIDTH
    root, home = shots.throwaway_env()
    try:
        failures = run(root, home, width)
    finally:
        import shutil
        shutil.rmtree(root, ignore_errors=True)
    for line in failures:
        print(f"FAIL {line}")
    if failures:
        return 1
    print(f"web browser smoke: OK ({len(PAGES) + 2} pages at {width}x{HEIGHT}, ghost taps)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
