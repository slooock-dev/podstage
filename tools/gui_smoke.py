"""Offscreen GUI smoke test: builds the real main window, visits every page,
renders one frame, and checks the table invariants that a render alone cannot
see. Covers what pytest cannot, since the suite runs without PyQt6 and errors
in ui/ stay green there.

    QT_QPA_PLATFORM=offscreen python tools/gui_smoke.py

Runs against a throwaway XDG_CONFIG_HOME and XDG_DATA_HOME in English, so
the result does not depend on the machine's config.toml or data dir. The
takeover check reads a fake host Steam below the throwaway dir, never the
real one.
"""

import atexit
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
# Before the podstage imports: CONFIG_DIR and DATA_DIR derive from the XDG
# variables at import time, and the label checks below expect the English
# source strings.
_CFG_HOME = tempfile.mkdtemp(prefix="podstage-gui-smoke-")
atexit.register(shutil.rmtree, _CFG_HOME, True)
os.environ["XDG_CONFIG_HOME"] = _CFG_HOME
os.environ["XDG_DATA_HOME"] = os.path.join(_CFG_HOME, "data")
os.environ["PS_LANG"] = "en"

from PyQt6.QtCore import QEvent, QObject, QPoint, QPointF, Qt, pyqtSignal
from PyQt6.QtGui import QMouseEvent, QWheelEvent
from PyQt6.QtWidgets import (
    QAbstractSpinBox,
    QApplication,
    QComboBox,
    QLabel,
)

from podstage import config
from podstage.core import backends, monitor
from podstage.ui.app import AppContext, MainWindow
from podstage.ui.pages.sandbox_page import COL, SandboxPage


class _StubCtx(QObject):
    """Config holder with a save() that deliberately does nothing: this test
    must never write the developer's real config.toml."""

    config_changed = pyqtSignal()

    def __init__(self, cfg: config.AppConfig) -> None:
        super().__init__()
        self.config = cfg

    def save(self) -> None:
        pass

    def reload_if_changed(self) -> bool:
        return False


class _FileCtx(_StubCtx):
    """A :class:`_StubCtx` over the throwaway config.toml: pages whose writes
    go through the actions (the Games page) read them back with
    ``reload_if_changed``. The reload updates the held profiles in place,
    so a check's reference to a profile sees the written games."""

    def __init__(self, cfg: config.AppConfig) -> None:
        super().__init__(cfg)
        cfg.save(config.CONFIG_FILE)

    def save(self) -> None:
        self.config.save(config.CONFIG_FILE)

    def reload_if_changed(self) -> bool:
        disk = config.AppConfig.load(config.CONFIG_FILE)
        held = {sc.name: sc for sc in self.config.sessions}
        sessions = []
        for sc in disk.sessions:
            old = held.get(sc.name)
            if old is not None:
                vars(old).update(vars(sc))
                sc = old
            sessions.append(sc)
        for key, value in vars(disk).items():
            if key != "sessions":
                setattr(self.config, key, value)
        self.config.sessions = sessions
        self.config_changed.emit()
        return True


def _seed_profiles(win, *profiles: config.SessionConfig) -> bool:
    """Write ``profiles`` into the throwaway config.toml and let the window
    adopt them. Page writes go through the actions, which look the sandbox
    up in the file, so a profile that only exists in a page stub is refused."""
    names = {sc.name for sc in profiles}

    def put(c: config.AppConfig) -> None:
        c.sessions = [sc for sc in c.sessions if sc.name not in names] + list(profiles)

    config.update(put)
    if not win._ctx.reload_if_changed():
        print("gui smoke: FAILED (window did not adopt the seeded profiles)")
        return False
    return True


def check_sandbox_columns() -> bool:
    """The background du fills two cells of an already-rendered row.

    A cell addressed by literal index writes the sandbox size over the
    pairings as soon as a column is inserted, and the rendered frame looks
    perfectly fine either way. So drive the callback and assert that only the
    size cells moved.
    """
    cfg = config.AppConfig(sessions=[
        config.SessionConfig(name="alpha", backend="sunshine"),
        config.SessionConfig(name="beta", backend="moonshine",
                             sunshine_port_base=48989),
    ])
    page = SandboxPage(_StubCtx(cfg))
    page.refresh()
    table = page._table
    if table.rowCount() != len(cfg.sessions):
        print(f"gui smoke: FAILED (expected {len(cfg.sessions)} rows, "
              f"got {table.rowCount()})")
        return False

    before = [{key: table.item(row, col).text() for key, col in COL.items()}
              for row in range(table.rowCount())]
    for row in range(table.rowCount()):
        name = table.item(row, COL["name"]).text()
        page._sizes[name] = 412 * (1 << 30)
        page._overlay_sizes[name] = 3 * (1 << 30)
    page._on_sizes_done(True, "sizes")

    ok = True
    for row in range(table.rowCount()):
        for key, col in COL.items():
            now = table.item(row, col).text()
            if key in ("size", "overlay"):
                if now == before[row][key]:
                    print(f"gui smoke: FAILED (row {row} {key} never filled in)")
                    ok = False
            elif now != before[row][key]:
                print(f"gui smoke: FAILED (row {row} {key} clobbered: "
                      f"{before[row][key]!r} -> {now!r})")
                ok = False
    return ok


def check_click_away_drops_focus(win) -> bool:
    """A click on empty space must take the focus out of the active field.

    Qt keeps the caret in a line edit until another focusable widget takes
    over, so a field stayed visibly active after clicking away. Offscreen
    focus handling differs from a real display, so this asserts the contract
    that matters: whatever holds the focus loses it.
    """
    if win.focusWidget() is None:
        win._nav.setFocus()
    if win.focusWidget() is None:
        print("gui smoke: FAILED (nothing could take focus, check is inert)")
        return False
    event = QMouseEvent(QEvent.Type.MouseButtonPress, QPointF(5, 5),
                        Qt.MouseButton.LeftButton, Qt.MouseButton.LeftButton,
                        Qt.KeyboardModifier.NoModifier)
    win.mousePressEvent(event)
    if win.focusWidget() is not None:
        print("gui smoke: FAILED (focus survived a click on empty space: "
              f"{type(win.focusWidget()).__name__})")
        return False
    return True


def check_build_button_ignores_backend_choice(win) -> bool:
    """An image row offers its build button whatever backend the profiles use.

    An unused backend reports its image at INFO. If INFO drops the button, the
    image can only be built by first switching a profile to that backend. The
    rendered row looks identical either way.
    """
    from podstage.core import doctor as doc

    page = win._setup_page
    ok = True
    for name in ("image", "moonshine image"):
        for status in (doc.Status.INFO, doc.Status.WARN, doc.Status.FAIL):
            r = doc.CheckResult(name, status, "image is stale", fix="")
            if page._fix_button(r) is None:
                print(f"gui smoke: FAILED ({name} at {status.name}: no build "
                      f"button, so the image cannot be built from the GUI)")
                ok = False
        if page._fix_button(doc.CheckResult(name, doc.Status.OK, "present")):
            print(f"gui smoke: FAILED ({name} is OK but still offers a button)")
            ok = False
    # Non-image INFO rows stay button-less.
    if page._fix_button(doc.CheckResult("moonshine gpu", doc.Status.INFO,
                                        "no Vulkan video encode")) is not None:
        print("gui smoke: FAILED (a non-image INFO row grew a button)")
        ok = False
    return ok


def check_stepper_arrows(win) -> bool:
    """Styling a widget through a stylesheet drops Qt's native rendering of
    its sub-controls, which once left the spin boxes as bare boxes with no
    arrows at all."""
    qss = win.styleSheet()
    missing = [rule for rule in ("QSpinBox::up-button", "QSpinBox::down-button",
                                 "QSpinBox::up-arrow", "QSpinBox::down-arrow",
                                 "QComboBox::down-arrow")
               if rule not in qss]
    if missing:
        print(f"gui smoke: FAILED (unstyled sub-controls: {', '.join(missing)})")
        return False
    return True


def check_wheel_does_not_change_settings(win) -> bool:
    """Scrolling a page must not rewrite the setting under the cursor.

    Qt's default lets a spin box or combo consume any wheel event beneath the
    pointer, and every one of these persists on change, so the edit reaches
    config.toml with nothing on screen saying so. setFocusPolicy does not
    cover it (it only decides whether the wheel GIVES focus), which is why
    widgets.SpinBox/ComboBox exist. Checked here because pytest imports no
    GUI module.
    """
    app = QApplication.instance()
    boxes = win.findChildren(QAbstractSpinBox) + win.findChildren(QComboBox)
    if not boxes:
        print("gui smoke: FAILED (no spin boxes or combos found to check)")
        return False
    moved = []
    for w in boxes:
        if w.hasFocus():
            continue
        spin = hasattr(w, "value")
        read = (lambda b=w: b.value()) if spin else (lambda b=w: b.currentIndex())
        write = (lambda v, b=w: b.setValue(v)) if spin else (lambda v, b=w: b.setCurrentIndex(v))
        # One direction at a time, restoring in between: scrolling down and
        # back up nets out to the starting value and would pass vacuously.
        # Both are tried because a widget already at a limit clamps.
        for delta in (-120, 120):
            before = read()
            app.sendEvent(w, QWheelEvent(
                QPointF(5, 5), w.mapToGlobal(QPointF(5, 5)),
                QPoint(0, delta), QPoint(0, delta), Qt.MouseButton.NoButton,
                Qt.KeyboardModifier.NoModifier, Qt.ScrollPhase.NoScrollPhase, False))
            if read() != before:
                moved.append(f"{type(w).__name__}({w.objectName() or 'unnamed'})")
                write(before)
                break
    if moved:
        print(f"gui smoke: FAILED (wheel changed without focus: {', '.join(moved)})")
        return False
    return True


def check_session_card_per_backend(win) -> bool:
    """Both backends run a preview loop, and both report a render size.

    Neither the greyed-out card nor a resolution row claiming "locked until
    the session restarts" is correct for both. A rendered frame only ever
    shows one profile, so assert the per-backend state directly.
    """
    from podstage.core import runtime

    page = win._session_page
    original, original_state = page._profile, runtime.load_state
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for backend, expected in (("sunshine", "locked until"),
                                  ("moonshine", "follows the connected")):
            home = Path(tmp) / backend
            (home / ".cache/podstage").mkdir(parents=True)
            (home / ".cache/podstage/client-mode").write_text("1920 1080 60\n")
            if not _seed_profiles(win, config.SessionConfig(
                    name=backend, backend=backend, home=str(home),
                    preview_interval_s=10)):
                return False
            sc = win._ctx.config.get(backend)
            page._profile = lambda sc=sc: sc

            page._load_preview(sc)
            if not page._preview_interval.isEnabled():
                print(f"gui smoke: FAILED ({backend}: preview interval disabled)")
                ok = False
            # This sandbox streams (state file, read-only stub) and has no
            # thumb.png yet: the honest placeholder, not a refusal.
            runtime.load_state = lambda b=backend: {"client": b, "started": 0}
            try:
                page._update_thumbnail(True)
            finally:
                runtime.load_state = original_state
            if page._thumb.text() != "waiting for preview …":
                print(f"gui smoke: FAILED ({backend}: unexpected preview "
                      f"placeholder {page._thumb.text()!r})")
                ok = False

            page._update_resolution(True)
            text = page._resolution._value.text()
            if "1920x1080" not in text or expected not in text:
                print(f"gui smoke: FAILED ({backend}: resolution row is "
                      f"{text!r}, expected {expected!r})")
                ok = False
    page._profile = original
    return ok


def check_backend_switch(win) -> bool:
    """The backend box in the session card writes to the profile and swaps the
    quality panel with it, and it locks while a session runs.

    A render shows one state at a time, so drive both: pick the other backend
    and assert the profile changed and the panels followed.
    """
    page = win._session_page
    original = page._profile
    if not _seed_profiles(win, config.SessionConfig(name="probe", backend="sunshine")):
        return False
    page._profile = lambda: win._ctx.config.get("probe")
    from podstage.core import runtime

    # A backend change asks podman whether a session runs; none here.
    original_status = runtime.status
    runtime.status = lambda: runtime.RuntimeStatus(False)
    ok = True
    try:
        page._load_backend(page._profile())
        if page._backend.currentData() != "sunshine":
            print(f"gui smoke: FAILED (backend box shows "
                  f"{page._backend.currentData()!r}, expected 'sunshine')")
            ok = False
        idx = page._backend.findData("moonshine")
        page._backend.setCurrentIndex(idx)          # as a click would
        disk = config.AppConfig.load().get("probe")
        if disk is None or disk.backend != "moonshine":
            print(f"gui smoke: FAILED (picking moonshine left the profile at "
                  f"{disk.backend if disk else None!r})")
            ok = False
        if page._profile().backend != "moonshine":
            print("gui smoke: FAILED (the window did not adopt the backend write)")
            ok = False
        # isHidden(), not isVisible(): the page is not the current one in the
        # stack here, so every widget on it reports invisible regardless.
        if not page._sunshine_panel.isHidden() or page._moonshine_panel.isHidden():
            print("gui smoke: FAILED (quality panel did not follow the backend)")
            ok = False
        # A session started since the last snapshot: refused, the box goes back.
        runtime.status = lambda: runtime.RuntimeStatus(True, client="probe")
        page._backend.setCurrentIndex(page._backend.findData("sunshine"))
        disk = config.AppConfig.load().get("probe")
        if disk is None or disk.backend != "moonshine" or page._backend.currentData() != "moonshine":
            print("gui smoke: FAILED (a backend change went through while the session runs)")
            ok = False
    finally:
        page._profile = original
        runtime.status = original_status
    return ok


def check_load_card_is_host_wide(win) -> bool:
    """The Load card reads whole-machine numbers, unscaled.

    Two ways this breaks without anything noticing. A cgroup CPU value counts
    100% per core and has to be divided by the core count, a host one does
    not, and both look plausible on the bar. And renaming the snapshot field
    fails here at runtime and nowhere else, since pytest cannot import this
    module. Either way the card just reads "—", exactly like a machine that
    reports nothing, so drive both states.
    """
    page = win._session_page
    snap = monitor.Snapshot(
        running=True,
        host=monitor.HostStats(cpu_pct=37.5, mem_used_mb=20639,
                               mem_total_mb=31672),
    )
    page._update_load(snap)
    ok = True
    if page._cpu._value.text() != "38 %" or page._cpu._bar.value() != 37:
        print(f"gui smoke: FAILED (CPU meter is {page._cpu._value.text()!r} at "
              f"{page._cpu._bar.value()}, expected '38 %' at 37; a value "
              f"divided by the core count means the card still scales it)")
        ok = False
    if page._ram._value.text() != "20639 / 31672 MB":
        print(f"gui smoke: FAILED (RAM meter is {page._ram._value.text()!r}, "
              f"expected '20639 / 31672 MB')")
        ok = False

    page._update_load(monitor.Snapshot(running=True, host=None))
    if page._cpu._value.text() != "—" or page._ram._value.text() != "—":
        print("gui smoke: FAILED (no host stats left stale numbers on the "
              f"card: {page._cpu._value.text()!r} / {page._ram._value.text()!r})")
        ok = False
    return ok


def check_pair_dialog_names_the_announced_host(win) -> bool:
    """The pairing hint must name the host moonlight actually lists.

    The name is sanitised on its way to mDNS (backends.safe_name), so the
    dialog cannot repeat the raw profile name: a user told to look for
    "sandbox_steam" would look for a host no client ever lists. Driven through
    _on_pair rather than the dialog alone, so that dropping the announced name
    at the call site is caught too. Cancelling out of the stub stops before
    any pairing is attempted.
    """
    from podstage.ui.pages import session_page as sp

    page = win._session_page
    original_profile, original_dialog = page._profile, sp.PairDialog
    built = []

    class _StubDialog(sp.PairDialog):
        def __init__(self, *a, **kw):
            super().__init__(*a, **kw)
            built.append(self)

        def exec(self):        # cancel: nothing is submitted anywhere
            return 0

    ok = True
    try:
        sp.PairDialog = _StubDialog
        for name, backend in (("sandbox_steam", "moonshine"),
                              ("Wohnzimmer (TV)", "sunshine")):
            if not _seed_profiles(win, config.SessionConfig(name=name,
                                                            backend=backend)):
                return False
            page._profile = lambda name=name: win._ctx.config.get(name)
            built.clear()
            page._on_pair()
            if not built:
                print("gui smoke: FAILED (pair button built no dialog)")
                return False
            dlg = built[-1]
            announced = backends.get(backend).advertised_name(name)
            hint = next((w.text() for w in dlg.findChildren(QLabel)
                         if "moonlight" in w.text()), "")
            if announced not in hint:
                print(f"gui smoke: FAILED (pairing hint {hint!r} does not name "
                      f"the announced host {announced!r})")
                ok = False
            if name in hint:
                print(f"gui smoke: FAILED (pairing hint sends the user looking "
                      f"for the raw profile name {name!r}: {hint!r})")
                ok = False
            # The device name is a label sunshine stores; moonshine records
            # none, so the field is off there rather than asking for one.
            if dlg.name.text() != name:
                print(f"gui smoke: FAILED (device name defaulted to "
                      f"{dlg.name.text()!r}, expected {name!r})")
                ok = False
            if dlg.name.isEnabled() != (backend == "sunshine"):
                print(f"gui smoke: FAILED ({backend}: device name field "
                      f"enabled={dlg.name.isEnabled()})")
                ok = False
            dlg.deleteLater()
    finally:
        sp.PairDialog = original_dialog
        page._profile = original_profile
    return ok


def check_desktop_warnings(win) -> bool:
    """Desktop Steam and desktop games around a session: the Session page
    warning bar, DesktopSteamDialog and its routing in _on_start, the lock
    dialog's prefix text.

    pytest cannot import the GUI, and a wrong routing drops taken-over games
    without a sign. _on_start runs against stub actions, so nothing here
    reads /proc, runs pgrep or starts a session.
    """
    from podstage.core import games
    from podstage.ui.pages import games_page
    from podstage.ui.pages import session_page as sp
    from podstage.ui.pages.takeover import DesktopSteamDialog

    page = win._session_page
    shots = os.environ.get("PS_SMOKE_SHOTS")
    ok = True
    original_profile = page._profile
    page._profile = lambda: None
    try:
        page.on_snapshot(monitor.Snapshot(running=True, desktop_steam=True,
                                          desktop_games=["Example Modlist"]))
        text = page._desktop_text.text()
        if (page._desktop_bar.isHidden() or "same account" not in text
                or "Example Modlist runs on the desktop" not in text):
            print(f"gui smoke: FAILED (desktop warning bar: hidden="
                  f"{page._desktop_bar.isHidden()}, text {text!r})")
            ok = False
        if shots:
            win._nav.setCurrentRow(win._stack.indexOf(page))
            QApplication.processEvents()
            page.grab().save(f"{shots}/session-desktop-warning.png")
        page.on_snapshot(monitor.Snapshot(running=False))
        if not page._desktop_bar.isHidden():
            print("gui smoke: FAILED (desktop warning bar stays after the session)")
            ok = False
    finally:
        page._profile = original_profile

    dlg = DesktopSteamDialog(page)
    if shots:
        dlg.grab().save(f"{shots}/desktop-steam-dialog.png")
    buttons = {b.text(): b for b in dlg.findChildren(sp.QPushButton)}
    for label, choice in (("Close desktop Steam and start", "close"),
                          ("Start anyway", "force"), ("Cancel", "")):
        d = DesktopSteamDialog(page)
        btn = next((b for b in d.findChildren(sp.QPushButton)
                    if b.text() == label), None)
        if btn is None:
            print(f"gui smoke: FAILED (DesktopSteamDialog lacks {label!r}, "
                  f"has {sorted(buttons)})")
            return False
        btn.click()
        if d.choice != choice:
            print(f"gui smoke: FAILED (DesktopSteamDialog {label!r} gives "
                  f"choice {d.choice!r}, expected {choice!r})")
            ok = False
        d.deleteLater()
    dlg.deleteLater()

    prefix = "/home/user/.local/share/Steam/steamapps/compatdata/3000000001"
    taken = config.GameEntry(id="m", name="Example Modlist",
                             target="/home/user/mods/ExampleList/ModOrganizer.exe",
                             shared_prefix=prefix)
    lock = games_page.HostLockDialog(
        page, [games.LockHit(taken, 4242, "ModOrganizer.exe", via="prefix")], list)
    if shots:
        lock.grab().save(f"{shots}/games-lock-prefix.png")
    text = lock._text.text()
    lock.deleteLater()
    if ("uses the shared prefix" not in text or prefix not in text
            or "pattern" in text or "left out of the session" not in text
            or "saves are not synced" in text):
        print(f"gui smoke: FAILED (lock dialog prefix hit text {text!r})")
        ok = False
    return _check_start_routing(page, sp) and ok


def _check_start_routing(page, sp) -> bool:
    """_on_start answers the actions' desktop_steam_account with
    DesktopSteamDialog: "close" sets confirm_desktop_steam, "force" sets
    leave_out_taken_over, Cancel submits nothing. A gate no dialog answers
    (the seat rule) ends the start before any dialog. The worker turns the
    actions' desktop Steam refusals into their sentences."""
    from podstage.core.actions import ActionError, Blocked, Blocker

    calls: list = []
    state = {"codes": [], "choice": ""}
    account = Blocker("desktop_steam_account", "x", True)

    def start_check(req, cfg=None):
        calls.append("check")
        out = [Blocker("seat_rule", "seat rule probe")] if "seat_rule" in state["codes"] else []
        if ("desktop_steam_account" in state["codes"]
                and not (req.confirm_desktop_steam or req.leave_out_taken_over)):
            out.append(account)
        return out

    class _StubDialog(sp.DesktopSteamDialog):
        def exec(self):
            calls.append("dialog")
            self.choice = state["choice"]
            return 1 if self.choice else 0

    launched: list = []
    started: list = []
    stubs = {
        "DesktopSteamDialog": _StubDialog,
        "start_action": lambda pool, fn, label, done: launched.append(fn),
        "play": type("_Play", (), {
            "start_check": staticmethod(start_check),
            "start": staticmethod(lambda req, cfg=None: started.append(req))}),
    }
    originals = {k: getattr(sp, k) for k in stubs}
    original_profile = page._profile
    sc = config.SessionConfig(name="probe")
    page._profile = lambda: sc
    # codes start_check reports, choice, expected calls, expected answers
    # (confirm_desktop_steam, leave_out_taken_over) of the submitted start.
    cases = (
        ([], "", ["check"], (False, False)),
        (["desktop_steam_account"], "close", ["check", "dialog", "check"], (True, False)),
        (["desktop_steam_account"], "force", ["check", "dialog", "check"], (False, True)),
        (["desktop_steam_account"], "", ["check", "dialog"], None),
        (["seat_rule", "desktop_steam_account"], "close", ["check"], None),
    )
    ok = True
    try:
        for name, value in stubs.items():
            setattr(sp, name, value)
        for codes_, choice, expected, answers in cases:
            state.update(codes=list(codes_), choice=choice)
            calls.clear()
            launched.clear()
            started.clear()
            page._last_error = ""
            page._on_start()
            for fn in launched:
                fn()
            got = ((started[0].confirm_desktop_steam, started[0].leave_out_taken_over)
                   if started else None)
            if calls != expected or got != answers:
                print(f"gui smoke: FAILED (start routing {codes_} choice={choice!r}: "
                      f"calls {calls}, answers {got})")
                ok = False
            if "seat_rule" in codes_ and "udev rules" not in page._last_error:
                print(f"gui smoke: FAILED (seat rule refusal text {page._last_error!r})")
                ok = False
            page._pending = None
        for exc, part in ((ActionError("desktop_steam_close_failed", "x", 409),
                           "Could not close desktop Steam"),
                          (Blocked([account]), "same account")):
            def fail(exc=exc):
                raise exc
            try:
                sp._ui_errors(fail)
                print(f"gui smoke: FAILED ({exc.code} passed the worker)")
                ok = False
            except RuntimeError as e:
                if part not in str(e):
                    print(f"gui smoke: FAILED (worker text for {exc.code}: {e})")
                    ok = False
    finally:
        for name, value in originals.items():
            setattr(sp, name, value)
        page._profile = original_profile
        page._last_error = ""
    return ok


def check_sandbox_logins(win) -> bool:
    """Both logins of the Sandboxes page run through the actions: the
    streamed one through play.login, the host one through host_login_check,
    host_login_prepare (its argv and env reach the process) and
    host_login_finish after Steam exits. A gate (the desktop Steam account)
    ends the host login before its question; a refused streamed login (the
    seat rule) shows the gate's sentence.

    Stub actions, dialogs and process: nothing starts, nothing closes.
    """
    from types import SimpleNamespace

    from podstage.core import runtime
    from podstage.core.actions import Blocked, Blocker
    from podstage.ui.pages import sandbox_page as sbp

    page = win._sandbox_page
    sc = config.SessionConfig(name="probe")
    calls: list = []
    launched: list = []
    gates: list = []

    def blockers() -> list:
        return [Blocker(code, "probe") for code in gates]

    class _Signal:
        def __init__(self) -> None:
            self.slots: list = []

        def connect(self, fn) -> None:
            self.slots.append(fn)

    class _Proc:
        def __init__(self, _parent=None) -> None:
            self.finished, self.errorOccurred = _Signal(), _Signal()
            self.env = None

        def setProcessEnvironment(self, env) -> None:
            self.env = env

        def start(self, program, args) -> None:
            calls.append(("spawn", program, list(args), self.env.value("HOME")))

    def login(req, cfg=None):
        calls.append(("login", req.sandbox, req.remote))
        if gates:
            raise Blocked(blockers())
        return {}

    def check(name, **kw):
        calls.append(("check", name, kw.get("remote", False)))
        return blockers()

    def prepare(name, **kw):
        calls.append(("prepare", name, kw.get("remote", False)))
        return {"argv": ["steam"], "env": {"HOME": "/opt/games/probe"}}

    stubs = {
        "start_action": lambda pool, fn, label, done: launched.append((fn, done)),
        "play": SimpleNamespace(login=login),
        "sandboxes": SimpleNamespace(
            host_login_check=check, host_login_prepare=prepare,
            host_login_finish=lambda name, **kw: calls.append(("finish", name))),
        "QProcess": _Proc,
        "runtime": SimpleNamespace(status=lambda: runtime.RuntimeStatus(False)),
        "sandbox": SimpleNamespace(is_bootstrapped=lambda home: True),
    }
    originals = {k: getattr(sbp, k) for k in stubs}
    question = sbp.QMessageBox.question
    saved = {k: getattr(page, k) for k in ("_selected", "refresh", "_ctx")}

    def run_workers() -> None:
        while launched:
            fn, done = launched.pop(0)
            try:
                done(True, fn())
            except RuntimeError as e:
                done(False, str(e))

    ok = True
    try:
        for name, value in stubs.items():
            setattr(sbp, name, value)
        sbp.QMessageBox.question = staticmethod(
            lambda *a, **k: sbp.QMessageBox.StandardButton.Yes)
        page._selected = lambda: sc
        page.refresh = lambda: None
        page._ctx = SimpleNamespace(config=config.AppConfig(sessions=[sc]))

        page._on_stream_login()
        run_workers()
        if calls != [("login", "probe", False)]:
            print(f"gui smoke: FAILED (streamed login calls {calls})")
            ok = False
        calls.clear()
        gates[:] = ["seat_rule"]
        page._on_stream_login()
        run_workers()
        if "udev rules" not in page._status.text():
            print(f"gui smoke: FAILED (streamed login refusal {page._status.text()!r})")
            ok = False

        # The host login has no seat rule gate; the account rule has no answer.
        calls.clear()
        gates[:] = ["desktop_steam_account"]
        page._on_bootstrap()
        if calls != [("check", "probe", False)] or launched or (
                "same account" not in page._status.text()):
            print(f"gui smoke: FAILED (host login gate: calls {calls}, "
                  f"text {page._status.text()!r})")
            ok = False
        calls.clear()
        gates.clear()
        page._on_bootstrap()
        run_workers()
        page._on_steam_finished(0, None)
        run_workers()
        want = [("check", "probe", False), ("prepare", "probe", False),
                ("spawn", "steam", [], "/opt/games/probe"), ("finish", "probe")]
        if calls != want or page._steam_proc is not None:
            print(f"gui smoke: FAILED (host login calls {calls})")
            ok = False
    finally:
        for name, value in originals.items():
            setattr(sbp, name, value)
        sbp.QMessageBox.question = question
        for name, value in saved.items():
            setattr(page, name, value)
        page._bootstrap_profile = None
        page._steam_proc = None
        page._login_btn.setEnabled(True)
        page._stream_login_btn.setEnabled(True)
        page._status.setText("")
    return ok


def check_games_stream_login(win) -> bool:
    """The Games page's streamed login runs through play.login like the
    Sandboxes page's: a gate (the seat rule) shows its sentence, not a
    raw error. Stub action, worker and dialogs: nothing starts."""
    from types import SimpleNamespace

    from podstage.core import runtime
    from podstage.core.actions import Blocked, Blocker
    from podstage.ui.pages import games_page as gp

    page = win._games_page
    sc = config.SessionConfig(name="probe")
    calls: list = []
    gates: list = []
    launched: list = []
    warned: list = []

    def login(req, cfg=None):
        calls.append((req.sandbox, req.remote))
        if gates:
            raise Blocked([Blocker(code, "probe") for code in gates])
        return {}

    stubs = {
        "start_action": lambda pool, fn, label, done: launched.append((fn, done)),
        "play": SimpleNamespace(login=login),
        "runtime": SimpleNamespace(status=lambda: runtime.RuntimeStatus(False)),
    }
    originals = {k: getattr(gp, k) for k in stubs}
    question, warning = gp.QMessageBox.question, gp.QMessageBox.warning
    current = page._current
    ok = True
    try:
        for name, value in stubs.items():
            setattr(gp, name, value)
        gp.QMessageBox.question = staticmethod(
            lambda *a, **k: gp.QMessageBox.StandardButton.Yes)
        gp.QMessageBox.warning = staticmethod(
            lambda _parent, _title, text, *a, **k: warned.append(text))
        page._current = lambda: sc
        for blocked in (False, True):
            gates[:] = ["seat_rule"] if blocked else []
            page._on_stream_login()
            while launched:
                fn, done = launched.pop(0)
                try:
                    done(True, fn())
                except RuntimeError as e:
                    done(False, str(e))
        if calls != [("probe", False), ("probe", False)]:
            print(f"gui smoke: FAILED (games page streamed login calls {calls})")
            ok = False
        if len(warned) != 1 or "udev rules" not in warned[0]:
            print(f"gui smoke: FAILED (games page streamed login refusal {warned})")
            ok = False
    finally:
        for name, value in originals.items():
            setattr(gp, name, value)
        gp.QMessageBox.question, gp.QMessageBox.warning = question, warning
        page._current = current
    return ok


def check_extra_mount_picker() -> bool:
    """The folder picker appends to the extra-mount list.

    A modal QFileDialog cannot run offscreen, so the chooser is stubbed and
    only the part worth guarding is exercised: what the picked path turns
    into, that the ':rw' box decides it, and that picking the same folder
    twice does not add a second line.
    """
    from podstage.ui.pages import sandbox_page

    cfg = config.AppConfig(sessions=[])
    dlg = sandbox_page.ProfileDialog(None, cfg)
    original = sandbox_page.QFileDialog.getExistingDirectory
    picked = ["/srv/games"]
    sandbox_page.QFileDialog.getExistingDirectory = (
        staticmethod(lambda *a, **k: picked[0]))
    try:
        dlg._on_browse_mount()
        dlg._on_browse_mount()                      # same folder again
        dlg._mount_writable.setChecked(True)
        picked[0] = "/srv/launcher"
        dlg._on_browse_mount()
    finally:
        sandbox_page.QFileDialog.getExistingDirectory = original

    lines = dlg._mounts.toPlainText().splitlines()
    if lines != ["/srv/games", "/srv/launcher:rw"]:
        print(f"gui smoke: FAILED (extra-mount picker produced {lines})")
        return False
    return True


def check_profile_dialog_saves_through_the_action() -> bool:
    """The profile dialog saves through ``sandboxes.save_sandbox``: a refused
    field keeps the dialog open with the field's message, a valid one
    writes the profile with the base the dialog showed. Runs on the
    throwaway XDG_CONFIG_HOME; the warning box is stubbed (modal)."""
    from podstage.ui.pages import sandbox_page

    config.update(lambda c: c.upsert(config.SessionConfig(name="smoke-a")))
    cfg = config.AppConfig.load()
    dlg = sandbox_page.ProfileDialog(None, cfg)
    shown: list[str] = []
    original = sandbox_page.QMessageBox.warning
    sandbox_page.QMessageBox.warning = staticmethod(lambda _p, _t, text: shown.append(text))
    try:
        dlg._name.setText("smoke-b")
        dlg._mounts.setPlainText("relative/path")
        dlg._on_accept()
        refused = dlg.saved is None and len(shown) == 1 and shown[0].startswith("Extra mounts:")
        dlg._mounts.setPlainText("/srv/games")
        shown_base = dlg._port.value()
        dlg._on_accept()
    finally:
        sandbox_page.QMessageBox.warning = original
    disk = config.AppConfig.load().get("smoke-b")
    config.update(lambda c: [c.remove(n) for n in ("smoke-a", "smoke-b")])
    if not refused:
        print(f"gui smoke: FAILED (profile dialog accepted a bad mount: {shown})")
        return False
    if (dlg.saved is None or disk is None or disk.extra_mounts != ["/srv/games"]
            or disk.sunshine_port_base != shown_base):
        print(f"gui smoke: FAILED (profile dialog did not save: {dlg.saved}, {shown})")
        return False
    return True


def games_fixture(root: Path) -> tuple[config.GameEntry, config.SessionConfig,
                                         config.AppConfig]:
    """A sandbox "deck" with one umu game (one save pair, open conflict in
    its vault) and one game whose start file is gone, below ``root``.

    The caller points ``config.SAVES_ROOT`` at a folder below ``root``
    first: the vault is written there, never into the real data dir.
    """
    import json

    (root / "Games/Free Game").mkdir(parents=True)
    (root / "Games/Free Game/free.exe").write_bytes(b"x" * 64)
    (root / "Games/Other/bin").mkdir(parents=True)
    (root / "Games/Other/bin/other.exe").write_bytes(b"x")
    g = config.GameEntry(
        id="free-game", name="Free Game", kind="umu",
        target=str(root / "Games/Free Game/free.exe"), args="-windowed",
        prefix=str(root / "pfx"), env={"GAMEID": "umu-0"},
        mounts=[str(root / "saves") + ":rw"], host_lock="[f]ree[.]exe",
        art={"icon": str(root / "icon.png")},
        saves=[config.SavePair(host=str(root / "host-saves"),
                               sandbox="${SANDBOX_HOME}/.local/share/FreeGame")])
    sc = config.SessionConfig(name="deck", home=str(root / "home"), games=[
        g, config.GameEntry(id="gone", name="Gone", target="/nowhere/x.exe")])
    cfg = config.AppConfig(sessions=[sc, config.SessionConfig(name="other")],
                           game_dirs=[str(root / "Games")],
                           sessions_home_root=str(root / "homes"))

    vault = config.saves_vault("deck", "free-game")
    now = time.time()
    names = ("20261213T214100Z-host-sync", "20261214T170200Z-host-conflict",
             "20261214T171000Z-sandbox-conflict")
    for name in names:
        (vault / "snapshots" / name / "0").mkdir(parents=True)
        (vault / "snapshots" / name / "0/slot1.sav").write_bytes(b"save")
    (vault / "pairs.json").write_text(json.dumps([{
        "host": "/run/podstage-saves/free-game/0",
        "sandbox": "/home/player/.local/share/FreeGame",
        "host_real": str(root / "host-saves")}]))
    (vault / "state.json").write_text(json.dumps({"last_sync": now, "pairs": {"0": {
        "status": "conflict", "identity": [str(root / "host-saves"),
                                           "/home/player/.local/share/FreeGame"],
        "conflict": {"host_snapshot": names[1], "sandbox_snapshot": names[2],
                     "host_mtime": now - 480, "sandbox_mtime": now}}}}))
    return g, sc, cfg


def check_games_page() -> bool:
    """Games page: the editor hands back what it was given (save pair
    included), an open save conflict shows in the editor and on the cover,
    a broken pair blocks Save, the save folder scan fills a pair, a refused
    save action surfaces its message, the scan dialog lists a fake game
    folder, and the lock dialog builds.

    PS_SMOKE_SHOTS=<dir> also saves the rendered page and dialogs there.
    """
    root = Path(tempfile.mkdtemp(prefix="podstage-gui-games-"))
    atexit.register(shutil.rmtree, root, True)
    saved_root, saved_own = config.SAVES_ROOT, config.OWN_ROOT
    config.SAVES_ROOT = root / "vaults"
    config.OWN_ROOT = root / "own"
    try:
        return _check_games_page(root)
    finally:
        config.SAVES_ROOT, config.OWN_ROOT = saved_root, saved_own


def _check_games_page(root: Path) -> bool:
    from podstage.core import games
    from podstage.ui import theme
    from podstage.ui.pages import games_page

    g, sc, cfg = games_fixture(root)
    page = games_page.GamesPage(_FileCtx(cfg))
    page.setStyleSheet(theme.qss())
    page.resize(1200, 760)
    page.show()
    QApplication.processEvents()
    if page._grid.count() != 2:
        print(f"gui smoke: FAILED (games grid has {page._grid.count()} tiles)")
        return False
    page._grid.setCurrentRow(0)
    QApplication.processEvents()
    editor = page._editor
    back = editor.entry()
    if back.to_dict() != g.to_dict():
        print(f"gui smoke: FAILED (editor round trip {back.to_dict()} != {g.to_dict()})")
        return False
    if editor.is_dirty():
        print("gui smoke: FAILED (freshly loaded entry with a save pair is dirty)")
        return False

    # Open conflict: banner in the editor, marker on the cover (only there).
    marks = [page._grid.item(i).data(games_page.CONFLICT_ROLE)
             for i in range(page._grid.count())]
    if marks != [True, False]:
        print(f"gui smoke: FAILED (conflict markers on the covers: {marks})")
        return False
    badge = page._grid.item(0).icon().pixmap(games_page.COVER).toImage()
    if badge.pixelColor(9, 14).name() != theme.WARN:
        print(f"gui smoke: FAILED (cover marker not painted: "
              f"{badge.pixelColor(9, 14).name()})")
        return False
    if editor._conflict.isHidden() or "Saves differ" not in editor._conflict_title.text():
        print("gui smoke: FAILED (no conflict banner in the editor)")
        return False
    if editor._keep_sandbox.text() != "Keep deck" or editor._keep_host.text() != "Keep host":
        print(f"gui smoke: FAILED (keep buttons {editor._keep_host.text()!r}, "
              f"{editor._keep_sandbox.text()!r})")
        return False
    if len(editor._snapshot_names) != 3 or editor._snap_card.isHidden():
        print(f"gui smoke: FAILED (snapshot list shows {editor._snapshot_names})")
        return False

    shots = os.environ.get("PS_SMOKE_SHOTS")
    if shots:
        page.grab().save(f"{shots}/games-page.png")
        editor.grab().save(f"{shots}/games-editor.png")

    # A broken pair is named inline and blocks Save; fixing it unblocks.
    pair = editor._pair_rows[0]
    good = pair.host.text()
    pair.host.setText("relative/saves")
    QApplication.processEvents()
    if editor._save.isEnabled() or editor._save_problems.isHidden():
        print("gui smoke: FAILED (an invalid save pair leaves Save enabled)")
        return False
    if shots:
        editor.grab().save(f"{shots}/games-editor-invalid.png")
    pair.host.setText(good)
    QApplication.processEvents()
    if not editor._save.isEnabled() or not editor._save_problems.isHidden():
        print("gui smoke: FAILED (Save stays blocked after the pair was fixed)")
        return False

    if not _check_save_scan(root, page, games_page, shots):
        return False
    if not _check_save_refusal(page, games_page):
        return False

    # A host without Steam: one reason line, the scan as before.
    dlg = games_page.ScanDialog(page, page._ctx, sc, steam_root=root / "no-steam")
    _wait_pool(dlg)
    names = [dlg._table.item(r, dlg.COL_NAME).text() for r in range(dlg._table.rowCount())]
    if names != ["Free Game", "Other"]:
        print(f"gui smoke: FAILED (scan dialog rows {names})")
        return False
    if (dlg._desktop_status.isHidden()
            or dlg._desktop_status.text() != "Desktop shortcuts: no Steam login on the host"):
        print(f"gui smoke: FAILED (scan dialog host reason {dlg._desktop_status.text()!r})")
        return False
    present = dlg._table.item(0, dlg.COL_CHECK).checkState() == Qt.CheckState.Unchecked
    if not present or dlg._add.text() != "Add 1 game(s)":
        print("gui smoke: FAILED (scan dialog did not grey out the present game)")
        return False
    dlg._set_all(Qt.CheckState.Unchecked)
    if dlg._checked() or dlg._add.isEnabled():
        print("gui smoke: FAILED (scan dialog select none leaves rows checked)")
        return False
    dlg._set_all(Qt.CheckState.Checked)
    if dlg._checked() != [1] or not dlg._add.isEnabled():
        print("gui smoke: FAILED (scan dialog select all misses the usable row)")
        return False
    if shots:
        dlg.resize(900, 420)
        dlg.grab().save(f"{shots}/games-scan.png")
    if not _check_takeover(root, page, games_page, shots):
        return False
    if not _check_table_sorting(root, page, games_page):
        return False
    lock = games_page.HostLockDialog(page, [games.LockHit(g, 4242, "free.exe")],
                                     list)
    if shots:
        lock.grab().save(f"{shots}/games-lock.png")
        sc.games = []
        page._fill()
        QApplication.processEvents()
        page.grab().save(f"{shots}/games-empty.png")
    return True


TAKEOVER_APPID = 3000000001
MO2_INI = (
    "[General]\nselected_profile=@ByteArray(Default)\n"
    "[customExecutables]\nsize=2\n"
    "1\\title=Play Game\n1\\binary=Z:\\\\games\\\\Some Game\\\\game.exe\n"
    "2\\title=Example SE\n"
    "2\\binary=Z:\\\\games\\\\Some Game\\\\some_se64_loader.exe\n")


def make_fake_host(root: Path) -> tuple[Path, Path]:
    """``(steam root, modlist exe)``: a host Steam below ``root`` (the shape
    of tests/test_hostshortcuts.py) with four shortcuts: an MO2 modlist
    ready to take over, a game on Steam's own Proton, one never started on
    the desktop and a launcher that is no Windows game."""
    from podstage.core import binvdf

    steam = root / "host/Steam"
    (steam / "config").mkdir(parents=True)
    (steam / "config/loginusers.vdf").write_text(
        '"users"\n{\n\t"76561197960265729"\n\t{\n\t\t"AccountName"\t\t"x"\n'
        '\t\t"MostRecent"\t\t"1"\n\t}\n}\n')
    t = "\t" * 5
    tools = {"0": "proton_experimental", str(TAKEOVER_APPID): "GE-Proton-Example"}
    entries = "".join(f'{t}"{app}"\n{t}{{\n{t}\t"name"\t\t"{tool}"\n'
                      f'{t}\t"config"\t\t""\n{t}\t"priority"\t\t"250"\n{t}}}\n'
                      for app, tool in tools.items())
    (steam / "config/config.vdf").write_text(
        '"InstallConfigStore"\n{\n\t"Software"\n\t{\n\t\t"Valve"\n\t\t{\n'
        '\t\t\t"Steam"\n\t\t\t{\n\t\t\t\t"CompatToolMapping"\n\t\t\t\t{\n'
        f'{entries}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n')
    (steam / "compatibilitytools.d/GE-Proton-Example").mkdir(parents=True)
    for appid in (TAKEOVER_APPID, TAKEOVER_APPID + 1):
        (steam / f"steamapps/compatdata/{appid}/pfx").mkdir(parents=True)
    cfg = steam / "userdata/1/config"
    (cfg / "grid").mkdir(parents=True)

    modlist = root / "host/mods/ExampleList"
    (modlist / "profiles/Default").mkdir(parents=True)
    (modlist / "ModOrganizer.exe").write_bytes(b"MZ")
    (modlist / "ModOrganizer.ini").write_text(MO2_INI)
    (modlist / "profiles/Default/settings.ini").write_text("[General]\nLocalSettings=true\n")
    (modlist / "profiles/Default/gameprefs.ini").write_text("")
    for rel in ("Games/Some Game/game.exe", "Games/Old Game/old.exe"):
        (root / "host" / rel).parent.mkdir(parents=True)
        (root / "host" / rel).write_bytes(b"MZ")

    def record(appid: int, name: str, exe: Path, options: str = "") -> dict:
        return {"appid": appid, "AppName": name, "Exe": f'"{exe}"',
                "StartDir": f'"{exe.parent}/"', "icon": "",
                "LaunchOptions": options, "FlatpakAppID": ""}

    records = [
        record(TAKEOVER_APPID + 2, "Old Game", root / "host/Games/Old Game/old.exe"),
        record(TAKEOVER_APPID + 1, "Some Game", root / "host/Games/Some Game/game.exe"),
        record(TAKEOVER_APPID, "Example Modlist", modlist / "ModOrganizer.exe",
               'mangohud %command% "moshortcut://:Play Game"'),
        {"appid": TAKEOVER_APPID + 3, "AppName": "Launcher", "Exe": "/usr/bin/true"},
    ]
    (cfg / "shortcuts.vdf").write_bytes(binvdf.dumps(
        {"shortcuts": {str(i): r for i, r in enumerate(records)}}))
    return steam, modlist / "ModOrganizer.exe"


def _wait_pool(dlg) -> None:
    """Run the dialog's workers to the end, results delivered."""
    for _ in range(3):
        for worker in list(dlg._pool):
            worker.wait(10000)
        QApplication.processEvents()


def _names(table, col=0) -> list[str]:
    return [table.item(r, col).text() for r in range(table.rowCount())]


def check_sandbox_sorting() -> bool:
    """Sandbox table: sizes sort as numbers, the selected row maps to its
    profile whatever the order, a size update keeps the cells aligned."""
    cfg = config.AppConfig(sessions=[
        config.SessionConfig(name="alpha", sunshine_port_base=50000),
        config.SessionConfig(name="beta", sunshine_port_base=9000),
        config.SessionConfig(name="gamma", sunshine_port_base=20000),
    ])
    page = SandboxPage(_StubCtx(cfg))
    page.refresh()
    table = page._table
    if _names(table, COL["name"]) != ["alpha", "beta", "gamma"]:
        print("gui smoke: FAILED (sandbox table lost its initial order)")
        return False
    page._sizes.update({"alpha": 9 * 1024, "beta": 100 * 1024 ** 2, "gamma": 2 * 1024 ** 2})
    page._overlay_sizes.update({"alpha": 1, "beta": 1, "gamma": 1})
    table.sortByColumn(COL["port"], Qt.SortOrder.AscendingOrder)
    if _names(table, COL["name"]) != ["beta", "gamma", "alpha"]:
        print(f"gui smoke: FAILED (ports sort as text: {_names(table, COL['name'])})")
        return False
    table.selectRow(0)
    if page._selected().name != "beta":
        print("gui smoke: FAILED (sandbox selection does not follow the sort)")
        return False
    table.sortByColumn(COL["size"], Qt.SortOrder.DescendingOrder)
    page._on_sizes_done(True, "sizes")
    if _names(table, COL["name"]) != ["beta", "gamma", "alpha"]:
        print(f"gui smoke: FAILED (sizes sort as text: {_names(table, COL['name'])})")
        return False
    if page._selected().name != "beta":
        print("gui smoke: FAILED (selected sandbox lost after a size update)")
        return False
    page.refresh()
    if page._selected() is None or page._selected().name != "beta":
        print("gui smoke: FAILED (refresh lost the selected sandbox under a sort)")
        return False
    return True


def _check_table_sorting(root: Path, page, games_page) -> bool:
    """Header sort of the dialog tables: the picked item stays the clicked
    row, the saved order is independent of the view order."""
    from podstage.ui import tables
    from podstage.ui.pages.takeover import TakeoverDialog

    editor, sc = page._editor, page._current()
    steam = root / "host/Steam"

    # Takeover dialog: initial order kept, then sorted both ways.
    dlg = TakeoverDialog(editor, sc, "", steam_root=steam)
    _wait_pool(dlg)
    tab = dlg._table
    first = _names(tab, dlg.COL_NAME)
    if first != [it.name for it in dlg._items]:
        print(f"gui smoke: FAILED (takeover dialog initial order {first})")
        return False
    for order in (Qt.SortOrder.DescendingOrder, Qt.SortOrder.AscendingOrder):
        tab.sortByColumn(dlg.COL_NAME, order)
        names = _names(tab, dlg.COL_NAME)
        if names != sorted(first, key=str.casefold, reverse=order == Qt.SortOrder.DescendingOrder):
            print(f"gui smoke: FAILED (takeover dialog sort {order}: {names})")
            return False
        for r in range(tab.rowCount()):
            tab.selectRow(r)
            _wait_pool(dlg)
            picked = dlg._built.shortcut.name if dlg._built else None
            if picked != names[r]:
                print(f"gui smoke: FAILED (takeover row {r} {names[r]!r} picked {picked!r})")
                return False
    dlg.deleteLater()

    # Folder scan dialog.
    cfg = page._ctx.config
    saved_dirs = cfg.game_dirs
    cfg.game_dirs = [str(root / "host/mods"), str(root / "host/Games")]
    try:
        scan = games_page.ScanDialog(page, page._ctx, sc, steam_root=steam)
        _wait_pool(scan)
        tab = scan._table
        n = tab.rowCount()
        initial = _names(tab, scan.COL_NAME)
        if n < 2:
            print(f"gui smoke: FAILED (scan dialog shows {n} rows)")
            return False
        for col in (scan.COL_NAME, scan.COL_START, scan.COL_KIND, scan.COL_CHECK):
            for order in (Qt.SortOrder.AscendingOrder, Qt.SortOrder.DescendingOrder):
                tab.sortByColumn(col, order)
                QApplication.processEvents()
                if sorted(_names(tab, scan.COL_NAME)) != sorted(initial):
                    print(f"gui smoke: FAILED (scan rows changed by sorting column {col})")
                    return False
                for r in range(n):
                    i = tables.index_at(tab, r)
                    s, sh = scan._rows[i], scan._row_sh[i]
                    labels = {scan._start_label(s, c.path) for c in scan._start_candidates(
                        s, sh if scan._row_ready[i] else None)}
                    start = games_page._combo(tab, r, scan.COL_START).currentText()
                    if (tab.item(r, scan.COL_NAME).text() not in (s.name, getattr(sh, "name", s.name))
                            or (labels and start not in labels)):
                        print(f"gui smoke: FAILED (scan row {r} no longer matches item {i} "
                              f"after sorting column {col})")
                        return False
        tab.sortByColumn(scan.COL_NAME, Qt.SortOrder.DescendingOrder)
        scan._set_all(Qt.CheckState.Unchecked)
        usable = [r for r in range(n)
                  if tab.item(r, scan.COL_CHECK).flags() & Qt.ItemFlag.ItemIsUserCheckable]
        if not usable:
            print("gui smoke: FAILED (scan dialog has no usable row)")
            return False
        top = usable[0]
        tab.item(top, scan.COL_CHECK).setCheckState(Qt.CheckState.Checked)
        if scan._checked() != [tables.index_at(tab, top)]:
            print(f"gui smoke: FAILED (scan checked {scan._checked()}, row {top})")
            return False
        scan.reject()
    finally:
        cfg.game_dirs = saved_dirs

    # Editor tables: saved order follows loading and adding, not the view.
    editor._env.setRowCount(0)
    editor._add_env_row("BETA", "2")
    editor._add_env_row("ALPHA", "1")
    editor._env.sortByColumn(0, Qt.SortOrder.AscendingOrder)
    if _names(editor._env) != ["ALPHA", "BETA"] or list(editor.entry().env) != ["BETA", "ALPHA"]:
        print(f"gui smoke: FAILED (env sort {_names(editor._env)}, saved "
              f"{list(editor.entry().env)})")
        return False
    editor._add_env_row("GAMMA", "3", edit=True)
    cur = editor._env.currentRow()
    if cur < 0 or editor._env.item(cur, 0).text() != "GAMMA":
        print("gui smoke: FAILED (a new env row is not selected)")
        return False
    if list(editor.entry().env) != ["BETA", "ALPHA", "GAMMA"]:
        print(f"gui smoke: FAILED (env saved order {list(editor.entry().env)})")
        return False
    from PyQt6.QtTest import QTest
    from PyQt6.QtWidgets import QAbstractItemView
    editing = editor._env.state() == QAbstractItemView.State.EditingState
    if editor._env.isSortingEnabled() == editing:
        print(f"gui smoke: FAILED (env sorting {editor._env.isSortingEnabled()} "
              f"while editing={editing})")
        return False
    if editing:
        QTest.keyClick(QApplication.focusWidget(), Qt.Key.Key_Escape)
        QApplication.processEvents()
    if not editor._env.isSortingEnabled():
        print("gui smoke: FAILED (env sorting stays off after the edit)")
        return False

    picks = []
    for name in ("zzz-dir", "aaa-dir"):
        d = root / name
        d.mkdir(exist_ok=True)
        picks.append(str(d))
    real_pick = games_page.QFileDialog.getExistingDirectory
    seq = iter(picks)
    games_page.QFileDialog.getExistingDirectory = staticmethod(lambda *a, **k: next(seq))
    try:
        editor._on_add_folder()
        editor._folders.sortByColumn(0, Qt.SortOrder.AscendingOrder)
        editor._on_add_folder()
    finally:
        games_page.QFileDialog.getExistingDirectory = real_pick
    cur = editor._folders.currentRow()
    if cur < 0 or not editor._folders.item(cur, 0).text().endswith("aaa-dir"):
        print("gui smoke: FAILED (a new folder row is not selected)")
        return False
    mounts = editor.entry().mounts
    if [Path(m).name for m in mounts[-2:]] != ["zzz-dir", "aaa-dir"]:
        print(f"gui smoke: FAILED (folder saved order {mounts})")
        return False
    return True


def _check_takeover(root: Path, page, games_page, shots) -> bool:
    """Takeover dialog on a fake host: the shortcut of the editor's start
    file first, states named, only a ready row can be taken; the fill shows
    Starts and Shared prefix, survives Save and a reload, the official
    Proton question refuses without filling on No, Detach (still shown on
    another kind) clears the prefix and the desktop appid.
    QMessageBox.question is stubbed: a modal box would block."""
    from podstage.ui.pages.takeover import TakeoverDialog

    steam, exe = make_fake_host(root)
    page._on_add()
    QApplication.processEvents()
    editor = page._editor
    if not editor._own.isHidden():
        print("gui smoke: FAILED (own copies card on a new entry without a live folder)")
        return False
    editor._target.setText(str(exe))
    sc = page._current()
    dlg = TakeoverDialog(editor, sc, str(exe), steam_root=steam)
    _wait_pool(dlg)
    rows = [(dlg._table.item(r, dlg.COL_NAME).text(),
             dlg._table.item(r, dlg.COL_STATE).text())
            for r in range(dlg._table.rowCount())]
    want = [("Example Modlist", "ready"), ("Old Game", "never started on the desktop"),
            ("Some Game", "ready, needs library_rw")]
    if rows != want:
        print(f"gui smoke: FAILED (takeover dialog rows {rows})")
        return False
    if dlg._footer.text() != "1 other shortcut is not a Windows game.":
        print(f"gui smoke: FAILED (takeover footer {dlg._footer.text()!r})")
        return False
    detail = dlg._detail.text()
    if (not detail.startswith("Fills: name") or 'direct start "Play Game"' not in detail
            or "Not taken over: mangohud" not in detail or not dlg._take.isEnabled()):
        print(f"gui smoke: FAILED (takeover detail {detail!r})")
        return False
    if shots:
        dlg.resize(860, 520)
        dlg.grab().save(f"{shots}/takeover-dialog.png")
        print(f"gui smoke: saved {shots}/takeover-dialog.png")
    dlg._table.selectRow(1)
    _wait_pool(dlg)
    if dlg._take.isEnabled() or not dlg._detail.text().startswith("Not possible"):
        print("gui smoke: FAILED (a never started shortcut can be taken over)")
        return False
    dlg._table.selectRow(2)
    _wait_pool(dlg)
    official = dlg._built
    dlg._table.selectRow(0)
    _wait_pool(dlg)
    dlg._on_take()
    t = dlg.result_takeover
    if t is None or official is None or not official.needs_library_rw:
        print("gui smoke: FAILED (takeover dialog gave no result)")
        return False

    answers: list = []
    real_question = games_page.QMessageBox.question
    games_page.QMessageBox.question = staticmethod(lambda *a, **k: answers.pop(0))
    try:
        answers.append(games_page.QMessageBox.StandardButton.No)
        if editor.apply_takeover(official) or editor._takeover_note.isHidden():
            print("gui smoke: FAILED (declined library_rw still filled the editor)")
            return False
        if editor.entry().shared_prefix or editor.library_rw_pending:
            print("gui smoke: FAILED (declined library_rw left a shared prefix)")
            return False
        editor.apply_takeover(t)
        QApplication.processEvents()
        if shots:
            editor.grab().save(f"{shots}/takeover-filled.png")
        # Not saved yet: no id, so no copy to edit or reset.
        unsaved = _own_rows(editor._own)
        if (editor._own.isHidden() or len(unsaved) != 1
                or unsaved[0][1:] != ("not copied yet", False, False)):
            print(f"gui smoke: FAILED (own copies of the unsaved takeover {unsaved})")
            return False
        starts = [editor._starts.itemText(i) for i in range(editor._starts.count())]
        if (editor._starts.isHidden() or editor._shared_row.isHidden()
                or starts != ["Play Game", "Example SE", "MO2 window"]
                or editor._starts.currentText() != "Play Game"):
            print(f"gui smoke: FAILED (filled editor: starts {starts}, shared row "
                  f"hidden {editor._shared_row.isHidden()})")
            return False
        editor._starts.setCurrentIndex(1)
        editor._starts.activated.emit(1)
        if editor._args.text() != '"moshortcut://:Example SE"':
            print(f"gui smoke: FAILED (Starts set the arguments {editor._args.text()!r})")
            return False
        editor._save.click()
        QApplication.processEvents()
        g = sc.game(editor._entry.id)
        if (g is None or g.desktop_appid != TAKEOVER_APPID or not g.shared_prefix
                or [Path(f).name for f in g.own_files] != ["gameprefs.ini"]):
            print(f"gui smoke: FAILED (saved takeover {g})")
            return False
        page._grid.setCurrentRow(0)     # another entry in between: no rows carried
        QApplication.processEvents()
        page._open_editor(g, is_new=False)
        QApplication.processEvents()
        if editor.entry().to_dict() != g.to_dict() or editor.is_dirty():
            print(f"gui smoke: FAILED (taken-over round trip {editor.entry().to_dict()} "
                  f"!= {g.to_dict()})")
            return False
        if not _check_prefix_row(editor, games_page, writable_line=False):
            return False
        if shots:
            editor.grab().save(f"{shots}/takeover-editor.png")
            print(f"gui smoke: saved {shots}/takeover-editor.png")
        if not _check_shared_captions(page, games_page, editor, g, shots):
            return False
        if not _check_own_copies(root, page, editor, answers, shots):
            return False
        g = sc.game(g.id)
        # A ":rw" line for the prefix that the entry already has stays (no
        # dirty load) until Detach, which takes it along.
        listed = config.GameEntry.from_dict(g.to_dict())
        listed.mounts = [*g.mounts, g.shared_prefix + ":rw"]
        editor.load(listed, Path(sc.home_dir()), "", False, sandbox_name=sc.name, sc=sc)
        QApplication.processEvents()
        if editor.entry().to_dict() != listed.to_dict() or editor.is_dirty():
            print(f"gui smoke: FAILED (listed prefix line round trip "
                  f"{editor.entry().mounts} != {listed.mounts})")
            return False
        if not _check_prefix_row(editor, games_page, writable_line=True):
            return False
        # Another kind: Save refuses the shared prefix, Detach stays there.
        editor._kind_btns["umu"].click()
        QApplication.processEvents()
        if editor._shared_row.isHidden():
            print("gui smoke: FAILED (Detach hidden after a kind change)")
            return False
        answers.append(games_page.QMessageBox.StandardButton.Yes)
        editor._on_detach()
        if (not editor._shared_row.isHidden() or editor.entry().shared_prefix
                or editor.entry().desktop_appid):
            print("gui smoke: FAILED (Detach kept the shared prefix or the "
                  "desktop appid)")
            return False
        editor._kind_btns["proton"].click()
        QApplication.processEvents()
        if editor.entry().mounts != g.mounts:
            print(f"gui smoke: FAILED (Detach left mounts {editor.entry().mounts})")
            return False
        answers.append(games_page.QMessageBox.StandardButton.Yes)
        if not editor.apply_takeover(official) or not editor.library_rw_pending:
            print("gui smoke: FAILED (accepted library_rw not pending)")
            return False
        answers.append(games_page.QMessageBox.StandardButton.Yes)
        editor._on_detach()
        if editor.library_rw_pending:
            print("gui smoke: FAILED (Detach kept the library_rw switch)")
            return False
    finally:
        games_page.QMessageBox.question = real_question
    if not _check_copy_refusal(page, games_page, official):
        return False
    page._on_removed(sc.game(g.id))
    if sc.game(g.id) is not None or config.own_game_dir(sc.name, g.id).exists():
        print("gui smoke: FAILED (Remove left the game or its own copies)")
        return False
    if not _check_scan_takeover(root, page, games_page, steam, shots):
        return False
    page._fill()
    return True


def _check_scan_takeover(root: Path, page, games_page, steam: Path, shots) -> bool:
    """Folder scan over the fake host's game folders into a fresh sandbox.
    QMessageBox.question and the summary's exec() are stubbed: a modal
    dialog would block."""
    from podstage.ui.pages.takeover import TakeoverSummaryDialog

    cfg = page._ctx.config
    sc = config.SessionConfig(name="scan", home=str(root / "scan-home"))
    dirs = cfg.game_dirs
    cfg.sessions.append(sc)
    cfg.game_dirs = [str(root / "host/mods"), str(root / "host/Games")]
    page._ctx.save()  # the scan add writes through the actions, on the file
    answers: list = []
    verdicts: list[int] = []
    shown: list[list] = []

    class Summary(TakeoverSummaryDialog):
        def __init__(self, parent, items):
            super().__init__(parent, items)
            shown.append(items)

        def exec(self):
            if shots and len(shown) == 1:
                self.grab().save(f"{shots}/takeover-summary.png")
                print(f"gui smoke: saved {shots}/takeover-summary.png")
            return verdicts.pop(0)

    warned: list[str] = []
    real_question = games_page.QMessageBox.question
    real_warn = games_page.QMessageBox.warning
    games_page.QMessageBox.question = staticmethod(lambda *a, **k: answers.pop(0))
    # A refused validation must fail the smoke, not hang it in a modal box.
    games_page.QMessageBox.warning = staticmethod(
        lambda _parent, _title, text, *a, **k: warned.append(text))
    games_page.TakeoverSummaryDialog = Summary
    try:
        if not _scan_takeover_steps(page, games_page, sc, steam, answers, verdicts,
                                    shown, shots):
            return False
        if warned:
            print(f"gui smoke: FAILED (scan add refused: {warned})")
            return False
        return True
    finally:
        games_page.QMessageBox.question = real_question
        games_page.QMessageBox.warning = real_warn
        games_page.TakeoverSummaryDialog = TakeoverSummaryDialog
        cfg = page._ctx.config
        cfg.sessions = [x for x in cfg.sessions if x.name != sc.name]
        cfg.game_dirs = dirs
        page._ctx.save()


def _scan_rows(dlg) -> dict[str, tuple[bool, str, str, bool]]:
    """``{name: (checked, note, start file, kind editable)}`` per scan row."""
    from podstage.ui.pages import games_page

    out = {}
    for r in range(dlg._table.rowCount()):
        out[dlg._table.item(r, dlg.COL_NAME).text()] = (
            dlg._table.item(r, dlg.COL_CHECK).checkState() == Qt.CheckState.Checked,
            dlg._table.item(r, dlg.COL_HINT).text(),
            games_page._combo(dlg._table, r, dlg.COL_START).currentText(),
            games_page._combo(dlg._table, r, dlg.COL_KIND).isEnabled())
    return out


def _scan_takeover_steps(page, games_page, sc, steam, answers, verdicts, shown,
                         shots) -> bool:
    """Matched rows start with the shortcut's exe under its name, the never
    started one unchecked. No to the library_rw question unchecks that row
    and adds nothing; the summary's Cancel adds nothing; Take over adds the
    takeover and the picked refused row as a plain entry. Yes switches the
    sandbox to library_rw with the add."""
    from podstage.core import gamescan
    from podstage.ui.pages.takeover import TakeoverSummaryDialog

    Yes, No = (games_page.QMessageBox.StandardButton.Yes,
               games_page.QMessageBox.StandardButton.No)
    (steam.parent / "Games/Some Game/editor.exe").write_bytes(b"MZ")
    dlg = games_page.ScanDialog(page, page._ctx, sc, steam_root=steam)
    _wait_pool(dlg)
    rows = _scan_rows(dlg)
    want = {
        "Example Modlist": (True, "Desktop shortcut: take over", "ModOrganizer.exe", False),
        "Old Game": (False, "Desktop shortcut: never started on the desktop",
                     "old.exe", True),
        "Some Game": (True, "Desktop shortcut: take over (needs library_rw)",
                      "game.exe", False),
    }
    if rows != want or not dlg._desktop_status.isHidden():
        print(f"gui smoke: FAILED (scan takeover rows {rows}, host reason "
              f"{dlg._desktop_status.text()!r})")
        return False
    names = list(rows)
    # Another start file makes the row a plain entry; back on the
    # shortcut's exe it takes over again.
    start = games_page._combo(dlg._table, names.index("Some Game"), dlg.COL_START)
    start.setCurrentIndex(1)
    plain = _scan_rows(dlg)["Some Game"]
    start.setCurrentIndex(0)
    if plain[1:] != ("1 more exe", "editor.exe", True) or _scan_rows(dlg) != want:
        print(f"gui smoke: FAILED (scan row off the shortcut's exe {plain})")
        return False
    if shots:
        dlg.resize(900, 420)
        dlg.grab().save(f"{shots}/games-scan-takeover.png")
        print(f"gui smoke: saved {shots}/games-scan-takeover.png")

    answers.append(No)
    dlg._on_add()
    _wait_pool(dlg)
    rows = _scan_rows(dlg)
    dropped = rows["Some Game"]
    if (shown or dlg.added or dlg.result() or dropped[0] or not dropped[1].startswith(
            "Not taken over: an overlay sandbox")):
        print(f"gui smoke: FAILED (No to library_rw: summary {len(shown)}, "
              f"added {dlg.added}, row {dropped})")
        return False

    dlg._table.item(names.index("Old Game"), dlg.COL_CHECK).setCheckState(
        Qt.CheckState.Checked)
    verdicts.append(0)
    dlg._on_add()
    _wait_pool(dlg)
    if ([[t.entry.name for t in items] for items in shown] != [["Example Modlist"]]
            or dlg.added or dlg.result()):
        print(f"gui smoke: FAILED (summary Cancel: shown {len(shown)}, added {dlg.added})")
        return False
    t = shown[0][0]
    lines = TakeoverSummaryDialog.lines(t, t.entry)
    modlist = gamescan.home_relative(steam.parent / "mods/ExampleList")
    want_lines = [
        f"Shared with the desktop: folder {modlist}, prefix {t.entry.shared_prefix}",
        "Compat tool: GE-Proton-Example  Starts: Play Game (through MO2)",
        "Own copy in this sandbox: gameprefs.ini"]
    if lines != want_lines:
        print(f"gui smoke: FAILED (summary lines {lines})")
        return False

    verdicts.append(1)
    dlg._on_add()
    _wait_pool(dlg)
    added = [(g.name, g.desktop_appid, g.kind) for g in dlg.added]
    if (added != [("Example Modlist", TAKEOVER_APPID, "proton"), ("Old Game", 0, "proton")]
            or not dlg.result() or dlg.library_rw):
        print(f"gui smoke: FAILED (scan takeover added {added}, library_rw "
              f"{dlg.library_rw})")
        return False
    page.add_scanned(sc, dlg.added, dlg.library_rw)
    if sc.library_rw or [g.name for g in sc.games] != ["Example Modlist", "Old Game"]:
        print(f"gui smoke: FAILED (scan add stored {[g.name for g in sc.games]})")
        return False

    dlg = games_page.ScanDialog(page, page._ctx, sc, steam_root=steam)
    _wait_pool(dlg)
    picked = [n for n, row in _scan_rows(dlg).items() if row[0]]
    answers.append(Yes)
    verdicts.append(1)
    dlg._on_add()
    _wait_pool(dlg)
    added = [(g.name, g.desktop_appid) for g in dlg.added]
    if picked != ["Some Game"] or added != [("Some Game", TAKEOVER_APPID + 1)]:
        print(f"gui smoke: FAILED (library_rw scan add: picked {picked}, added {added})")
        return False
    page.add_scanned(sc, dlg.added, dlg.library_rw)
    if not sc.library_rw or len(sc.games) != 3:
        print("gui smoke: FAILED (Yes to library_rw did not switch the sandbox)")
        return False
    return True


def _own_rows(card) -> list[tuple[str, str, bool, bool]]:
    """``(path, state, Edit enabled, Reset enabled)`` per own copies row."""
    from PyQt6.QtWidgets import QPushButton

    out = []
    for i in range(card._rows.count()):
        row = card._rows.itemAt(i).widget()
        labels = row.findChildren(QLabel)
        buttons = {b.text(): b for b in row.findChildren(QPushButton)}
        out.append((labels[0]._full, labels[1].text(),
                    buttons["Edit"].isEnabled(),
                    buttons["Reset from desktop"].isEnabled()))
    return out


def _check_shared_captions(page, games_page, editor, g, shots) -> bool:
    """A taken-over entry: the Desktop badge on its cover only, below the
    conflict badge when both show; save controls disabled with the shared
    prefix caption, the lock card's fixed line."""
    from podstage.ui import theme

    page._fill()    # the stub ctx's save() emits no config_changed
    items = [page._grid.item(i) for i in range(page._grid.count())]
    marked = [it.data(Qt.ItemDataRole.UserRole) for it in items
              if it.data(games_page.DESKTOP_ROLE)]
    if marked != [g.id]:
        print(f"gui smoke: FAILED (Desktop badge on covers {marked})")
        return False
    tile = next(it for it in items if it.data(games_page.DESKTOP_ROLE))
    painted = tile.icon().pixmap(games_page.COVER).toImage().pixelColor(9, 14).name()
    if painted != theme.ACCENT:
        print(f"gui smoke: FAILED (Desktop badge not painted: {painted})")
        return False
    both = games_page.mark_cover(games_page.cover_pixmap("x", None), True, True).toImage()
    column = {both.pixelColor(9, y).name() for y in range(6, 60)}
    if both.pixelColor(9, 14).name() != theme.WARN or theme.ACCENT not in column:
        print("gui smoke: FAILED (conflict and Desktop badges do not stack)")
        return False
    if shots:
        both.save(f"{shots}/cover-badges.png")
    if shots:
        page.grab().save(f"{shots}/games-page-takeover.png")
    if (editor._find_saves.isEnabled() or editor._add_pair_btn.isEnabled()
            or editor._saves_shared.isHidden() or not editor._saves_note.isHidden()
            or editor._lock_note.isHidden()):
        print("gui smoke: FAILED (saves and lock cards of a shared prefix entry)")
        return False
    return True


def _check_own_copies(root: Path, page, editor, answers: list, shots) -> bool:
    """Own copies card of the saved takeover: Reset makes the copy, Add file
    rejects a file outside a live folder with the core text and a listed
    one, takes one inside (Edit and Reset off until saved), x removes the
    row and Save deletes the copy, a link on the desktop is named. Edit is
    never clicked: it opens a real application. QMessageBox.question answers come from ``answers``
    (stubbed by the caller)."""
    from podstage.core import games
    from podstage.ui.pages import takeover as takeover_ui

    card = editor._own
    modlist = root / "host/mods/ExampleList"
    prefs = str(modlist / "profiles/Default/gameprefs.ini")
    rows = _own_rows(card)
    if card.isHidden() or rows != [("profiles/Default/gameprefs.ini",
                                    "not copied yet", True, True)]:
        print(f"gui smoke: FAILED (own copies rows {rows})")
        return False
    sc = page._current()
    g = sc.game(editor._entry.id)
    copy = config.own_copy_path(sc.name, g.id, prefs)
    answers.append(takeover_ui.QMessageBox.StandardButton.Yes)
    card._on_reset(prefs)
    today = time.strftime("%Y-%m-%d")
    if not copy.is_file() or _own_rows(card)[0][1] != f"changed {today}":
        print(f"gui smoke: FAILED (Reset from desktop: {_own_rows(card)})")
        return False

    picked: list[str] = []
    warned: list[str] = []
    real_open = takeover_ui.QFileDialog.getOpenFileName
    real_warn = takeover_ui.QMessageBox.warning
    takeover_ui.QFileDialog.getOpenFileName = staticmethod(
        lambda *a, **k: (picked.pop(0), ""))
    takeover_ui.QMessageBox.warning = staticmethod(
        lambda _parent, _title, text, *a, **k: warned.append(text))
    try:
        picked.append(str(root / "host/Games/Some Game/game.exe"))
        card._on_add()
        if len(_own_rows(card)) != 1 or not any(
                "not in a folder the session shares live" in w for w in warned):
            print(f"gui smoke: FAILED (Add file outside a live folder: {warned})")
            return False
        picked.append(prefs)
        card._on_add()
        if len(_own_rows(card)) != 1 or "is listed already" not in warned[-1]:
            print(f"gui smoke: FAILED (Add file of a listed file: {warned})")
            return False
        picked.append(str(modlist / "ModOrganizer.ini"))
        card._on_add()
    finally:
        takeover_ui.QFileDialog.getOpenFileName = real_open
        takeover_ui.QMessageBox.warning = real_warn
    rows = _own_rows(card)
    if rows[1:] != [("ModOrganizer.ini", "not copied yet", False, False)]:
        print(f"gui smoke: FAILED (Add file inside the modlist: {rows})")
        return False
    QApplication.processEvents()    # new rows show through a queued call
    if shots:
        editor.grab().save(f"{shots}/own-copies-editor.png")
        print(f"gui smoke: saved {shots}/own-copies-editor.png")

    answers.append(takeover_ui.QMessageBox.StandardButton.Yes)
    card._on_drop(prefs)
    if [r[0] for r in _own_rows(card)] != ["ModOrganizer.ini"] or not copy.is_file():
        print("gui smoke: FAILED (x removed the copy before the Save)")
        return False
    editor._save.click()
    QApplication.processEvents()
    saved = sc.game(g.id)
    if copy.exists() or saved is None or [Path(games.own_file_path(f)).name
                                          for f in saved.own_files] != ["ModOrganizer.ini"]:
        print(f"gui smoke: FAILED (Save after x: copy left {copy.exists()}, "
              f"own files {saved and saved.own_files})")
        return False
    # Saved now: Edit and Reset open up; Reset leaves a copy for the
    # removal check.
    answers.append(takeover_ui.QMessageBox.StandardButton.Yes)
    editor._own._on_reset(str(modlist / "ModOrganizer.ini"))
    if _own_rows(editor._own) != [("ModOrganizer.ini", f"changed {today}", True, True)]:
        print(f"gui smoke: FAILED (saved line {_own_rows(editor._own)})")
        return False
    # A link on the desktop: the session uses the desktop file, the row says so.
    ini = modlist / "ModOrganizer.ini"
    aside = modlist / "ModOrganizer.ini.real"
    ini.rename(aside)
    ini.symlink_to(aside)
    try:
        editor._own._render_rows()
        rows = _own_rows(editor._own)
        if rows != [("ModOrganizer.ini",
                     "not applied, a link or a folder on the desktop", False, False)]:
            print(f"gui smoke: FAILED (own file that is a link: {rows})")
            return False
    finally:
        ini.unlink()
        aside.rename(ini)
        editor._own._render_rows()
    return True


def _check_prefix_row(editor, games_page, writable_line: bool) -> bool:
    """The shared prefix row says write and cannot change: core mounts it
    writable whatever the combo says."""
    for r in range(editor._folders.rowCount()):
        item = editor._folders.item(r, 0)
        if item.data(Qt.ItemDataRole.UserRole) != "prefix":
            continue
        combo = games_page._combo(editor._folders, r, 2)
        if combo.currentData() is not True or combo.isEnabled():
            print(f"gui smoke: FAILED (shared prefix row access {combo.currentText()!r}, "
                  f"enabled {combo.isEnabled()}, listed line {writable_line})")
            return False
        return True
    print("gui smoke: FAILED (no shared prefix row in the folder table)")
    return False


def _check_copy_refusal(page, games_page, official) -> bool:
    """Copy to sandbox leaves out a taken-over game on Steam's own Proton
    while the target is an overlay sandbox, and copies it into a
    library_rw one. The source is a library_rw sandbox in the throwaway
    config: the copy action reads both from the file."""
    shown: list[str] = []
    entry = official.entry

    def put(c: config.AppConfig) -> None:
        c.sessions.append(config.SessionConfig(name="rw-source", library_rw=True,
                                               games=[entry]))

    def drop(c: config.AppConfig) -> None:
        c.sessions = [x for x in c.sessions if x.name != "rw-source"]
        other = c.get("other")
        if other is not None:
            other.games, other.library_rw = [], False

    config.update(put)
    page._ctx.reload_if_changed()
    src, other = page._ctx.config.get("rw-source"), page._ctx.config.get("other")
    real_info = games_page.QMessageBox.information
    games_page.QMessageBox.information = staticmethod(
        lambda _parent, _title, text, *a, **k: shown.append(text))
    try:
        page._copy_entries(src, [entry.id], other)
        if other.games or not any("Not copied: Some Game" in t for t in shown):
            print(f"gui smoke: FAILED (overlay copy of an official Proton takeover: "
                  f"{[x.id for x in other.games]}, {shown})")
            return False
        config.update(lambda c: setattr(c.get("other"), "library_rw", True))
        page._ctx.reload_if_changed()
        page._copy_entries(src, [entry.id], other)
        if [x.desktop_appid for x in other.games] != [entry.desktop_appid]:
            print("gui smoke: FAILED (copy into a library_rw sandbox refused)")
            return False
    finally:
        games_page.QMessageBox.information = real_info
        config.update(drop)
        page._ctx.reload_if_changed()
    return True


def make_host_prefix(root: Path) -> Path:
    """A host Wine prefix with two save-like folders and Windows noise."""
    pfx = root / "hostpfx"
    user = pfx / "drive_c/users/me"
    for rel, age in (("AppData/Roaming/SomeGame", 60),
                     ("Documents/My Games/SomeGame", 3600),
                     ("AppData/Local/Microsoft/Windows", 10)):
        (user / rel).mkdir(parents=True)
        f = user / rel / "slot1.sav"
        f.write_bytes(b"save" * 8)
        t = time.time() - age
        os.utime(f, (t, t))
    (user / "AppData/Local/Empty").mkdir(parents=True)
    return pfx


def _check_save_scan(root: Path, page, games_page, shots) -> bool:
    """"Find save folder" on a host prefix: newest candidate first, defaults
    hidden, the choice fills host (real path) and sandbox (${PREFIX}) of a
    new pair."""
    from podstage.core import gamescan

    editor = page._editor
    home = Path(page._current().home_dir())
    fresh = config.GameEntry(id="some-game", name="SomeGame", kind="proton",
                             target=str(root / "Games/Free Game/free.exe"))
    empty = games_page.SaveScanDialog(editor, fresh, home, "deck", "")
    if empty._prefix.count() or empty._note.isHidden() or empty._use.isEnabled():
        print("gui smoke: FAILED (save folder scan without a prefix does not explain itself)")
        return False
    if shots:
        empty.resize(860, 420)
        empty.grab().save(f"{shots}/games-savescan-empty.png")
    pfx = make_host_prefix(root)
    dlg = games_page.SaveScanDialog(editor, editor.entry(), home, "deck", "")
    dlg.add_prefix(pfx)
    for worker in list(dlg._pool):
        worker.wait(10000)
    QApplication.processEvents()
    rows = [dlg._table.item(r, 0).text() for r in range(dlg._table.rowCount())]
    if rows != ["AppData/Roaming/SomeGame", "Documents/My Games/SomeGame"]:
        print(f"gui smoke: FAILED (save folder scan rows {rows})")
        return False
    dlg._table.selectRow(0)
    QApplication.processEvents()
    if shots:
        dlg.resize(860, 520)
        dlg.grab().save(f"{shots}/games-savescan.png")
    dlg._on_use()
    want_host = gamescan.home_relative(
        (pfx / "drive_c/users/me/AppData/Roaming/SomeGame").resolve())
    want_sandbox = "${PREFIX}/drive_c/users/steamuser/AppData/Roaming/SomeGame"
    if (dlg.host, dlg.sandbox) != (want_host, want_sandbox):
        print(f"gui smoke: FAILED (save folder scan chose {dlg.host!r}, {dlg.sandbox!r})")
        return False
    before = len(editor._pair_rows)
    editor._current_pair = None
    editor.apply_found(dlg.host, dlg.sandbox)
    QApplication.processEvents()
    new = editor._pair_rows[-1]
    if (len(editor._pair_rows) != before + 1
            or (new.host.text(), new.sandbox.text()) != (want_host, want_sandbox)):
        print("gui smoke: FAILED (the chosen save folder did not fill a new pair)")
        return False
    editor.remove_pair(new)
    QApplication.processEvents()
    return True


def _check_save_refusal(page, games_page) -> bool:
    """A refused save action shows the refusal text, nothing crashes.

    Session is stubbed: the smoke must never exec into a real container.
    """
    shown: list[str] = []

    class _RefusingSession:
        def __init__(self, sc):
            pass

        def save_command(self, game_id, action, arg=""):
            raise RuntimeError("the session is not running; start the session first")

    from podstage.core.actions import games as game_actions
    real_session, real_warning = game_actions.Session, games_page.QMessageBox.warning
    game_actions.Session = _RefusingSession
    games_page.QMessageBox.warning = staticmethod(
        lambda _parent, _title, text, *a, **k: shown.append(text))
    try:
        page._editor._sync_now.click()
        for worker in list(page._pool):
            worker.wait(10000)
        QApplication.processEvents()
    finally:
        game_actions.Session = real_session
        games_page.QMessageBox.warning = real_warning
    if not any("session is not running" in t for t in shown):
        print(f"gui smoke: FAILED (refused sync showed {shown})")
        return False
    if not page._editor._sync_now.isEnabled():
        print("gui smoke: FAILED (Sync now stays disabled after a refusal)")
        return False
    return True


def check_config_reload() -> bool:
    """Another process writes config.toml while the window runs. Its change
    must reach the window, an unreadable file must not wipe the window's
    config, and a page change saved after an outside write keeps both. Runs
    on the throwaway XDG_CONFIG_HOME."""
    ctx = AppContext()
    config.update(lambda c: c.upsert(config.SessionConfig(name="tv")))
    if not ctx.reload_if_changed() or ctx.config.get("tv") is None:
        print("gui smoke: FAILED (outside config write not picked up)")
        return False
    names = [s.name for s in ctx.config.sessions]
    good = config.CONFIG_FILE.read_text()
    config.CONFIG_FILE.write_text("sessions = [[[\n")
    if ctx.reload_if_changed() or [s.name for s in ctx.config.sessions] != names:
        print("gui smoke: FAILED (invalid config replaced the loaded one)")
        return False
    config.CONFIG_FILE.write_text(good)
    config.update(lambda c: c.upsert(config.SessionConfig(name="guest")))
    ctx.config.guide_hold_ms = 500
    ctx.save()
    disk = config.AppConfig.load()
    if (disk.get("guest") is None or disk.guide_hold_ms != 500
            or ctx.config.get("guest") is None):
        print("gui smoke: FAILED (page save dropped an outside write)")
        return False
    return True


def check_web_service_card(win, app) -> bool:
    """The Setup page carries the web service card, and the device dialog
    shows a device name as text (it is typed on the device). The invite
    and device stores go to a throwaway dir."""
    from PyQt6.QtWidgets import QFrame

    from podstage.ui.pages.setup_page import WebDevicesDialog
    from podstage.web import auth

    if win._setup_page.findChild(QFrame, "webServiceCard") is None:
        print("gui smoke: FAILED (Setup page has no webServiceCard)")
        return False
    saved = auth.WEB_DIR
    with tempfile.TemporaryDirectory(prefix="podstage-gui-smoke-web-") as tmp:
        auth.WEB_DIR = Path(tmp) / "web"
        try:
            auth.redeem(auth.create_invite()["code"], "<b>phone</b>")
            dlg = WebDevicesDialog(win, auth.create_invite(), ["http://192.0.2.10:47800"])
            texts = [label.text() for label in dlg.findChildren(QLabel)]
            if "<b>phone</b>" not in texts:
                print("gui smoke: FAILED (device dialog does not list the device)")
                return False
            dlg._revoke(auth.devices()[0])
            app.processEvents()
            texts = [label.text() for label in dlg.findChildren(QLabel)]
            if auth.devices() or "No devices signed in." not in texts:
                print("gui smoke: FAILED (revoke left the device listed)")
                return False
            dlg.deleteLater()
        finally:
            auth.WEB_DIR = saved
    return True


def main() -> int:
    from podstage.web import service

    # The window must never create the user unit; only ui.app.main does.
    unit_before = service.UNIT_FILE.exists()
    app = QApplication(sys.argv)
    if not check_sandbox_sorting():
        return 1
    if not check_sandbox_columns():
        return 1
    win = MainWindow()
    win.show()
    for row in range(win._nav.count()):
        win._nav.setCurrentRow(row)
        app.processEvents()

    # Wait for page workers — destroying a running QThread aborts the process.
    for pool in (win._session_page._pool, win._sandbox_page._pool,
                 win._setup_page._pool):
        for worker in list(pool):
            worker.wait(30000)
    app.processEvents()

    ok = not win.grab().isNull()
    if not ok:
        print("gui smoke: FAILED (empty grab)")
    ok = check_click_away_drops_focus(win) and ok
    ok = check_stepper_arrows(win) and ok
    ok = check_wheel_does_not_change_settings(win) and ok
    ok = check_build_button_ignores_backend_choice(win) and ok
    ok = check_session_card_per_backend(win) and ok
    ok = check_extra_mount_picker() and ok
    ok = check_profile_dialog_saves_through_the_action() and ok
    ok = check_backend_switch(win) and ok
    ok = check_load_card_is_host_wide(win) and ok
    ok = check_pair_dialog_names_the_announced_host(win) and ok
    ok = check_desktop_warnings(win) and ok
    ok = check_sandbox_logins(win) and ok
    ok = check_games_stream_login(win) and ok
    ok = check_games_page() and ok
    ok = check_config_reload() and ok
    ok = check_web_service_card(win, app) and ok
    if service.UNIT_FILE.exists() and not unit_before:
        print("gui smoke: FAILED (building the window created the web service unit)")
        ok = False
    if win._poll is not None:
        win._poll.stop()
        win._poll.wait(5000)
    win._logs_page.shutdown()
    print("gui smoke: ok" if ok else "gui smoke: FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
