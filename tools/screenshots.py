"""Documentation screenshots of the desktop app, the web UI and the Deck
client, from the demo fixture (tools/demo_fixture.py).

    QT_QPA_PLATFORM=offscreen PYTHONPATH=src <qt-python> tools/screenshots.py
    ... tools/screenshots.py --only web        # one surface: app, web, deck
    ... tools/screenshots.py --out DIR         # elsewhere than docs/images
    python tools/screenshots.py --check        # surfaces changed since the last run

Needs PyQt6 with QtWebEngine. Writes PNGs without metadata plus
``manifest.json`` (per surface a hash over its sources) to docs/images and
a contact sheet of every image to the temp dir, for the look before a
commit.

Privacy by construction: HOME and every XDG directory point at a temp
tree before podstage is imported, and the run refuses to start when a
podstage path still lies outside it. Host probes are fixture answers; an
audit hook refuses subprocesses, connections other than the web service on
127.0.0.1:47801 and reads of the real home (except ``--out``), /proc of
other processes and /sys, and the run then writes nothing. Before writing, every text the
pages show is checked against the real user name, host name and home.
"""

import argparse
import hashlib
import json
import os
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
OUT = REPO / "docs/images"
PORT = 47801
COMMON = ("src/podstage/ui/translations", "src/podstage/ui/theme.py",
          "src/podstage/ui/tokens.py", "tools/demo_fixture.py", "tools/screenshots.py")
SOURCES = {
    "app": ("src/podstage/ui",),
    "web": ("assets/web",),
    "deck": ("src/podstage/client/ui",),
    "composite": ("src/podstage/ui", "src/podstage/client/ui", "assets/podstage.svg"),
}
IMAGES = {
    "app-session.png": "app", "app-sandboxes.png": "app", "app-games.png": "app",
    "app-game-editor.png": "app", "app-takeover.png": "app",
    "app-save-conflict.png": "app", "app-setup.png": "app", "app-setup-fix.png": "app",
    "app-devices.png": "app",
    "web-login.png": "web", "web-invite.png": "web", "web-play-tiles.png": "web",
    "web-play-session.png": "web", "web-play-phone.png": "web",
    "web-manage-session.png": "web", "web-manage-games.png": "web",
    "web-manage-setup.png": "web", "web-manage-devices.png": "web",
    "deck-assistant.png": "deck", "deck-tiles.png": "deck", "deck-session.png": "deck",
    "deck-unreachable.png": "deck", "deck-update.png": "deck",
    "hero.png": "composite", "social-preview.png": "composite",
}
BORDER = "#5b6270"


# -- manifest ------------------------------------------------------------------

def source_hash(surface: str) -> str:
    """sha256 over the file names and bytes of a surface's sources plus the
    common ones (fixture, this script, translations, theme)."""
    h = hashlib.sha256()
    for rel in (*SOURCES[surface], *COMMON):
        p = REPO / rel
        files = sorted(f for f in p.rglob("*") if f.is_file()) if p.is_dir() else [p]
        for f in files:
            if "__pycache__" in f.parts:
                continue
            h.update(str(f.relative_to(REPO)).encode() + b"\0")
            h.update(f.read_bytes())
    return h.hexdigest()


def check(out: Path) -> int:
    """Print the surfaces whose sources changed since the manifest was
    written; 1 when any did."""
    try:
        manifest = json.loads((out / "manifest.json").read_text())
    except (OSError, ValueError) as exc:
        print(f"screenshots: no readable manifest ({exc})")
        return 1
    stale = [s for s in SOURCES if manifest.get("surfaces", {}).get(s) != source_hash(s)]
    for s in stale:
        print(f"screenshots: {s} changed since the images were made")
    if not stale:
        print("screenshots: current")
    return 1 if stale else 0


def png_without_metadata(data: bytes) -> bytes:
    """``data`` with every text and time chunk dropped."""
    import struct

    out, pos = [data[:8]], 8
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        end = pos + 12 + length
        if kind not in (b"tEXt", b"iTXt", b"zTXt", b"tIME", b"eXIf"):
            out.append(data[pos:end])
        pos = end
    return b"".join(out)


# -- throwaway environment and guard --------------------------------------------

def private_names(real_host: str) -> list[str]:
    """What no image may show: the user name, the host name and the home,
    read before anything is replaced. Handed into the namespace through
    ``PS_SHOTS_PRIVATE``."""
    import getpass

    if os.environ.get("PS_SHOTS_PRIVATE"):
        return os.environ["PS_SHOTS_PRIVATE"].split("\n")
    home = os.path.expanduser("~")
    names = {getpass.getuser(), real_host, real_host.partition(".")[0], home,
             os.path.realpath(home)}
    return sorted(n for n in names if n and len(n) > 2)


def namespace_argv(argv: list[str], private: list[str]) -> tuple[list[str], dict[str, str]]:
    """``unshare`` command and env that rerun this script in a user and
    mount namespace whose home directory parent is an empty tmpfs: the real
    home does not exist there. The Python install and this checkout are
    bound back (the checkout at ``<parent>/podstage`` when it lies in the
    hidden folder); the sandbox user's home is ``<parent>/user``."""
    import shlex

    real_home = os.path.realpath(os.path.expanduser("~"))
    hidden = os.path.dirname(real_home)
    repo = os.path.realpath(REPO)

    def under(p: str, root: str) -> bool:
        return p == root or p.startswith(root + "/")

    # The interpreter keeps its paths (its prefix is compiled in); outside
    # the real home the whole top folder goes back, inside only the prefix.
    same: set[str] = set()
    for p in (sys.prefix, sys.base_prefix, os.path.dirname(sys.executable),
              os.path.dirname(os.path.realpath(sys.executable))):
        rp = os.path.realpath(p)
        if under(rp, hidden):
            same.add(rp if under(rp, real_home)
                     else os.path.join(hidden, os.path.relpath(rp, hidden).split("/")[0]))
    same = {k for k in same if not any(k != o and under(k, o) for o in same)}
    # Other import paths in the real home (the user site) come back under a
    # neutral name, so no module path carries the user name.
    moved = [rp for rp in dict.fromkeys(os.path.realpath(p or ".") for p in sys.path)
             if under(rp, real_home) and not under(rp, repo) and os.path.isdir(rp)
             and not any(under(rp, k) for k in same)]
    repo_in = f"{hidden}/podstage" if under(repo, hidden) else repo
    binds = [(src, src) for src in sorted(same)]
    binds += [(src, f"{hidden}/.site/{i}") for i, src in enumerate(moved)]
    if repo_in != repo:
        binds.append((repo, repo_in))
    lines = ["set -eu", 'stash=$(mktemp -d)']
    for i, (src, _) in enumerate(binds):
        lines += [f'mkdir "$stash/{i}"', f'mount --bind {shlex.quote(src)} "$stash/{i}"']
    lines.append(f"mount -t tmpfs -o mode=0755 tmpfs {shlex.quote(hidden)}")
    for i, (_, dst) in enumerate(binds):
        lines += [f"mkdir -p {shlex.quote(dst)}", f'mount --bind "$stash/{i}" {shlex.quote(dst)}']
    # The checkout's real sandboxes stay out of sight, and a network
    # namespace with only loopback keeps every process, Chromium included,
    # off the network.
    homes = f"{repo_in}/homes"
    lines += [f"if [ -d {shlex.quote(homes)} ]; then mount -t tmpfs tmpfs {shlex.quote(homes)}; fi",
              "ip link set lo up",
              f"mkdir -p {shlex.quote(hidden)}/user", f"cd {shlex.quote(repo_in)}",
              'exec "$@"']
    script = "\n".join(lines)
    child = [sys.executable, f"{repo_in}/tools/screenshots.py", *argv]
    env = dict(os.environ, PS_SHOTS_NS=hidden, PS_SHOTS_PRIVATE="\n".join(private),
               USER="user", LOGNAME="user",
               PYTHONPATH=":".join([f"{repo_in}/src",
                                    *(f"{hidden}/.site/{i}" for i in range(len(moved)))]),
               PYTHONNOUSERSITE="1")
    return ["unshare", "--user", "--map-root-user", "--mount", "--net", "--propagation", "private",
            "sh", "-c", script, "sh", *child], env


class Guard:
    """Audit hook: refuses what would reach the real machine and records it.
    ``out``, the explicit output directory, stays open even under the real
    home (CI's runner temp lies there)."""

    def __init__(self, root: Path, private: list[str], out: Path | None = None) -> None:
        self.violations: list[str] = []
        self.private = [p for p in private if p.startswith("/")]
        self.allowed = sorted({str(root), os.path.realpath(root), str(REPO),
                               os.path.realpath(REPO), sys.prefix, sys.base_prefix,
                               os.path.realpath(sys.prefix),
                               *((os.path.abspath(out), os.path.realpath(out)) if out else ())})
        # All of /run/user: in the namespace getuid() is 0, not the real uid.
        self.runtime = "/run/user"
        # Real sandboxes of a checkout (Steam credentials), even though the
        # checkout itself is readable.
        self.homes = sorted({str(REPO / "homes"), os.path.realpath(REPO / "homes")})
        self.own_proc = [f"/proc/{os.getpid()}", "/proc/self", "/proc/thread-self"]

    def _inside(self, path: str, roots: list[str]) -> bool:
        return any(path == r or path.startswith(r.rstrip("/") + "/") for r in roots)

    def path_blocked(self, raw: object) -> bool:
        if isinstance(raw, int) or raw is None:
            return False
        try:
            p = os.path.abspath(os.fsdecode(raw))       # type: ignore[arg-type]
        except TypeError:
            return False
        if self._inside(p, self.homes):
            return True
        if self._inside(p, self.allowed):
            return False
        if self._inside(p, self.private) or self._inside(p, [self.runtime, "/sys"]):
            return True
        return p.startswith("/proc/") and not self._inside(p, self.own_proc)

    def __call__(self, event: str, args: tuple) -> None:
        if event in ("open", "os.listdir", "os.scandir") and args and self.path_blocked(args[0]):
            self._refuse(f"{event} {args[0]}")
        elif event in ("subprocess.Popen", "os.system", "os.exec", "os.posix_spawn",
                       "os.spawn", "os.fork", "os.forkpty"):
            self._refuse(f"{event} {args[:2]}")
        elif event == "socket.connect":
            addr = args[1]
            if not (isinstance(addr, tuple) and addr[:2] == ("127.0.0.1", PORT)):
                self._refuse(f"connect {addr}")
        elif event == "socket.getaddrinfo" and args[0] not in ("127.0.0.1", "localhost", b"127.0.0.1"):
            self._refuse(f"getaddrinfo {args[0]}")

    def _refuse(self, what: str) -> None:
        self.violations.append(what)
        raise PermissionError(f"screenshots: refused {what}")


def throwaway_env() -> tuple[Path, Path]:
    """Point HOME and the XDG directories at a fresh tree: ``(root, home)``.
    In the namespace the root is the tmpfs and the home ``<root>/user``,
    else a temp dir with the home at ``<root>/home/user``."""
    ns = os.environ.get("PS_SHOTS_NS")
    if ns:
        root = Path(ns)
        home = root / "user"
        if os.path.realpath("/home/user") == str(home):
            home = Path("/home/user")
    else:
        root = Path(tempfile.mkdtemp(prefix="podstage-shots-"))
        home = root / "home/user"
    for var, sub in (("XDG_CONFIG_HOME", ".config"), ("XDG_DATA_HOME", ".local/share"),
                     ("XDG_CACHE_HOME", ".cache"), ("XDG_STATE_HOME", ".local/state")):
        (home / sub).mkdir(parents=True, exist_ok=True)
        os.environ[var] = str(home / sub)
    runtime = root / ".run"
    runtime.mkdir(mode=0o700)
    os.environ.update(HOME=str(home), XDG_RUNTIME_DIR=str(runtime), PS_LANG="en",
                      LANG="en_US.UTF-8", LANGUAGE="en", LC_ALL="en_US.UTF-8", TZ="UTC",
                      QT_SCALE_FACTOR="1", QT_QPA_PLATFORM="offscreen",
                      QTWEBENGINE_CHROMIUM_FLAGS="--disable-gpu --no-sandbox "
                                                 "--disable-features=Translate")
    for var in ("DISPLAY", "WAYLAND_DISPLAY", "APPIMAGE", "PS_GPU_VENDOR",
                "DBUS_SESSION_BUS_ADDRESS"):
        os.environ.pop(var, None)
    import time
    time.tzset()
    return root, home


def refuse_real_paths(root: Path, homes: bool = True) -> list[str]:
    """The podstage paths that do not lie in the throwaway tree. ``homes``
    False leaves out the sandbox root, which the fixture sets."""
    from podstage import config
    from podstage.client import state
    from podstage.core import runtime
    from podstage.web import auth, clientpkg, service

    paths = {"CONFIG_FILE": config.CONFIG_FILE, "DATA_DIR": config.DATA_DIR,
             "RUNTIME_SHARE_DIR": config.RUNTIME_SHARE_DIR,
             "SESSIONS_HOME_ROOT": config.SESSIONS_HOME_ROOT,
             "STATE_FILE": runtime.STATE_FILE, "WEB_DIR": auth.WEB_DIR,
             "UNIT_FILE": service.UNIT_FILE, "FETCH_DIR": clientpkg.FETCH_DIR,
             "client CONFIG_DIR": state.CONFIG_DIR, "client DATA_DIR": state.DATA_DIR}
    if not homes:
        del paths["SESSIONS_HOME_ROOT"]
    real = os.path.realpath(root)
    return [f"{k}={v}" for k, v in paths.items()
            if not os.path.realpath(v).startswith(real + "/")]


# -- capture helpers -------------------------------------------------------------

def wait(ms: int) -> None:
    from PyQt6.QtCore import QEventLoop, QTimer

    loop = QEventLoop()
    QTimer.singleShot(ms, loop.quit)
    loop.exec()


def widget_texts(w) -> list[str]:
    from PyQt6.QtWidgets import (
        QAbstractButton,
        QComboBox,
        QLabel,
        QLineEdit,
        QListWidget,
        QPlainTextEdit,
        QTableWidget,
        QTextEdit,
        QWidget,
    )

    out = [w.windowTitle()]
    for c in [w, *w.findChildren(QWidget)]:
        if isinstance(c, QLabel | QAbstractButton | QLineEdit):
            out.append(c.text())
        elif isinstance(c, QPlainTextEdit | QTextEdit):
            out.append(c.toPlainText())
        elif isinstance(c, QComboBox):
            out += [c.itemText(i) for i in range(c.count())]
        elif isinstance(c, QListWidget):
            out += [c.item(i).text() for i in range(c.count())]
        elif isinstance(c, QTableWidget):
            out += [c.item(r, k).text() for r in range(c.rowCount())
                    for k in range(c.columnCount()) if c.item(r, k) is not None]
        out.append(c.toolTip())
    return out


class Shots:
    def __init__(self) -> None:
        self.images: dict = {}
        self.texts: list[str] = []

    def widget(self, name: str, w) -> None:
        from PyQt6.QtWidgets import QApplication

        QApplication.processEvents()
        self.images[name] = w.grab().toImage()
        self.texts += widget_texts(w)


# -- desktop app -----------------------------------------------------------------

def app_shots(shots: Shots, home: Path) -> None:
    import demo_fixture as fx
    from PyQt6.QtWidgets import QApplication

    from podstage.ui import theme
    from podstage.ui.app import MainWindow
    from podstage.ui.pages import logs_page
    from podstage.ui.pages.takeover import TakeoverDialog

    logs_page.LogsPage._start_tail = lambda self: None
    win = MainWindow()
    win.resize(1280, 800)
    win.show()

    def settle(ms: int = 400) -> None:
        for pool in (win._session_page._pool, win._sandbox_page._pool,
                     win._setup_page._pool, win._games_page._pool):
            for worker in list(pool):
                worker.wait(30000)
        wait(ms)

    def page(row: int) -> None:
        win._nav.setCurrentRow(row)
        settle()

    page(0)
    win._session_page._client.setCurrentText(fx.RUNNING)
    win._on_snapshot(fx.snapshot())
    settle(2600)
    shots.widget("app-session.png", win)
    page(1)
    shots.widget("app-sandboxes.png", win)

    page(2)
    games = win._games_page
    games._sandbox.setCurrentText(fx.RUNNING)
    settle()
    shots.widget("app-games.png", win)
    games._grid.setCurrentRow(0)
    settle()
    shots.widget("app-game-editor.png", win)
    games._grid.setCurrentRow(2)
    settle()
    shots.widget("app-save-conflict.png", win)

    games._sandbox.setCurrentText("living-room")
    settle()
    games._on_add()
    settle()
    sc = games._current()
    dlg = TakeoverDialog(games._editor, sc, "", steam_root=home / ".local/share/Steam")
    dlg.setStyleSheet(theme.qss())
    dlg.resize(900, 520)
    dlg.show()
    for worker in list(getattr(dlg, "_pool", [])):
        worker.wait(30000)
    settle()
    dlg._table.selectRow(0)
    settle()
    shots.widget("app-takeover.png", dlg)
    dlg.close()

    page(3)
    settle(1500)
    shots.widget("app-setup.png", win)
    fx_failing.append("mdns firewall")
    win._setup_page.run_checks()
    settle(1500)
    shots.widget("app-setup-fix.png", win)
    fx_failing.clear()

    # A pending request on the Devices page, withdrawn after the shot: the
    # web shots show none. The page answers here, no dialog opens.
    from podstage.web import auth
    win.answer_request = lambda req: None
    req = auth.request_access("steamdeck", "192.168.1.50")
    win.check_requests()
    page(5)
    shots.widget("app-devices.png", win)
    auth.cancel_request(req["id"], req["poll"])
    win.check_requests()

    if win.poll is not None:
        win.poll.stop()
        win.poll.wait(5000)
    win._logs_page.shutdown()
    win.hide()
    QApplication.processEvents()


fx_failing: list[str] = []


# -- web ---------------------------------------------------------------------------

def web_shots(shots: Shots) -> None:
    import demo_fixture as fx
    from PyQt6.QtCore import QUrl
    from PyQt6.QtWebEngineCore import QWebEngineScript
    from PyQt6.QtWebEngineWidgets import QWebEngineView

    from podstage.web import auth

    base = f"http://127.0.0.1:{PORT}"
    view = QWebEngineView()
    view.page().profile().setHttpAcceptLanguage("en")
    # The pages' clock starts at the fixture's NOW on every load, as the
    # host's does: run times and dates are the same on every run.
    clock = QWebEngineScript()
    clock.setName("fixture-clock")
    clock.setInjectionPoint(QWebEngineScript.InjectionPoint.DocumentCreation)
    clock.setWorldId(QWebEngineScript.ScriptWorldId.MainWorld)
    clock.setSourceCode(
        f"(() => {{ const R = Date, base = {fx.NOW} * 1000, t0 = performance.now();"
        " const now = () => base + Math.floor(performance.now() - t0);"
        " function D(...a) { if (!new.target) return new R(now()).toString();"
        " return a.length ? new R(...a) : new R(now()); }"
        " D.prototype = R.prototype; D.now = now; D.UTC = R.UTC; D.parse = R.parse;"
        " window.Date = D; })();")
    view.page().scripts().insert(clock)
    view.resize(1280, 800)
    view.show()
    # Phones and the Deck draw overlay scrollbars; a desktop one would
    # take a column of the narrow frame.
    no_bars = ("if (!document.getElementById('no-bars')) {"
               " const s = document.createElement('style'); s.id = 'no-bars';"
               " s.textContent = '::-webkit-scrollbar { display: none; }';"
               " document.head.append(s); }")

    def load(path: str, ms: int = 1800) -> None:
        done = []
        view.loadFinished.connect(lambda ok: done.append(ok))
        view.load(QUrl(base + path))
        for _ in range(100):
            if done:
                break
            wait(100)
        view.loadFinished.disconnect()
        wait(ms)

    def js(code: str, ms: int = 1200) -> object:
        result: list = []
        view.page().runJavaScript(code, lambda value: result.append(value))
        for _ in range(50):
            if result:
                break
            wait(50)
        wait(ms)
        return result[0] if result else None

    def grab(name: str) -> None:
        view.page().runJavaScript(no_bars)
        wait(150)
        text: list = []
        view.page().toPlainText(lambda value: text.append(value))
        # Field contents are no page text: settings paths live there.
        view.page().runJavaScript(
            "[...document.querySelectorAll('input,textarea,select')]"
            ".map(e => e.value).join('\\n')", lambda value: text.append(value or ""))
        for _ in range(50):
            if len(text) == 2:
                break
            wait(50)
        shots.images[name] = view.grab().toImage()
        shots.texts += text

    load("/login")
    js("document.querySelector('[name=code]').value = 'K7M2QX';"
       "document.querySelector('[name=device]').value = 'laptop';", 300)
    grab("web-login.png")

    code = auth.create_invite()["code"]
    load(f"/i/{code}")
    js("document.querySelector('[name=device]').value = 'laptop';", 300)
    grab("web-invite.png")
    js("document.querySelector('#invite-form button[type=submit]').click();", 2500)

    js("localStorage.setItem('podstage.mode', 'play'); location.reload();", 2500)
    grab("web-play-tiles.png")
    js("document.querySelector('[data-key=\"tile:handheld\"]').click();", 2500)
    grab("web-play-session.png")

    view.resize(390, 844)
    js("location.reload();", 2500)
    js("document.querySelector('[data-key=\"tile:handheld\"]').click();", 2500)
    # Taller than the phone when the page is: the shot ends below the last
    # control instead of cutting through it.
    height = js("document.documentElement.scrollHeight", 300)
    view.resize(390, max(844, int(height or 0)))
    wait(800)
    grab("web-play-phone.png")
    view.resize(1280, 800)

    js("localStorage.setItem('podstage.mode', 'manage'); location.reload();", 3000)
    grab("web-manage-session.png")
    for label, name, ms in (("Games", "web-manage-games.png", 1500),
                            ("Setup", "web-manage-setup.png", 4000),
                            ("Devices", "web-manage-devices.png", 2000)):
        js("for (const b of document.querySelectorAll('.m-nav button'))"
           f" if (b.textContent.trim() === '{label}') b.click();", ms)
        if label == "Games":
            js("const pick = document.querySelector('.m-content select');"
               f"pick.value = '{fx.RUNNING}'; pick.dispatchEvent(new Event('change'));", 2000)
        grab(name)
    view.close()


# -- Deck client ---------------------------------------------------------------------

class _Ops:
    """The assistant's steps without effect: Moonlight installs at once, the
    search finds the demo host, nothing is placed or written."""

    def __init__(self) -> None:
        self.moonlight: list[str] | None = None

    def place_self(self):
        return "/home/deck/.local/share/podstage-client/launch.sh"

    def menu_entry(self):
        return False

    def find_moonlight(self):
        return self.moonlight

    def ensure_moonlight(self, on_line=None, cancel=None):
        self.moonlight = ["moonlight"]
        return self.moonlight

    def find_hosts(self):
        import demo_fixture as fx
        return [{"name": fx.HOST, "address": fx.ADDRESS, "port": 47800}]

    def sign_in(self, host, code, device):
        raise AssertionError("the screenshots stop before the sign-in")

    def create_shortcut(self, ask):
        return {}

    def start_steam(self):
        pass


def deck_shots(shots: Shots) -> None:
    import demo_fixture as fx
    from PyQt6.QtWidgets import QApplication

    from podstage import __version__
    from podstage.client.api import API_LEVEL, HostApi
    from podstage.client.state import ClientState
    from podstage.client.ui import at_once
    from podstage.client.ui.app import MainWindow

    token = fx.TOKENS["handheld"]
    st = ClientState(host=f"http://127.0.0.1:{PORT}", token=token, device="handheld")
    api = HostApi(st.host, token)
    win = MainWindow(st, api, background=at_once, find=lambda: ["moonlight"])
    win.show()
    win.activateWindow()
    win.start()
    wait(800)
    shots.widget("deck-tiles.png", win)
    win.open_session(fx.RUNNING)
    win.refresh()
    wait(1500)
    shots.widget("deck-session.png", win)
    win.show_tiles() if hasattr(win, "show_tiles") else None
    wait(300)
    major, minor, _ = (int(x) for x in __version__.split(".")[:3])
    win.check_version({"version": f"{major}.{minor + 1}.0", "api": API_LEVEL,
                       "client": {"size": 1, "sha256": "0" * 64}})
    wait(300)
    shots.widget("deck-update.png", win)
    win.close_overlay(win._top())
    win.show_unreachable()
    wait(300)
    shots.widget("deck-unreachable.png", win)
    win.close()

    ops = _Ops()
    win = MainWindow(ClientState(), None, background=at_once, find=lambda: None, ops=ops)
    win.show()
    win.activateWindow()
    win.start("assistant")
    wait(300)
    win.post_key("Return")
    wait(500)
    shots.widget("deck-assistant.png", win)
    win.close()
    QApplication.processEvents()


# -- composites -------------------------------------------------------------------------

def _scaled(img, w: int):
    from PyQt6.QtCore import Qt

    return img.scaledToWidth(w, Qt.TransformationMode.SmoothTransformation)


def _card(p, img, x: int, y: int) -> None:
    from PyQt6.QtCore import QRectF
    from PyQt6.QtGui import QColor, QPainterPath

    for i, alpha in enumerate((40, 26, 14)):
        p.fillRect(QRectF(x - 2 - i * 3, y + 4 + i * 3, img.width() + 4 + i * 6,
                          img.height() + i * 3), QColor(0, 0, 0, alpha))
    clip = QPainterPath()
    clip.addRoundedRect(QRectF(x, y, img.width(), img.height()), 10, 10)
    p.save()
    p.setClipPath(clip)
    p.drawImage(x, y, img)
    p.restore()


def composites(shots: Shots) -> None:
    from PyQt6.QtCore import QRectF, Qt
    from PyQt6.QtGui import QColor, QFont, QImage, QLinearGradient, QPainter
    from PyQt6.QtSvg import QSvgRenderer

    app = _scaled(shots.images["app-session.png"], 820)
    deck = _scaled(shots.images["deck-session.png"], 500)
    w, h = 1280, app.height() + 140
    hero = QImage(w, h, QImage.Format.Format_RGB32)
    p = QPainter(hero)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    grad = QLinearGradient(0, 0, w, h)
    grad.setColorAt(0, QColor("#1b2130"))
    grad.setColorAt(1, QColor("#2a2140"))
    p.fillRect(0, 0, w, h, grad)
    _card(p, app, 40, 40)
    _card(p, deck, w - 40 - deck.width(), h - 40 - deck.height())
    p.end()
    shots.images["hero.png"] = hero

    social = QImage(1280, 640, QImage.Format.Format_RGB32)
    p = QPainter(social)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    grad = QLinearGradient(0, 0, 1280, 640)
    grad.setColorAt(0, QColor("#1b2130"))
    grad.setColorAt(1, QColor("#2a2140"))
    p.fillRect(0, 0, 1280, 640, grad)
    QSvgRenderer(str(REPO / "assets/podstage.svg")).render(p, QRectF(64, 64, 120, 120))
    font = QFont("Sans Serif")
    font.setPixelSize(64)
    font.setBold(True)
    p.setFont(font)
    p.setPen(QColor("#ffffff"))
    p.drawText(QRectF(210, 70, 600, 110), Qt.AlignmentFlag.AlignVCenter, "podstage")
    font.setPixelSize(30)
    font.setBold(False)
    p.setFont(font)
    p.setPen(QColor("#c9cfdb"))
    p.drawText(QRectF(64, 230, 520, 320), Qt.TextFlag.TextWordWrap,
               "Headless Steam Big Picture in a rootless Podman container, "
               "streamed to a Steam Deck or any Moonlight client.")
    tiles = _scaled(shots.images["deck-tiles.png"], 600)
    _card(p, tiles, 1280 - 40 - tiles.width(), (640 - tiles.height()) // 2)
    p.end()
    shots.images["social-preview.png"] = social


# -- output ----------------------------------------------------------------------------

def privacy_hits(texts: list[str], private: list[str]) -> list[str]:
    return sorted({f"{n!r} in {t[:80]!r}" for t in texts for n in private if n in t})


def encode(img) -> bytes:
    from PyQt6.QtCore import QBuffer, QByteArray, QIODevice
    from PyQt6.QtGui import QColor, QPainter

    img = img.convertToFormat(img.Format.Format_RGB32)
    p = QPainter(img)
    p.setPen(QColor(BORDER))
    p.drawRect(0, 0, img.width() - 1, img.height() - 1)
    p.end()
    buf = QByteArray()
    dev = QBuffer(buf)
    dev.open(QIODevice.OpenModeFlag.WriteOnly)
    img.save(dev, "PNG")
    return png_without_metadata(bytes(buf.data()))


def contact_sheet(images: dict, path: Path) -> None:
    from PyQt6.QtCore import QRectF, Qt
    from PyQt6.QtGui import QColor, QImage, QPainter

    cols, cell = 4, 320
    rows = (len(images) + cols - 1) // cols
    sheet = QImage(cols * cell, rows * (cell + 24), QImage.Format.Format_RGB32)
    sheet.fill(QColor("#202020"))
    p = QPainter(sheet)
    for i, (name, img) in enumerate(sorted(images.items())):
        x, y = (i % cols) * cell, (i // cols) * (cell + 24)
        thumb = img.scaled(cell - 8, cell - 8, Qt.AspectRatioMode.KeepAspectRatio,
                           Qt.TransformationMode.SmoothTransformation)
        p.drawImage(x + 4, y + 4, thumb)
        p.setPen(QColor("#ffffff"))
        p.drawText(QRectF(x + 4, y + cell, cell - 8, 20), Qt.AlignmentFlag.AlignLeft, name)
    p.end()
    sheet.save(str(path))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--only", choices=["app", "web", "deck"])
    parser.add_argument("--out", type=Path, default=OUT)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--no-namespace", action="store_true",
                        help="run without the mount namespace (CI); paths in the "
                             "images then show the temp tree, so --out is required")
    raw = sys.argv[1:] if argv is None else argv
    args = parser.parse_args(raw)
    if args.check:
        return check(args.out)

    import socket
    import subprocess

    private = private_names(socket.gethostname())
    if not os.environ.get("PS_SHOTS_NS"):
        if args.no_namespace:
            if args.out.resolve() == OUT.resolve():
                print("screenshots: --no-namespace needs --out outside docs/images")
                return 2
        else:
            out = args.out.resolve()
            hidden = os.path.dirname(os.path.realpath(os.path.expanduser("~")))
            if out.is_relative_to(REPO.resolve()):
                out = out.relative_to(REPO.resolve())
            elif out.is_relative_to(hidden):
                print(f"screenshots: --out {out} lies in the hidden {hidden}")
                return 2
            cmd, env = namespace_argv([*raw, "--out", str(out)], private)
            return subprocess.run(cmd, env=env, check=False).returncode

    root, home = throwaway_env()
    try:
        return _run(args, root, home, private)
    finally:
        # The namespace's root is a tmpfs with bind mounts below it (the
        # Python install, this checkout): never delete there.
        if not os.environ.get("PS_SHOTS_NS"):
            import shutil
            shutil.rmtree(root, ignore_errors=True)


def _run(args, root: Path, home: Path, private: list[str]) -> int:
    import threading

    guard = Guard(root, private, args.out)
    sys.path[:] = [p for p in sys.path if not guard.path_blocked(p or ".")]
    sys.path.insert(0, str(REPO / "tools"))
    stray = refuse_real_paths(root, homes=False)
    if stray:
        print("screenshots: refusing, paths outside the throwaway tree: " + ", ".join(stray))
        return 2

    import demo_fixture as fx

    # QtWebEngine must be loaded before the application object exists.
    from PyQt6 import QtWebEngineWidgets  # noqa: F401
    from PyQt6.QtWidgets import QApplication

    from podstage.web import server

    app = QApplication(sys.argv[:1])
    fx.freeze()
    fx.build(home)
    stray = refuse_real_paths(root)
    if stray:
        print("screenshots: refusing, paths outside the throwaway tree: " + ", ".join(stray))
        return 2
    fx.install(fx_failing)
    sys.addaudithook(guard)

    class Sampler:
        def get(self):
            return fx.snapshot()

    httpd = server.make_server("127.0.0.1", PORT, server.App(sampler=Sampler()))
    threading.Thread(target=httpd.serve_forever, kwargs={"poll_interval": 0.05},
                     daemon=True).start()
    shots = Shots()
    try:
        if args.only in (None, "app"):
            app_shots(shots, home)
        if args.only in (None, "web"):
            web_shots(shots)
        if args.only in (None, "deck"):
            deck_shots(shots)
        if args.only is None:
            composites(shots)
    finally:
        httpd.shutdown()
        httpd.server_close()
    app.processEvents()

    failed = False
    if guard.violations:
        failed = True
        print("screenshots: refused host access, nothing written:")
        for v in sorted(set(guard.violations)):
            print(f"  {v}")
    hits = privacy_hits(shots.texts, private)
    if hits:
        failed = True
        print("screenshots: real names in the pages, nothing written:")
        for hit in hits:
            print(f"  {hit}")
    wanted = (args.only,) if args.only else tuple(SOURCES)
    missing = [n for n, s in IMAGES.items() if s in wanted and n not in shots.images]
    if missing:
        failed = True
        print("screenshots: not captured: " + ", ".join(missing))
    if failed:
        return 1

    args.out.mkdir(parents=True, exist_ok=True)
    manifest_path = args.out / "manifest.json"
    try:
        manifest = json.loads(manifest_path.read_text())
    except (OSError, ValueError):
        manifest = {"surfaces": {}, "images": {}}
    for name, img in shots.images.items():
        (args.out / name).write_bytes(encode(img))
        manifest["images"][name] = {"surface": IMAGES[name],
                                    "size": [img.width(), img.height()]}
    for surface in {IMAGES[n] for n in shots.images}:
        manifest["surfaces"][surface] = source_hash(surface)
    manifest["images"] = dict(sorted(manifest["images"].items()))
    manifest["surfaces"] = dict(sorted(manifest["surfaces"].items()))
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
    sheet = Path(tempfile.gettempdir()) / "podstage-contact-sheet.png"
    contact_sheet(shots.images, sheet)
    print(f"screenshots: {len(shots.images)} images in {args.out}, contact sheet {sheet}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
