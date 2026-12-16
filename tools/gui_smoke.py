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
import dataclasses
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
# No check may touch the live GUI's ui.lock or ui.sock.
os.environ["XDG_RUNTIME_DIR"] = os.path.join(_CFG_HOME, "run")
os.makedirs(os.environ["XDG_RUNTIME_DIR"], mode=0o700)
os.environ["PS_LANG"] = "en"

from PyQt6.QtCore import QEvent, QObject, QPoint, QPointF, Qt, pyqtSignal
from PyQt6.QtGui import QMouseEvent, QWheelEvent
from PyQt6.QtWidgets import (
    QAbstractSpinBox,
    QApplication,
    QComboBox,
    QLabel,
    QSystemTrayIcon,
)

from podstage import config
from podstage.core import backends, desktop, monitor
from podstage.ui import app as app_module
from podstage.ui.app import AppContext, MainWindow
from podstage.ui.pages.sandbox_page import COL, SandboxPage

# Before any check: no check may move a file into the real ~/Applications,
# take the real Downloads folder for a match, or start a new podstage.
desktop.APPLICATIONS = Path(_CFG_HOME) / "Applications"
desktop.downloads_dir = lambda: Path(_CFG_HOME) / "Downloads"
_SPAWNED: list = []


class _NoSpawn:
    """Stands in for QProcess in ui.app: records ``startDetached`` and
    reports ``result`` (a failed start unless a check sets otherwise)."""
    result = (False, 0)

    @staticmethod
    def startDetached(program, arguments=(), *_a):
        _SPAWNED.append((program, list(arguments)))
        return _NoSpawn.result


app_module.QProcess = _NoSpawn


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
            # thumb.png yet: the honest placeholder, not a refusal. A client
            # mode written since the start says a client launched the app.
            for started, placeholder in (
                    (time.time() + 60, "waiting for preview …"),
                    (0, ("Steam is getting ready. The first start can take several "
                         "minutes."))):
                runtime.load_state = lambda b=backend, t=started: {"client": b,
                                                                   "started": t}
                try:
                    page._update_thumbnail(True)
                finally:
                    runtime.load_state = original_state
                if page._thumb.text() != placeholder:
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
                         if "Moonlight" in w.text()), "")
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
                or "Example Modlist also runs on the desktop" not in text):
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
    original_select = page._select
    sc = config.SessionConfig(name="probe")
    page._profile = lambda: sc
    page._select = lambda name: True  # "probe" is no combo entry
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
        page._select = original_select
        page._last_error = ""
    return ok


def _hook_page_actions(sp, page, play_stub: dict):
    """Swap the session page's play module and worker launcher for stubs.
    Returns (workers, restore): workers collects (fn, done) per launched
    action, run by the check; restore puts the page back."""
    workers: list = []
    stubs = {
        "start_action": lambda pool, fn, label, done: workers.append((fn, done)),
        "play": type("_Play", (), {k: staticmethod(v) for k, v in
                                   {"needs_login": lambda sc: False,
                                    **play_stub}.items()}),
    }
    originals = {k: getattr(sp, k) for k in stubs}
    for name, value in stubs.items():
        setattr(sp, name, value)

    def restore() -> None:
        for name, value in originals.items():
            setattr(sp, name, value)
        page._pending = None
        page._last_error = ""
        page.own_stop = False

    return workers, restore


def check_start_sandbox_by_name(win) -> bool:
    """The tray starts a sandbox by name: the combo follows, the window is
    raised once before the dialog, the answer reaches play.start."""
    from podstage.core.actions import Blocker, StartRequest
    from podstage.ui.pages import session_page as sp

    page = win._session_page
    if not _seed_profiles(win, config.SessionConfig(name="a"),
                          config.SessionConfig(name="b")):
        return False
    started: list = []

    def start_check(req, cfg=None):
        return [] if req.resolution else [Blocker("resolution_needed", "x", True)]

    workers, restore = _hook_page_actions(sp, page, {
        "start_check": start_check,
        "start": lambda req, cfg=None: started.append(req)})
    revealed: list = []
    original_reveal, original_ask = page.reveal, page._ask_resolution
    page.reveal = lambda: revealed.append(1)
    page._ask_resolution = lambda name: "1920x1080@60"
    ok = True
    try:
        page._client.setCurrentIndex(page._client.findText("a"))
        page.start_sandbox("b")
        for fn, _done in workers:
            fn()
        if page._client.currentText() != "b":
            print(f"gui smoke: FAILED (combo shows {page._client.currentText()!r})")
            ok = False
        if len(revealed) != 1:
            print(f"gui smoke: FAILED (reveal called {len(revealed)}x before the dialog)")
            ok = False
        if started != [StartRequest("b", resolution="1920x1080@60")]:
            print(f"gui smoke: FAILED (play.start got {started})")
            ok = False
        page._pending = None
        # An unknown name starts nothing.
        before = len(workers)
        page.start_sandbox("nope")
        if len(workers) != before:
            print("gui smoke: FAILED (an unknown sandbox started)")
            ok = False
    finally:
        page.reveal, page._ask_resolution = original_reveal, original_ask
        restore()
    return ok


def check_stop_confirm(win) -> bool:
    """stop_sandbox(confirm=True) asks first (Cancel default) and stops only on
    Yes; a worker error reaches action_failed; own_stop is a latch that
    survives the worker and only a later session clears."""
    from podstage.core import monitor
    from podstage.ui.pages import session_page as sp

    page = win._session_page
    if win._ctx.config.get("b") is None and not _seed_profiles(
            win, config.SessionConfig(name="b")):
        return False
    stopped: list = []
    fail = {"on": False}

    def stop(name, cfg=None):
        stopped.append(name)
        if fail["on"]:
            raise RuntimeError("boom")

    workers, restore = _hook_page_actions(sp, page, {"stop": stop, "preview": lambda *a, **k: None})
    box = sp.QMessageBox
    original_question = box.question
    asked: list = []
    answer = {"v": box.StandardButton.Cancel}

    def question(parent, title, text, buttons, default):
        asked.append((text, default))
        return answer["v"]

    box.question = staticmethod(question)
    failures: list = []
    page.action_failed.connect(failures.append)
    ok = True
    try:
        page.stop_sandbox("b", confirm=True)
        if stopped or workers or page.own_stop:
            print("gui smoke: FAILED (Cancel still stopped)")
            ok = False
        if not asked or "'b'" not in asked[0][0] or asked[0][1] != box.StandardButton.Cancel:
            print(f"gui smoke: FAILED (stop question {asked})")
            ok = False
        answer["v"] = box.StandardButton.Yes
        page.stop_sandbox("b", confirm=True)
        for fn, done in workers:
            fn()
            done(True, "")
        if stopped != ["b"] or not page.own_stop or page.busy():
            print(f"gui smoke: FAILED (Yes: stopped {stopped}, own_stop {page.own_stop})")
            ok = False
        # The worker is done, the latch stays: the stopped snapshot comes
        # later and a still-running one before it must not clear it.
        page.on_snapshot(monitor.Snapshot(running=True))
        page.on_snapshot(monitor.Snapshot(running=False))
        if not page.own_stop:
            print("gui smoke: FAILED (own_stop cleared before the tray saw stopped)")
            ok = False
        page.on_snapshot(monitor.Snapshot(running=True))
        if page.own_stop:
            print("gui smoke: FAILED (a new session left own_stop set)")
            ok = False
        # A failing stop reports and releases the latch.
        workers.clear()
        fail["on"] = True
        page.stop_sandbox("b")
        for fn, done in workers:
            try:
                fn()
            except RuntimeError as e:
                done(False, str(e))
        if failures != ["boom"] or page.own_stop:
            print(f"gui smoke: FAILED (failed stop: signal {failures}, "
                  f"own_stop {page.own_stop})")
            ok = False
    finally:
        box.question = original_question
        page.action_failed.disconnect(failures.append)
        restore()
        page.on_snapshot(monitor.Snapshot(running=False))
    return ok


def _login_setup(tmp: Path, tray: bool):
    """A Setup page over a stub config, autostart/menu files in ``tmp`` and a
    fake launcher via APPIMAGE; returns (page, restore)."""
    from podstage.core import desktop
    from podstage.ui.pages.setup_page import SetupPage

    launcher = tmp / "podstage.AppImage"
    launcher.write_text("")
    saved = (desktop.AUTOSTART_FILE, desktop.MENU_DIR, desktop.MENU_FILE,
             desktop.ICON_DEST, os.environ.get("APPIMAGE"))
    desktop.AUTOSTART_FILE = tmp / "autostart/podstage.desktop"
    desktop.MENU_DIR = tmp / "applications"
    desktop.MENU_FILE = desktop.MENU_DIR / "podstage.desktop"
    desktop.ICON_DEST = tmp / "icons/podstage.svg"
    os.environ["APPIMAGE"] = str(launcher)

    def restore() -> None:
        (desktop.AUTOSTART_FILE, desktop.MENU_DIR, desktop.MENU_FILE,
         desktop.ICON_DEST) = saved[:4]
        if saved[4] is None:
            os.environ.pop("APPIMAGE", None)
        else:
            os.environ["APPIMAGE"] = saved[4]

    page = SetupPage(_StubCtx(config.AppConfig()), tray_available=lambda: tray)
    _wait_pool(page)
    return page, restore


def check_at_login() -> bool:
    """The At login combo writes the autostart entry (off/tray/window); a
    desktop without a tray disables the tray entry and says why; a missing
    launcher is reported, not raised. Offscreen has no tray, so the tray
    case injects one."""
    from podstage.core import desktop

    ok = True
    with tempfile.TemporaryDirectory(prefix="podstage-gui-smoke-login-") as tmp:
        page, restore = _login_setup(Path(tmp), True)
        try:
            combo = page._login
            for mode in ("tray", "window", "off"):
                combo.setCurrentIndex(combo.findData(mode))
                combo.activated.emit(combo.currentIndex())
                if desktop.autostart_mode() != mode:
                    print(f"gui smoke: FAILED (At login {mode}: file state "
                          f"{desktop.autostart_mode()})")
                    ok = False
            page.sync_login()
            if combo.currentData() != "off":
                print("gui smoke: FAILED (combo does not show the file state)")
                ok = False
            desktop.autostart_enable(tray=True)
            page.sync_login()
            if combo.currentData() != "tray":
                print("gui smoke: FAILED (combo ignores an existing tray entry)")
                ok = False
            os.environ["APPIMAGE"] = str(Path(tmp) / "gone")
            combo.setCurrentIndex(combo.findData("window"))
            combo.activated.emit(combo.currentIndex())
            if ("At login" not in page._action_status.text()
                    or combo.currentData() != "tray"):
                print(f"gui smoke: FAILED (missing launcher: "
                      f"{page._action_status.text()!r}, {combo.currentData()})")
                ok = False
            page.hide()
            _wait_pool(page)
        finally:
            restore()
        page, restore = _login_setup(Path(tmp), False)
        try:
            item = page._login.model().item(page._login.findData("tray"))
            if item.isEnabled() or page._login_note.isHidden() \
                    or "No tray on this desktop" not in page._login_note.text():
                print("gui smoke: FAILED (no-tray state: entry "
                      f"{item.isEnabled()}, note {page._login_note.text()!r})")
                ok = False
        finally:
            restore()
    return ok


def _answering(answer, boxes: list):
    """A QMessageBox.exec that clicks ``answer`` and records the state of the
    box's checkbox (None without one): the box is gone after the call."""
    def fake_exec(box):
        check = box.checkBox()
        boxes.append(None if check is None else check.isChecked())
        box.button(answer).click()
        return int(answer.value)
    return fake_exec


def check_login_offer(win) -> bool:
    """The one-time login question: Yes writes the tray entry and stores the
    flag; a second call asks nothing; No keeps an existing window entry. An
    AppImage under Downloads adds a checked move box, honoured on Yes and No
    and after a running window worker. Dialogs are stubbed: a failure
    reports instead of blocking."""
    from PyQt6.QtWidgets import QMessageBox

    ok = True
    Btn = QMessageBox.StandardButton
    boxes: list = []
    dialogs: list = []
    restarts: list = []
    originals = (QMessageBox.exec, QMessageBox.warning, QMessageBox.information)
    saved_env = os.environ.get("APPIMAGE")
    QMessageBox.warning = staticmethod(lambda *a, **k: dialogs.append(a))
    QMessageBox.information = staticmethod(lambda *a, **k: dialogs.append(a))
    with tempfile.TemporaryDirectory(prefix="podstage-gui-smoke-offer-") as tmp:
        _page, restore = _login_setup(Path(tmp), True)
        win._tray_available = lambda: True
        win._ctx.config.login_start_offered = False
        try:
            for answer, flag, want_mode, want_calls in (
                    (Btn.No, False, "window", 1), (Btn.Yes, False, "tray", 1),
                    (Btn.Yes, True, "window", 0)):
                boxes.clear()
                win._ctx.config.login_start_offered = flag
                desktop.autostart_enable()
                QMessageBox.exec = _answering(answer, boxes)
                win.offer_login_start()
                if (len(boxes) != want_calls or desktop.autostart_mode() != want_mode
                        or not win._ctx.config.login_start_offered):
                    print(f"gui smoke: FAILED (login offer {answer}: asked "
                          f"{len(boxes)}, mode {desktop.autostart_mode()})")
                    ok = False
                if boxes and boxes[0] is not None:
                    print("gui smoke: FAILED (move box offered outside Downloads)")
                    ok = False
            win.restart_from = restarts.append
            src = desktop.downloads_dir() / "podstage-x86_64.AppImage"
            new = desktop.APPLICATIONS / src.name
            for answer, want_mode in ((Btn.No, "window"), (Btn.Yes, "tray")):
                src.parent.mkdir(parents=True, exist_ok=True)
                src.write_bytes(b"image")
                os.environ["APPIMAGE"] = str(src)
                desktop.autostart_enable()
                boxes.clear()
                restarts.clear()
                dialogs.clear()
                win._ctx.config.login_start_offered = False
                QMessageBox.exec = _answering(answer, boxes)
                win.offer_login_start()
                _wait_pool(win)
                if (boxes != [True] or src.exists() or not new.exists()
                        or restarts != [new] or dialogs
                        or desktop.autostart_mode() != want_mode):
                    print(f"gui smoke: FAILED (offer move on {answer}: box {boxes}, "
                          f"moved {new.exists()}, restarts {restarts}, dialogs "
                          f"{dialogs}, mode {desktop.autostart_mode()})")
                    ok = False
                new.unlink(missing_ok=True)
            # The web service question's worker still runs in the window
            # pool: the ticked move waits for it instead of being refused.
            src.write_bytes(b"image")
            os.environ["APPIMAGE"] = str(src)
            boxes.clear()
            restarts.clear()
            dialogs.clear()
            win._ctx.config.login_start_offered = False
            desktop.autostart_enable()
            QMessageBox.exec = _answering(Btn.No, boxes)
            gate = _blocking_worker(win._pool)
            win.offer_login_start()
            early = (list(restarts), src.exists())
            gate.set()
            deadline = time.monotonic() + 5
            while not restarts and time.monotonic() < deadline:
                _wait_pool(win)
                time.sleep(0.05)
            if (boxes != [True] or early != ([], True) or restarts != [new]
                    or src.exists() or dialogs):
                print(f"gui smoke: FAILED (offer move behind a window worker: "
                      f"before {early}, restarts {restarts}, dialogs {dialogs})")
                ok = False
            new.unlink(missing_ok=True)
        finally:
            QMessageBox.exec, QMessageBox.warning, QMessageBox.information = originals
            vars(win).pop("restart_from", None)
            restore()
            if saved_env is None:
                os.environ.pop("APPIMAGE", None)
            else:
                os.environ["APPIMAGE"] = saved_env
            win._tray_available = QSystemTrayIcon.isSystemTrayAvailable
    return ok


def _blocking_worker(pool: list):
    """A running ActionWorker in ``pool``; set the returned event to end it."""
    import threading

    from podstage.ui.workers import start_action

    gate = threading.Event()
    start_action(pool, lambda: gate.wait(10) and "", "Smoke", lambda *_: None)
    return gate


def check_appimage_checkbox(win) -> bool:
    """Setup's ~/Applications box: hidden without an AppImage; a click moves
    the file and restarts from the new path; refused (box unticked, nothing
    moved) during a Setup, Sandbox or Games action and for a different file
    of that name; inside ~/Applications it is checked and locked.
    restart_from releases lock and socket before the start; a failed start
    or workers past the wait keep this process on the moved file, lock,
    socket, entries and web unit following it."""
    from PyQt6.QtWidgets import QMessageBox

    from podstage.ui import instance
    from podstage.ui.app import serve_instance
    from podstage.web import service

    page = win._setup_page
    box = page._keep_app
    ok = True
    restarts: list = []
    warnings: list = []
    infos: list = []
    saved_env = os.environ.get("APPIMAGE")
    original_warning = QMessageBox.warning
    original_info = QMessageBox.information

    def fail(text: str) -> None:
        nonlocal ok
        print(f"gui smoke: FAILED ({text})")
        ok = False

    def refused(what: str) -> None:
        if (len(infos) != 1 or "still running" not in infos[0][2] or restarts
                or not src.exists() or box.isChecked() or not box.isEnabled()):
            fail(f"~/Applications box during a {what}: infos {infos}, "
                 f"box {box.isChecked()}, restarts {restarts}")
        infos.clear()

    src = desktop.downloads_dir() / "podstage-0.9.3-x86_64.AppImage"
    new = desktop.APPLICATIONS / src.name
    QMessageBox.warning = staticmethod(lambda *a, **k: warnings.append(a))
    QMessageBox.information = staticmethod(lambda *a, **k: infos.append(a))
    win.restart_from = restarts.append
    try:
        os.environ.pop("APPIMAGE", None)
        page.sync_appimage()
        if not box.isHidden():
            fail("~/Applications box shown without an AppImage")
        src.parent.mkdir(parents=True, exist_ok=True)
        src.write_bytes(b"image")
        src.chmod(0o755)
        os.environ["APPIMAGE"] = str(src)
        page.sync_appimage()
        if box.isHidden() or box.isChecked() or not box.isEnabled():
            fail(f"~/Applications box for a downloaded AppImage: hidden "
                 f"{box.isHidden()}, checked {box.isChecked()}")
        page._busy = True
        box.click()
        page._busy = False
        _wait_pool(win)
        refused("Setup action")
        for name, owner in (("Sandbox action", win._sandbox_page),
                            ("Games action", win._games_page)):
            gate = _blocking_worker(owner._pool)
            box.click()
            gate.set()
            _wait_pool(owner)
            _wait_pool(win)
            refused(name)
        new.parent.mkdir(parents=True, exist_ok=True)
        new.write_bytes(b"another build")
        box.click()
        _wait_pool(win)
        if not warnings or restarts or not src.exists() or box.isChecked():
            fail(f"different file in ~/Applications: warned {len(warnings)}, "
                 f"restarts {restarts}, box {box.isChecked()}")
        new.unlink()
        box.click()
        _wait_pool(win)
        if src.exists() or not new.exists() or restarts != [new]:
            fail(f"~/Applications box: moved {new.exists()}, restarts {restarts}")
        os.environ["APPIMAGE"] = str(new)
        page.sync_appimage()
        if not box.isChecked() or box.isEnabled():
            fail("~/Applications box not checked and locked for a moved AppImage")
    finally:
        vars(win).pop("restart_from", None)
        new.unlink(missing_ok=True)
        src.unlink(missing_ok=True)
        if saved_env is None:
            os.environ.pop("APPIMAGE", None)
        else:
            os.environ["APPIMAGE"] = saved_env
        page.sync_appimage()

    quits: list = []
    followed: list = []
    originals = (desktop.refresh_entries, service.ensure_default)
    desktop.refresh_entries = lambda: followed.append(
        ("entries", os.environ.get("APPIMAGE"))) or []
    service.ensure_default = lambda: followed.append(("unit", "")) or "ok"
    win._quit_keeping = lambda: quits.append(1)
    win.instance_fd = instance.acquire()
    win.instance_server = serve_instance(win)
    try:
        _SPAWNED.clear()
        _NoSpawn.result = (True, 4242)
        win.restart_from(new)
        free = instance.acquire()
        if (win.instance_fd is not None or win.instance_server is not None
                or free is None or _SPAWNED != [(str(new), [])] or quits != [1]
                or followed):
            fail(f"restart_from: fd {win.instance_fd}, server "
                 f"{win.instance_server}, lock free {free is not None}, "
                 f"spawned {_SPAWNED}, quit {quits}, followed {followed}")
        if free is not None:
            instance.release(free)
        expect = [("entries", str(new)), ("unit", "")]
        for case in ("failed start", "workers past the wait"):
            win.instance_fd = win.instance_fd or instance.acquire()
            win.instance_server = win.instance_server or serve_instance(win)
            _SPAWNED.clear()
            quits.clear()
            warnings.clear()
            followed.clear()
            os.environ["APPIMAGE"] = str(src)
            _NoSpawn.result = (False, 0)
            if case == "workers past the wait":
                _NoSpawn.result = (True, 4242)
                win._games_page.wait_workers = lambda _ms: False
            win.restart_from(new)
            vars(win._games_page).pop("wait_workers", None)
            taken = instance.acquire()
            spawned_ok = (_SPAWNED == [] if case == "workers past the wait"
                          else len(_SPAWNED) == 1)
            if (win.instance_fd is None or win.instance_server is None
                    or taken is not None or quits or len(warnings) != 1
                    or str(new) not in warnings[0][2] or followed != expect
                    or os.environ.get("APPIMAGE") != str(new) or not spawned_ok):
                fail(f"restart_from, {case}: fd {win.instance_fd}, lock held "
                     f"{taken is None}, quit {quits}, warned {warnings}, "
                     f"followed {followed}, spawned {_SPAWNED}")
            if taken is not None:
                instance.release(taken)
    finally:
        _SPAWNED.clear()
        _NoSpawn.result = (False, 0)
        desktop.refresh_entries, service.ensure_default = originals
        QMessageBox.warning = original_warning
        QMessageBox.information = original_info
        vars(win).pop("_quit_keeping", None)
        if saved_env is None:
            os.environ.pop("APPIMAGE", None)
        else:
            os.environ["APPIMAGE"] = saved_env
        page.sync_appimage()
        if win.instance_server is not None:
            win.instance_server.close()
            win.instance_server = None
        if win.instance_fd is not None:
            instance.release(win.instance_fd)
            win.instance_fd = None
    return ok


def check_setup_checked_signal(win) -> bool:
    """SetupPage.checked fires once per check run with the result counts."""
    from podstage.core import doctor
    from podstage.ui.pages import setup_page as setup

    page = win._setup_page
    _wait_pool(page)
    rows = [doctor.CheckResult("a", doctor.Status.FAIL, "x"),
            doctor.CheckResult("b", doctor.Status.WARN, "x"),
            doctor.CheckResult("c", doctor.Status.WARN, "x"),
            doctor.CheckResult("d", doctor.Status.OK, "x")]
    original = setup.doctor.run_all
    setup.doctor.run_all = lambda: rows
    got: list = []
    page.checked.connect(lambda f, w: got.append((f, w)))
    try:
        page.run_checks()
        _wait_pool(page)
    finally:
        setup.doctor.run_all = original
    if got != [(1, 2)]:
        print(f"gui smoke: FAILED (checked signal {got}, expected [(1, 2)])")
        return False
    return True


def check_setup_badge_and_landing(win) -> bool:
    """A failing check puts a dot on the Setup nav item and opens Setup once,
    unless the user (click or key, not code) already picked a page."""
    from PyQt6.QtTest import QTest

    from podstage.ui.tray import SETUP_PAGE

    nav, item = win._nav, win._nav.item(SETUP_PAGE)
    win._user_moved_nav = win._landed = False
    win.show_page(0)
    ok = True

    def fail(text: str) -> None:
        nonlocal ok
        print(f"gui smoke: FAILED ({text})")
        ok = False

    win._setup_page.checked.emit(0, 1)
    if not item.icon().isNull() or nav.currentRow() != 0:
        fail("no failing check shows a badge or leaves the page")
    win._setup_page.checked.emit(1, 0)
    win._setup_page.checked.emit(1, 0)
    if item.icon().isNull():
        fail("Setup nav item has no badge for a failing check")
    if nav.currentRow() != SETUP_PAGE:
        fail(f"first failing check left the page at row {nav.currentRow()}")
    if win._user_moved_nav:
        fail("the landing counted as the user's move")
    win._setup_page.checked.emit(0, 0)
    if not item.icon().isNull():
        fail("the badge outlives the failing check")

    # Code-driven row changes are not the user's; a key press is.
    win._landed = False
    win.show_page(1)
    if win._user_moved_nav:
        fail("setCurrentRow set the user flag")
    nav.setFocus()
    QTest.keyClick(nav, Qt.Key.Key_Up)
    if not win._user_moved_nav:
        fail("a key press did not set the user flag")
    row = nav.currentRow()
    win._setup_page.checked.emit(1, 0)
    if nav.currentRow() != row or item.icon().isNull():
        fail("a failing check moved the page after the user chose one")
    win._setup_page.checked.emit(0, 0)
    win._user_moved_nav = win._landed = False
    win.show_page(0)
    return ok


def check_session_login_button(win) -> bool:
    """The Steam login button shows while the sandbox needs a login and
    starts it through play.login; a ready sandbox hides it."""
    from podstage.core import monitor
    from podstage.core.actions import play
    from podstage.ui.pages import sandbox_page as sbp

    page = win._session_page
    if not _seed_profiles(win, config.SessionConfig(name="probe")):
        return False
    page._client.setCurrentIndex(page._client.findText("probe"))
    needs = {"probe": True}
    logins: list = []
    workers: list = []
    originals = (play.needs_login, play.login, sbp.start_action)
    play.needs_login = lambda sc: needs[sc.name]
    play.login = lambda req, cfg=None: logins.append(req.sandbox) or {}
    sbp.start_action = lambda pool, fn, label, done: workers.append((fn, done))
    ok = True
    try:
        page.on_snapshot(monitor.Snapshot(running=False))
        if page._login_btn.isHidden() or not page._login_btn.isEnabled():
            print("gui smoke: FAILED (login button hidden for a sandbox without login)")
            ok = False
        page._login_btn.click()
        busy = page._pending == "start" and not page._start_btn.isEnabled()
        for fn, done in workers:
            done(True, fn())
        if logins != ["probe"] or not busy or page._pending is not None:
            print(f"gui smoke: FAILED (login clicked: {logins}, busy {busy}, "
                  f"pending {page._pending})")
            ok = False
        needs["probe"] = False
        page.on_snapshot(monitor.Snapshot(running=False))
        if not page._login_btn.isHidden():
            print("gui smoke: FAILED (login button shown for a ready sandbox)")
            ok = False
    finally:
        play.needs_login, play.login, sbp.start_action = originals
        page._pending = None
        page._last_error = ""
    return ok


def check_session_continue_button(win) -> bool:
    """Continue with your library shows for a running login session of the
    selected sandbox once Steam has the login, and runs play.finish_login
    through the start's answer loop with own_stop latched for its stop."""
    from podstage.core import monitor
    from podstage.core.actions import play
    from podstage.ui.pages import session_page as sp

    page = win._session_page
    if not _seed_profiles(win, config.SessionConfig(name="probe2")):
        return False
    page._client.setCurrentIndex(page._client.findText("probe2"))
    finished: list = []
    workers: list = []
    originals = (play.needs_login, play.finish_login_check, play.finish_login, sp.start_action)
    play.needs_login = lambda sc: False
    play.finish_login_check = lambda req, cfg=None: []
    play.finish_login = lambda req, cfg=None: finished.append(req.sandbox) or {}
    sp.start_action = lambda pool, fn, label, done: workers.append((fn, done))
    ok = True

    def login(landed: bool, client: str = "probe2") -> monitor.Snapshot:
        return monitor.Snapshot(True, client_profile=client, login=True, logged_in=landed)

    try:
        for snap, shown in ((login(False), False), (login(True, "other"), False),
                            (monitor.Snapshot(True, client_profile="probe2"), False),
                            (login(True), True)):
            page.on_snapshot(snap)
            if page._continue_btn.isHidden() == shown:
                print(f"gui smoke: FAILED (continue button shown={not shown} for "
                      f"login={snap.login} logged_in={snap.logged_in} {snap.client_profile})")
                ok = False
        page._continue_btn.click()
        busy = page._pending == "continue" and not page._continue_btn.isEnabled()
        latched = page.own_stop
        for fn, done in workers:
            done(True, fn())
        page.on_snapshot(monitor.Snapshot(True, client_profile="probe2"))
        if finished != ["probe2"] or not busy or not latched or page.own_stop:
            print(f"gui smoke: FAILED (continue clicked: {finished}, busy {busy}, "
                  f"latched {latched}, own_stop after {page.own_stop})")
            ok = False
        if not page._continue_btn.isHidden():
            print("gui smoke: FAILED (continue button shown for the regular session)")
            ok = False
        # A refusal from a state older than the session: translated, short.
        from podstage.core.actions import ActionError
        from podstage.ui.i18n import tr

        def replaced(req, cfg=None):
            raise ActionError("not_login_session", "English detail", 409)

        play.finish_login_check = replaced
        page.continue_sandbox("probe2")
        if page._last_error != tr("The login session is no longer running."):
            print(f"gui smoke: FAILED (continue refusal shown as {page._last_error!r})")
            ok = False
    finally:
        (play.needs_login, play.finish_login_check, play.finish_login,
         sp.start_action) = originals
        page._pending = None
        page._last_error = ""
        page.own_stop = page._own_stop_continue = False
        page.on_snapshot(monitor.Snapshot(running=False))
    return ok


def check_remote_close_checkbox(win) -> bool:
    """The remote switch follows the main one: enabled only with it, and a
    toggle lands in the config."""
    page = win._setup_page
    cfg = win._ctx.config
    saved = (cfg.close_desktop_steam, cfg.close_desktop_steam_remote)
    ok = True
    try:
        page._close_steam.setChecked(True)
        if not page._close_steam_remote.isEnabled():
            print("gui smoke: FAILED (remote close switch disabled with the main one on)")
            ok = False
        page._close_steam_remote.setChecked(True)
        if not cfg.close_desktop_steam_remote:
            print("gui smoke: FAILED (remote close switch not stored)")
            ok = False
        page._close_steam.setChecked(False)
        if page._close_steam_remote.isEnabled():
            print("gui smoke: FAILED (remote close switch enabled with the main one off)")
            ok = False
    finally:
        page._close_steam.setChecked(saved[0])
        page._close_steam_remote.setChecked(saved[1])
    return ok


def check_fix_all(win) -> bool:
    """Fix all: shown for two runnable fixes, labelled pkexec with a root
    fix, one runner call for every root fix, the status names the count."""
    from podstage.core import desktop, doctor, elevate
    from podstage.ui.pages import setup_page as setup

    page = win._setup_page
    _wait_pool(page)
    W = doctor.Status.WARN
    rows = [doctor.CheckResult("ntsync", W, "x", fix="sudo modprobe ntsync"),
            doctor.CheckResult("cuse", W, "x", fix="sudo modprobe cuse"),
            doctor.CheckResult("desktop entries", W, "x",
                               fix=doctor.DESKTOP_ENTRIES_FIX),
            doctor.CheckResult("image", doctor.Status.FAIL, "x",
                               fix="podstage runtime build")]
    runs: list[str] = []

    def run_root(shell: str, timeout: int = 600):
        runs.append(shell)
        import re
        nonce = re.search(r"@@podstage-fix-(\w+) 0 ", shell).group(1)
        return 0, "\n".join(f"@@podstage-fix-{nonce} {i} 0" for i in range(2))

    saved = (setup.doctor.run_all, elevate.run_root, elevate.available,
             desktop.refresh_entries)
    setup.doctor.run_all = lambda: rows
    elevate.run_root = run_root
    elevate.available = lambda: True
    desktop.refresh_entries = list
    ok = True
    try:
        page.run_checks()
        _wait_pool(page)
        btn = page._fix_all_btn
        if btn.isHidden() or "pkexec" not in btn.text():
            print(f"gui smoke: FAILED (Fix all hidden or unlabelled: {btn.text()!r})")
            ok = False
        btn.click()
        _wait_pool(page)
        if len(runs) != 1 or "Fixed 3." not in page._action_status.text():
            print(f"gui smoke: FAILED (Fix all: {len(runs)} runner calls, "
                  f"status {page._action_status.text()!r})")
            ok = False
        page._results = rows[2:]
        page._render_results()
        if not btn.isHidden():
            print("gui smoke: FAILED (Fix all shown for one runnable fix)")
            ok = False
    finally:
        (setup.doctor.run_all, elevate.run_root, elevate.available,
         desktop.refresh_entries) = saved
        page.run_checks()
        _wait_pool(page)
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
    from podstage.ui.pages import sandbox_page as sbp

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

    # The shared helper lives in sandbox_page: its worker launcher and
    # play module are the ones to stub.
    stubs = {
        "start_action": lambda pool, fn, label, done: launched.append((fn, done)),
        "play": SimpleNamespace(login=login),
    }
    originals = {k: getattr(sbp, k) for k in stubs}
    runtime_original = gp.runtime
    gp.runtime = SimpleNamespace(status=lambda: runtime.RuntimeStatus(False))
    warning = gp.QMessageBox.warning
    current = page._current
    ok = True
    try:
        for name, value in stubs.items():
            setattr(sbp, name, value)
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
            setattr(sbp, name, value)
        gp.runtime = runtime_original
        gp.QMessageBox.warning = warning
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


def check_profile_dialog_warns_on_a_retired_port() -> bool:
    """The port note shows only while the field holds a base a removed
    sandbox used."""
    from podstage.ui.pages import sandbox_page

    dlg = sandbox_page.ProfileDialog(None, config.AppConfig(retired_port_bases=[48289]))
    hidden_first = dlg._port_note.isHidden() and dlg._port.value() == 47989
    dlg._port.setValue(48289)
    shown = not dlg._port_note.isHidden()
    dlg._port.setValue(48589)
    if not (hidden_first and shown and dlg._port_note.isHidden()):
        print("gui smoke: FAILED (retired-port note does not follow the port field)")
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
    # Every artwork slot the config knows has its picture, as on the web.
    if tuple(editor._art) != config.ART_SLOTS:
        print(f"gui smoke: FAILED (editor art slots {tuple(editor._art)})")
        return False
    editor._art["icon"].set_path("~/Pictures/icon.png")
    if editor.entry().art.get("icon") != "~/Pictures/icon.png":
        print(f"gui smoke: FAILED (icon slot not saved: {editor.entry().art})")
        return False
    editor._art["icon"].set_path("")
    if "icon" in editor.entry().art:
        print("gui smoke: FAILED (cleared icon slot still saved)")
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
            "Not taken over: needs library_rw")):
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
            or not editor._lock.toolTip()
            or not editor._shared_label.toolTip()):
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


def check_web_listen_and_port(win, app) -> bool:
    """The Web card's *Listen on* and *Port* save through
    ``setup.update_settings`` like the web's settings PATCH: the file holds
    them, the card says a restart applies them, and a refused value is
    named and leaves the file as it was."""
    page = win._setup_page
    before = config.AppConfig.load(config.CONFIG_FILE).web
    page._web_bind.setCurrentIndex(page._web_bind.findData("127.0.0.1"))
    page._web_port.setValue(47900)
    page._web_save.click()
    app.processEvents()
    web = config.AppConfig.load(config.CONFIG_FILE).web
    if (web.bind, web.port) != ("127.0.0.1", 47900):
        print(f"gui smoke: FAILED (Listen on/Port saved {web.bind}:{web.port})")
        return False
    if page._web_saved.text() != "Saved. Applies after a restart of the web service.":
        print(f"gui smoke: FAILED (Port save says {page._web_saved.text()!r})")
        return False
    from podstage.core.actions import setup
    real = setup.update_settings

    def refuse(_patch):
        raise setup.FieldErrors({"web.port": "must be 1024 to 65535"})

    setup.update_settings = refuse
    try:
        page._web_save.click()
        app.processEvents()
    finally:
        setup.update_settings = real
    if page._web_saved.text() != "Not saved: web.port: must be 1024 to 65535":
        print(f"gui smoke: FAILED (refused port says {page._web_saved.text()!r})")
        return False
    setup.update_settings({"web": {"bind": before.bind, "port": before.port}})
    page._ctx.reload_if_changed()
    return _check_web_listen_keeps_odd_values(page, app, before)


def _check_web_listen_keeps_odd_values(page, app, before) -> bool:
    """A hand-edited bind the combo does not offer and a port below the
    spin range: the card names them, Save keeps each one until its field
    changes."""
    def odd(c):
        c.web.bind, c.web.port = "192.168.1.50", 80

    config.update(odd, config.CONFIG_FILE)
    page._ctx.reload_if_changed()
    app.processEvents()
    ok = True
    note = page._web_odd.text()
    if page._web_odd.isHidden() or '"192.168.1.50"' not in note or "80" not in note:
        print(f"gui smoke: FAILED (odd Listen on/Port not named: {note!r})")
        ok = False
    page._web_save.click()
    app.processEvents()
    web = config.AppConfig.load(config.CONFIG_FILE).web
    if (web.bind, web.port) != ("192.168.1.50", 80):
        print(f"gui smoke: FAILED (Save rewrote the odd values to {web.bind}:{web.port})")
        ok = False
    page._web_port.setValue(47900)
    page._web_save.click()
    app.processEvents()
    web = config.AppConfig.load(config.CONFIG_FILE).web
    if (web.bind, web.port) != ("192.168.1.50", 47900):
        print(f"gui smoke: FAILED (a changed port saved {web.bind}:{web.port})")
        ok = False
    from podstage.core.actions import setup
    config.update(lambda c: setattr(c.web, "bind", before.bind), config.CONFIG_FILE)
    setup.update_settings({"web": {"port": before.port}})
    page._ctx.reload_if_changed()
    app.processEvents()
    if not page._web_odd.isHidden():
        print("gui smoke: FAILED (the odd-value note stays after the file is back)")
        ok = False
    return ok


def _until(app, cond, ms: int = 3000) -> bool:
    """Process events until ``cond()`` or ``ms`` passed; the file watcher
    delivers through the event loop."""
    deadline = time.monotonic() + ms / 1000
    while time.monotonic() < deadline:
        app.processEvents()
        if cond():
            return True
        time.sleep(0.02)
    return cond()


def check_access_request_dialog(win, app) -> bool:
    """A request written into the (throwaway) web dir reaches the user:
    without a tray the dialog opens over the window, with one a message
    and a menu entry; the dialog names the number to compare and its
    answer is written. Switched off, nothing is offered. Add device names
    the /client download."""
    from PyQt6.QtCore import QTimer
    from PyQt6.QtGui import QKeyEvent
    from PyQt6.QtWidgets import QDialog

    from podstage.ui import traytext
    from podstage.ui.i18n import tr
    from podstage.ui.pages import setup_page as sp
    from podstage.web import auth, clientpkg, service

    page = win.setup_page
    dialogs: list[tuple[str, str]] = []
    answers: list = []
    calls: list[tuple[str, str]] = []

    def fake_exec(dlg):
        dialogs.append((dlg.text.text(), dlg.check.text()))
        return answers.pop(0)

    saved = (sp.AccessRequestDialog.exec, auth.allow_request, auth.deny_request,
             sp.WebDevicesDialog.exec, service.base_urls, clientpkg.candidates)
    real_allow, real_deny = auth.allow_request, auth.deny_request
    sp.AccessRequestDialog.exec = fake_exec
    auth.allow_request = lambda i, now=None: calls.append(("allow", i)) or real_allow(i, now)
    auth.deny_request = lambda i, now=None: calls.append(("deny", i)) or real_deny(i, now)
    ok = True

    def failed(text: str) -> None:
        nonlocal ok
        print(f"gui smoke: FAILED (access request: {text})")
        ok = False

    tray = None
    try:
        if win.tray is not None:
            failed("a tray is left over from an earlier check")
            return False
        win.show()
        # No tray: the dialog opens over the window.
        answers.append(QDialog.DialogCode.Accepted)
        req = auth.request_access("steamdeck", "192.168.1.50")
        if not _until(app, lambda: bool(calls)):
            failed(f"no dialog without a tray (dialogs {dialogs})")
            return False
        want = tr("'{name}' at {address} asks for access. Allowed, it controls podstage like any "
                  "signed-in device.", name="steamdeck", address="192.168.1.50")
        if dialogs != [(want, tr("Allow only if the device shows {check}.", check=req["check"]))]:
            failed(f"dialog texts {dialogs}")
        if calls != [("allow", req["id"])]:
            failed(f"answer written as {calls}")
        if auth.poll_access(req["id"], req["poll"]).get("state") != "allowed":
            failed("the allow did not reach the request")
        # With a tray: a message and a menu entry; the click opens the dialog.
        tray, messages = _tray(win, app, True)
        dialogs.clear()
        calls.clear()
        req = auth.request_access("notebook", "192.168.1.51")
        if not _until(app, lambda: bool(messages)):
            failed("no tray message")
        want = "\n".join((tr("Allow device '{name}' ({address})?", name="notebook",
                             address="192.168.1.51"),
                          tr("Allow only if the device shows {check}.", check=req["check"])))
        if messages != [want] or dialogs:
            failed(f"tray messages {messages}, dialogs {dialogs}")
        entry = tr("Allow device '{name}' …", name="notebook")
        tray._on_menu()
        if entry not in [a.text() for a in tray._menu.actions()]:
            failed("the tray menu has no entry for the request")
        if traytext.icon_state(tray._input()) != "attention":
            failed("the tray icon does not ask for attention")
        line = tr("Device '{name}' asks for access.", name="notebook")
        if not page._request_line.isVisible() or page._request_line.text() != line:
            failed(f"the Setup web card shows {page._request_line.text()!r}")
        answers.append(QDialog.DialogCode.Rejected)
        tray._on_message_clicked()
        if calls != [("deny", req["id"])] or len(dialogs) != 1:
            failed(f"message click wrote {calls}")
        _until(app, lambda: not page._request_line.isVisible())
        tray._on_menu()
        if page._request_line.isVisible() or entry in [a.text() for a in tray._menu.actions()]:
            failed("the answered request is still offered")
        # A '&' typed on the device is no mnemonic in the menu entry.
        req = auth.request_access("R&D", "192.168.1.54")
        _until(app, lambda: bool(win.requests))
        tray._on_menu()
        amp = tr("Allow device '{name}' …", name="R&&D")
        if amp not in [a.text() for a in tray._menu.actions()]:
            failed(f"menu entry for 'R&D': {[a.text() for a in tray._menu.actions()]}")
        # Switching off is final: the pending request is denied at once.
        messages.clear()
        dialogs.clear()
        calls.clear()
        page._requests_switch.setChecked(False)
        if auth.poll_access(req["id"], req["poll"]) != {"state": "denied"}:
            failed("switching off left the pending request open")
        # Switched off: no message, no dialog, nothing on the card.
        req = auth.request_access("laptop", "192.168.1.52")
        _until(app, lambda: bool(messages) or bool(dialogs), 500)
        if messages or dialogs or page._request_line.isVisible() or win.requests:
            failed(f"offered while switched off: {messages}, {dialogs}")
        # An Allow answered while the switch is off is refused and denied.
        answers.append(QDialog.DialogCode.Accepted)
        told: list = []
        real_info = sp.QMessageBox.information
        sp.QMessageBox.information = staticmethod(lambda *a, **k: told.append(a[2]))
        try:
            page.answer_request(req)
        finally:
            sp.QMessageBox.information = real_info
        if calls != [("deny", req["id"])]:
            failed(f"Allow while off wrote {calls}")
        if told != [tr("Access requests are switched off. The request was denied.")]:
            failed(f"Allow while off said {told}")
        page._requests_switch.setChecked(True)
        if win.ctx.config.web.access_requests is not True:
            failed("the switch did not write web.access_requests")
        # The dialog's safe default: Enter and Escape both deny.
        real_exec = saved[0]
        for key in (Qt.Key.Key_Escape, Qt.Key.Key_Return):
            dlg = sp.AccessRequestDialog(win, {"id": "x", "name": "tv", "address": "192.168.1.55",
                                               "check": 12})
            if not dlg.deny_button.isDefault() or dlg.allow_button.autoDefault():
                failed("Deny is not the default button")
            # Timers owned by the dialog: none fires after it is gone. The
            # second ends a dialog the key did not close, as Allow.
            for ms, fn in ((50, lambda d=dlg, k=key: QApplication.sendEvent(
                    d.focusWidget() or d,
                    QKeyEvent(QEvent.Type.KeyPress, k, Qt.KeyboardModifier.NoModifier))),
                           (2000, lambda d=dlg: d.done(QDialog.DialogCode.Accepted))):
                timer = QTimer(dlg)
                timer.setSingleShot(True)
                timer.timeout.connect(fn)
                timer.start(ms)
            if real_exec(dlg) != QDialog.DialogCode.Rejected:
                failed(f"{key.name} in the dialog did not deny")
            dlg.deleteLater()
        # Add device names the download for a request.
        shown: list = []
        sp.WebDevicesDialog.exec = lambda dlg: shown.append(
            dlg.client_line.text() if dlg.client_line is not None else None)
        service.base_urls = lambda web: ["http://192.0.2.10:47800"]
        served = Path(_CFG_HOME) / "podstage-client.AppImage"
        clientpkg.candidates = lambda: [("checkout build", served)]
        page.add_device()                         # no package: no /client line
        served.write_bytes(b"client")
        page.add_device()
        if shown != [None, tr("Or download the client from {url} and request access there.",
                              url="http://192.0.2.10:47800/client")]:
            failed(f"Add device line {shown}")
    finally:
        (sp.AccessRequestDialog.exec, auth.allow_request, auth.deny_request,
         sp.WebDevicesDialog.exec, service.base_urls, clientpkg.candidates) = saved
        if tray is not None:
            tray.dispose()
    return ok


def check_devices_page(win, app) -> bool:
    """The Devices page, last in the navigation as on the web, lists the
    signed-in devices and the pending requests of the (throwaway) web dir;
    Allow, Deny and Revoke reach web.auth, Revoke only after its question.
    Add device opens the Setup page's dialog; a web service that is off
    and switched-off requests each say so in one line."""
    from PyQt6.QtWidgets import QPushButton

    from podstage.ui.i18n import tr
    from podstage.ui.pages import devices_page as dp
    from podstage.ui.tray import SETUP_PAGE
    from podstage.web import auth

    ok = True

    def failed(text: str) -> None:
        nonlocal ok
        print(f"gui smoke: FAILED (devices page: {text})")
        ok = False

    def buttons(row) -> dict:
        return {b.text(): b for b in row.findChildren(QPushButton)}

    def texts(row) -> list[str]:
        return [label.text() for label in row.findChildren(QLabel)]

    page = getattr(win, "_devices_page", None)
    if not isinstance(page, dp.DevicesPage):
        failed("the window has no Devices page")
        return False
    row = win._nav.count() - 1
    if win._nav.item(row).text() != tr("Devices") or win._stack.widget(row) is not page:
        failed(f"Devices is not the last navigation row ({win._nav.item(row).text()!r})")
    calls: list[tuple[str, str]] = []
    opened: list[int] = []
    saved = (auth.allow_request, auth.deny_request, auth.revoke, page.confirm,
             win.ctx.config.web.enabled, win.ctx.config.web.access_requests)
    real_allow, real_deny, real_revoke = saved[:3]
    auth.allow_request = lambda i, now=None: calls.append(("allow", i)) or real_allow(i, now)
    auth.deny_request = lambda i, now=None: calls.append(("deny", i)) or real_deny(i, now)
    auth.revoke = lambda i: calls.append(("revoke", i)) or real_revoke(i)
    # No answer dialog over the window: the page answers here.
    win.answer_request = lambda req: None
    win.setup_page.add_device = lambda: opened.append(1)
    try:
        auth.deny_all_requests()
        for d in auth.devices():
            real_revoke(d["id"])
        win.ctx.config.web.enabled = True
        win.ctx.config.web.access_requests = True
        auth.redeem(auth.create_invite()["code"], "phone")
        phone = auth.devices()[0]
        req = auth.request_access("steamdeck", "192.168.1.60")
        win.show()
        win.show_page(row)
        if not _until(app, lambda: req["id"] in page.request_rows and phone["id"] in page.device_rows):
            failed(f"rows {list(page.request_rows)}, {list(page.device_rows)}")
            return False
        app.processEvents()
        if win.grab().isNull():
            failed("empty grab")
        want = [tr("'{name}' at {address} asks for access. Allowed, it controls podstage like "
                   "any signed-in device.", name="steamdeck", address="192.168.1.60"),
                tr("Allow only if the device shows {check}.", check=req["check"])]
        if not set(want) <= set(texts(page.request_rows[req["id"]])):
            failed(f"request row {texts(page.request_rows[req['id']])}")
        if "phone" not in texts(page.device_rows[phone["id"]]):
            failed(f"device row {texts(page.device_rows[phone['id']])}")
        if page.web_line.isVisible() or page.requests_line.isVisible():
            failed("a note shows while the web service and the requests are on")
        buttons(page.request_rows[req["id"]])[tr("Allow")].click()
        if calls != [("allow", req["id"])] or page.status.text() != "'steamdeck' allowed.":
            failed(f"Allow wrote {calls}, said {page.status.text()!r}")
        calls.clear()
        req = auth.request_access("notebook", "192.168.1.61")
        _until(app, lambda: req["id"] in page.request_rows)
        buttons(page.request_rows[req["id"]])[tr("Deny")].click()
        if calls != [("deny", req["id"])] or auth.poll_access(req["id"], req["poll"]) != {"state": "denied"}:
            failed(f"Deny wrote {calls}")
        _until(app, lambda: not page.request_rows)
        if page.request_rows:
            failed("the answered requests are still listed")
        calls.clear()
        asked: list = []
        page.confirm = lambda title, text: asked.append((title, text)) or False
        buttons(page.device_rows[phone["id"]])[tr("Revoke")].click()
        if calls or asked != [(tr("Revoke '{name}'?", name="phone"),
                               tr("'{name}' has to sign in again with a new code.", name="phone"))]:
            failed(f"Revoke without a yes wrote {calls}, asked {asked}")
        page.confirm = lambda title, text: True
        buttons(page.device_rows[phone["id"]])[tr("Revoke")].click()
        _until(app, lambda: not page.device_rows)
        if calls != [("revoke", phone["id"])] or page.device_rows or auth.devices():
            failed(f"Revoke wrote {calls}, rows {list(page.device_rows)}")
        page.add.click()
        if opened != [1]:
            failed("Add device did not open the Setup page's dialog")
        # Switched off: one line, no request offered.
        win.ctx.config.web.access_requests = False
        auth.request_access("laptop", "192.168.1.62")
        win.check_requests()
        if page.request_rows or page.requests_line.text() != tr(
                "Access requests are switched off: devices sign in with a code."):
            failed(f"switched off shows {list(page.request_rows)}, {page.requests_line.text()!r}")
        auth.deny_all_requests()
        # Web service off: one line and the way to Setup.
        win.ctx.config.web.enabled = False
        page.refresh()
        if not page.web_line.isVisible() or page.add.isEnabled():
            failed("web service off: no note, or Add device stays enabled")
        page.open_setup_button.click()
        if win._nav.currentRow() != SETUP_PAGE:
            failed("the note's button did not open Setup")
        # A store error shows while it lasts and goes once the store reads.
        real_listing = dp.access.listing
        dp.access.listing = lambda: ([], "store_invalid")
        try:
            page.refresh()
        finally:
            dp.access.listing = real_listing
        if page.status.text() != "store_invalid" or page.status.isHidden():
            failed(f"a store error shows {page.status.text()!r}")
        page.refresh()
        if not page.status.isHidden():
            failed(f"the store error stays after the store reads: {page.status.text()!r}")
    finally:
        (auth.allow_request, auth.deny_request, auth.revoke, page.confirm,
         win.ctx.config.web.enabled, win.ctx.config.web.access_requests) = saved
        del win.answer_request
        del win.setup_page.add_device
        page.refresh()
    return ok


def check_single_instance(win, app) -> bool:
    """A message from a second start raises the hidden window; a tray start
    leaves it hidden."""
    from PyQt6.QtNetwork import QLocalSocket

    from podstage.ui import instance
    from podstage.ui.app import serve_instance

    server = serve_instance(win)

    def send(data: bytes) -> None:
        sock = QLocalSocket()
        sock.connectToServer(str(instance.socket_path()))
        if not sock.waitForConnected(2000):
            return
        sock.write(data)
        sock.waitForBytesWritten(2000)
        sock.disconnectFromServer()
        deadline = time.monotonic() + 1
        while time.monotonic() < deadline:
            app.processEvents()
            time.sleep(0.01)

    ok = True
    win.hide()
    send(instance.encode("tray"))
    if win.isVisible():
        print("gui smoke: FAILED (tray message showed the window)")
        ok = False
    send(instance.encode("show"))
    if not win.isVisible():
        print("gui smoke: FAILED (show message did not raise the window)")
        ok = False
    server.close()
    return ok


def _exec_for(app, ms: int, step=None) -> bool:
    """Run the real event loop for ``ms``, ``step`` first. False when the
    loop ended on its own (the app quit). Qt quits on the last closed window
    only inside exec(), so a processEvents loop cannot see that quit."""
    from PyQt6.QtCore import QTimer

    state = {"ours": False, "early": False}

    def about() -> None:
        if not state["ours"]:
            state["early"] = True

    def finish() -> None:
        state["ours"] = True
        app.exit(0)

    timer = QTimer()
    timer.setSingleShot(True)
    timer.timeout.connect(finish)
    app.aboutToQuit.connect(about)
    if step is not None:
        QTimer.singleShot(0, step)
    timer.start(ms)
    app.exec()
    timer.stop()
    app.aboutToQuit.disconnect(about)
    return not state["early"]


def _tray(win, app, available: bool):
    """A TrayController on ``win`` whose messages land in the returned list.
    Offscreen has no tray host, so availability is injected; the icon never
    reaches a panel (the offscreen platform has no tray icon backend)."""
    from podstage.ui.tray import TrayController

    tray = TrayController(win, app, available=lambda: available)
    messages: list[str] = []
    if tray._icon is not None:
        tray._icon.showMessage = lambda _title, text, *a: messages.append(text)
    return tray, messages


def _wm_close(win) -> None:
    """Close as the window manager does (the X button). The no-tray quit
    path closes again from inside closeEvent; that nested close only takes
    effect for a close that did not start with QWidget.close()."""
    from PyQt6.QtGui import QCloseEvent

    QApplication.sendEvent(win.windowHandle(), QCloseEvent())


def _gui_thread_status(status):
    """A runtime.status stub that answers ``status`` on the GUI thread only.
    The poll thread keeps seeing no session: a running one there samples the
    GPU and lets the tray probe call the sandbox's live sunshine API."""
    import threading

    from podstage.core import runtime

    main = threading.main_thread()
    return lambda: (status if threading.current_thread() is main
                    else runtime.RuntimeStatus(False))


def _running(name: str = "b") -> monitor.Snapshot:
    return monitor.Snapshot(running=True, client_profile=name, backend="sunshine",
                            perf=monitor.GamePerf(samples=10, fps=60.0))


def check_tray(win, app) -> bool:
    """Review Focus 1: close hides only with a tray, a dialog closed over the
    hidden window does not end the app, quit keys off _quitting and
    _teardown_done (F2), logout closes without question or stop."""
    from PyQt6.QtCore import QTimer
    from PyQt6.QtWidgets import QMessageBox

    from podstage.core import runtime
    from podstage.ui import traytext

    ok = True

    def fail(msg: str) -> None:
        nonlocal ok
        print(f"gui smoke: FAILED (tray: {msg})")
        ok = False

    win.show()
    app.processEvents()
    tray, messages = _tray(win, app, True)
    original_status, original_stop = runtime.status, runtime.stop
    box = QMessageBox
    originals = {k: getattr(box, k) for k in ("warning", "question", "information")}
    dialogs: list = []
    stops: list = []
    quits: list = []
    try:
        if not tray.active or win.tray is not tray or app.quitOnLastWindowClosed():
            fail(f"active {tray.active}, quitOnLastWindowClosed {app.quitOnLastWindowClosed()}")
        # 1. The menu lists Open, one start per sandbox, Quit.
        tray._on_menu()
        _wait_pool(tray)
        app.processEvents()
        texts = [a.text() for a in tray._menu.actions()]
        starts = [a.text() for a in tray._start_menu.actions()]
        names = [sc.name for sc in win.ctx.config.sessions]
        if "Open podstage" not in texts or "Quit" not in texts or not names \
                or starts != names:
            fail(f"menu {texts}, start {starts}, sandboxes {names}")
        # 2. A running snapshot updates the status line.
        snap = _running(names[0] if names else "b")
        win._on_snapshot(snap)
        want = traytext.status_lines(traytext.from_snapshot(snap, load=True))
        got = [a.text() for a in tray._status_actions]
        if got != want or not got[0].startswith("●"):
            fail(f"status lines {got}, expected {want}")
        if f"Stop {snap.client_profile}" not in [a.text() for a in tray._menu.actions()]:
            fail("no Stop entry while running")
        win._on_snapshot(monitor.Snapshot(False))
        win._on_snapshot(monitor.Snapshot(False))   # the held "ended" message
        messages.clear()
        # 3. Close hides, the app keeps running, once per process a message.
        fired: list = []
        closed = win.close()
        stayed = _exec_for(app, 300, lambda: QTimer.singleShot(50, lambda: fired.append(1)))
        if closed or win.isVisible() or not stayed or not fired or win._quitting:
            fail(f"close: accepted {closed}, visible {win.isVisible()}, loop kept "
                 f"{stayed}, timer {fired}, _quitting {win._quitting}")
        win.show()
        win.close()
        if messages != ["podstage keeps running in the tray."]:
            fail(f"hide messages {messages}")
        # 4. A dialog closed over the hidden window does not quit.
        def dialog() -> None:
            msg = QMessageBox(QMessageBox.Icon.Information, "podstage", "x")
            msg.show()
            QTimer.singleShot(50, msg.close)
            dialogs.append(msg)

        if not _exec_for(app, 300, dialog) or not dialogs:
            fail("closing a dialog over the hidden window quit the app")
        # Control: without the tray's setting the same dialog quits, so the
        # assertion above can fail.
        app.setQuitOnLastWindowClosed(True)
        control = _exec_for(app, 300, dialog)
        app.setQuitOnLastWindowClosed(False)
        if control:
            fail("control: the dialog did not quit without the tray setting")
        # 7. Logout: close accepts, no dialog, no stop, also with a session.
        runtime.status = _gui_thread_status(runtime.RuntimeStatus(True, client="b"))
        runtime.stop = lambda *a, **k: stops.append(1)
        for name in originals:
            setattr(box, name, staticmethod(lambda *a, **k: dialogs.append(a) or
                                            box.StandardButton.Cancel))
        dialogs.clear()
        win.show()
        win.allow_session_end()
        closed = win.close()
        if not closed or win.isVisible() or dialogs or stops:
            fail(f"logout close: accepted {closed}, dialogs {len(dialogs)}, stops {stops}")
        if win.poll is None or win.poll.isFinished():
            fail("logout close stopped the poll (a cancelled logout freezes the tray)")
        # A cancelled logout: the next show takes the flag back.
        win.show()
        if win._session_ending:
            fail("show after a logout request left _session_ending set")
        app.quit = lambda: quits.append(1)
        # The tray host is gone for good: close takes the no-tray path and
        # ends the app instead of hiding it unreachably.
        runtime.status = _gui_thread_status(runtime.RuntimeStatus(False))
        tray._available = lambda: False
        _wm_close(win)
        tray._available = lambda: True
        if win.isVisible() or quits != [1] or dialogs or stops:
            fail(f"close with the tray host gone: visible {win.isVisible()}, "
                 f"quit {quits}, dialogs {len(dialogs)}")
        win._quitting = win._teardown_done = False
        runtime.status = _gui_thread_status(runtime.RuntimeStatus(True, client="b"))
        # Quit with a running session: "keep" quits without a stop, Cancel
        # does nothing.
        for choice, want_quit in (("", False), ("keep", True)):
            quits.clear()
            win._quitting = win._teardown_done = False
            win._ask_quit_running = lambda st, c=choice: c
            win.request_quit()
            if bool(quits) != want_quit or stops or win._quitting != want_quit:
                fail(f"quit with session, choice {choice!r}: quit {quits}, "
                     f"stops {stops}, _quitting {win._quitting}")
        del win._ask_quit_running
        # 5. Quit without a session sets the flags and quits.
        runtime.status = lambda: runtime.RuntimeStatus(False)
        quits.clear()
        win._quitting = win._teardown_done = False
        win.request_quit()
        if not quits or not win._quitting or not win._teardown_done:
            fail(f"quit without session: quit {quits}, _quitting {win._quitting}, "
                 f"_teardown_done {win._teardown_done}")
        # 6. With the flags from request_quit the close event is accepted.
        win.show()
        if not win.close():
            fail("close after request_quit was refused (quit would abort)")
        if dialogs or stops:
            fail(f"quit paths opened {len(dialogs)} dialog(s), stopped {stops}")
        # "Stop the session and quit": the teardown worker stops the
        # container, then the app quits past the tray.
        win._quitting = win._teardown_done = False
        win.show()
        runtime.status = _gui_thread_status(runtime.RuntimeStatus(True, client="b"))
        win._ask_quit_running = lambda st: "stop"
        quits.clear()
        win.request_quit()
        for _ in range(3):
            for worker in list(win._pool):
                worker.wait(10000)
            app.processEvents()
        del win._ask_quit_running
        if stops != [1] or quits != [1] or not win._teardown_done or win.isVisible():
            fail(f"stop and quit: stops {stops}, quit {quits}, "
                 f"_teardown_done {win._teardown_done}, visible {win.isVisible()}")
    finally:
        runtime.status, runtime.stop = original_status, original_stop
        for name, fn in originals.items():
            setattr(box, name, fn)
        if "quit" in vars(app):
            del app.quit
        tray.dispose()
        win._quitting = win._teardown_done = win._session_ending = False
    return ok


def _icon_pixels(icon, px: int) -> list:
    from PyQt6.QtGui import QImage

    img = icon.pixmap(px, px).toImage().convertToFormat(QImage.Format.Format_ARGB32)
    return [img.pixelColor(x, y) for y in range(img.height()) for x in range(img.width())]


def check_tray_icon(win, app) -> bool:
    """The tray mark is monochrome in the palette's text colour, the three
    states differ by shape only, and a palette change repaints them."""
    from PyQt6.QtGui import QColor, QPalette

    from podstage.ui import tray as tray_mod

    if not tray_mod.SYMBOLIC_SRC.is_file():
        print(f"gui smoke: FAILED (no {tray_mod.SYMBOLIC_SRC})")
        return False
    tray, _messages = _tray(win, app, True)
    original = app.palette()
    ok = True

    def one_hue(icon, color: QColor, what: str) -> None:
        nonlocal ok
        for px in (16, 22, 64):
            pixels = [c for c in _icon_pixels(icon, px) if c.alpha() >= 96]
            off = [c.name() for c in pixels
                   if max(abs(c.red() - color.red()), abs(c.green() - color.green()),
                          abs(c.blue() - color.blue())) > 12]
            if not pixels or off:
                print(f"gui smoke: FAILED (tray icon {what} at {px} px: "
                      f"{len(pixels)} opaque pixels, {len(off)} off-colour, "
                      f"e.g. {off[:3]})")
                ok = False

    try:
        text = app.palette().color(QPalette.ColorRole.WindowText)
        icons = {state: tray._state_icon(state)
                 for state in ("idle", "running", "attention")}
        for px in (16, 22):
            images = {state: icon.pixmap(px, px).toImage() for state, icon in icons.items()}
            if images["idle"] == images["running"] or \
                    images["running"] == images["attention"] or \
                    images["idle"] == images["attention"]:
                print(f"gui smoke: FAILED (tray state icons equal at {px} px)")
                ok = False
        for state, icon in icons.items():
            one_hue(icon, text, state)
        # A theme switch: the hidden window passes the palette change on.
        win.hide()
        red = QPalette(original)
        red.setColor(QPalette.ColorRole.WindowText, QColor("#ff0000"))
        app.setPalette(red)
        app.processEvents()
        one_hue(tray._state_icon("running"), QColor("#ff0000"), "after palette change")
    finally:
        app.setPalette(original)
        app.processEvents()
        tray.dispose()
    return ok


def check_close_without_tray(win, app) -> bool:
    """Without a tray, close asks and would stop as before: one question."""
    from PyQt6.QtWidgets import QMessageBox

    from podstage.core import runtime

    tray, _messages = _tray(win, app, False)
    asked: list = []
    original_status, original_warning = runtime.status, QMessageBox.warning
    ok = True
    try:
        runtime.status = _gui_thread_status(runtime.RuntimeStatus(True, client="b"))
        QMessageBox.warning = staticmethod(
            lambda *a, **k: asked.append(a) or QMessageBox.StandardButton.Cancel)
        win.show()
        closed = win.close()
        if (tray.active or not app.quitOnLastWindowClosed() or closed
                or len(asked) != 1 or not win.isVisible() or win._quitting):
            print(f"gui smoke: FAILED (no-tray close: active {tray.active}, "
                  f"accepted {closed}, asked {len(asked)}, visible {win.isVisible()})")
            ok = False
    finally:
        runtime.status, QMessageBox.warning = original_status, original_warning
        tray.dispose()
    return ok


def _restart_poll(win) -> None:
    """A fresh poll thread after a check that ran a quit path."""
    if win.poll is not None:
        win.poll.stop()
        win.poll.wait(5000)
    win._start_poll()
    win.apply_poll_mode()


def check_quit_stops_threads(win, app) -> bool:
    """connect_app: any quit stops the poll thread, also with the window
    hidden (no close event reaches it then)."""
    from podstage.ui.app import connect_app

    win.hide()
    connect_app(win, app)
    try:
        _exec_for(app, 100)
        win.poll.wait(3000)
        stopped = win.poll.isFinished()
    finally:
        for signal, slot in ((app.commitDataRequest, win.allow_session_end),
                             (app.aboutToQuit, win._stop_background)):
            try:
                signal.disconnect(slot)
            except TypeError:
                pass        # not connected: the check below reports it
    _restart_poll(win)
    if not stopped:
        print("gui smoke: FAILED (quit left the poll thread running)")
        return False
    return True


def check_tray_wait(win, app) -> bool:
    """A --tray start without a tray host retries, then shows the window; a
    host that registers in time activates the tray instead."""
    from PyQt6.QtCore import QTimer
    from PyQt6.QtWidgets import QMessageBox

    from podstage.ui import tray as tray_mod

    saved = (tray_mod.TRAY_WAIT_MS, tray_mod.TRAY_WAIT_TRIES)
    ok = True
    try:
        # During the wait no window is visible: a dialog closed then must
        # not end the app; after the timeout the no-tray close returns.
        tray_mod.TRAY_WAIT_MS, tray_mod.TRAY_WAIT_TRIES = 200, 3
        win.hide()
        ctl = tray_mod.TrayController(win, app, available=lambda: False)
        shown: list = []
        dialogs: list = []
        ctl.wait_for_tray(lambda: shown.append(1))

        def dialog() -> None:
            msg = QMessageBox(QMessageBox.Icon.Critical, "podstage", "x")
            msg.show()
            QTimer.singleShot(50, msg.close)
            dialogs.append(msg)

        kept = _exec_for(app, 300, dialog)
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and not shown:
            app.processEvents()
            time.sleep(0.005)
        if not kept or not dialogs or not shown or not app.quitOnLastWindowClosed():
            print(f"gui smoke: FAILED (tray wait: dialog kept the app {kept}, "
                  f"window shown {bool(shown)}, quit on last close afterwards "
                  f"{app.quitOnLastWindowClosed()})")
            ok = False
        ctl.dispose()
        # The window shown (second start) and closed during the wait: the app
        # ends, the wait stops, nothing re-shows the closed window.
        tray_mod.TRAY_WAIT_MS, tray_mod.TRAY_WAIT_TRIES = 100, 5
        win.hide()
        ctl = tray_mod.TrayController(win, app, available=lambda: False)
        reshown: list = []
        ctl.wait_for_tray(lambda: reshown.append(1))

        def show_and_close() -> None:
            win.show()
            QTimer.singleShot(50, lambda: _wm_close(win))

        kept = _exec_for(app, 400, show_and_close)
        deadline = time.monotonic() + 0.8
        while time.monotonic() < deadline:
            app.processEvents()
            time.sleep(0.005)
        if kept or reshown or ctl.active or win.isVisible():
            print(f"gui smoke: FAILED (closed during the tray wait: app kept {kept}, "
                  f"re-shown {bool(reshown)}, tray active {ctl.active})")
            ok = False
        ctl.dispose()
        win._quitting = win._teardown_done = False
        _restart_poll(win)
        tray_mod.TRAY_WAIT_MS, tray_mod.TRAY_WAIT_TRIES = 10, 3
        for late, want_active in ((False, False), (True, True)):
            tries: list = []

            def available(late=late, tries=tries) -> bool:
                tries.append(1)
                return late and len(tries) > 2

            ctl = tray_mod.TrayController(win, app, available=available)
            shown: list = []
            ctl.wait_for_tray(lambda shown=shown: shown.append(1))
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline and not (shown or ctl.active):
                app.processEvents()
                time.sleep(0.005)
            if ctl.active != want_active or bool(shown) == want_active:
                print(f"gui smoke: FAILED (tray wait, late host {late}: active "
                      f"{ctl.active}, window shown {bool(shown)})")
                ok = False
            ctl.dispose()
    finally:
        tray_mod.TRAY_WAIT_MS, tray_mod.TRAY_WAIT_TRIES = saved
    return ok


def check_deferred_questions(win, app) -> bool:
    """A tray start asks the web question only once the window is shown,
    never over the hidden window, and never offers the login entry; a
    window start asks both at once."""
    from podstage.ui.app import schedule_questions

    asked: list = []
    win.ask_web_service = lambda: asked.append("web")
    win.offer_login_start = lambda: asked.append("login")
    ok = True

    def settle() -> None:
        for _ in range(3):
            app.processEvents()

    try:
        win.hide()
        schedule_questions(win, "ask", True)
        settle()
        hidden = list(asked)
        win.show()
        settle()
        win.hide()
        win.show()
        settle()
        if hidden or asked != ["web"]:
            print(f"gui smoke: FAILED (tray start questions: hidden {hidden}, "
                  f"after shows {asked})")
            ok = False
        asked.clear()
        schedule_questions(win, "ask", False)
        settle()
        if asked != ["web", "login"]:
            print(f"gui smoke: FAILED (window start questions {asked})")
            ok = False
    finally:
        del win.ask_web_service
        del win.offer_login_start
    return ok


def check_tray_notifications(win, app) -> bool:
    """One message per pairing id, a click opens the PIN dialog for that
    device; "ended" only without the user's own stop (F15); tray start and
    stop refusals are said, never a silent no-op."""
    from podstage.ui.pages import session_page as sp

    page = win.session_page
    if win.ctx.config.get("b") is None and not _seed_profiles(
            win, config.SessionConfig(name="b")):
        return False
    tray, messages = _tray(win, app, True)
    paired: list = []
    original_pair = page.pair_sandbox
    page.pair_sandbox = lambda name, device="": paired.append((name, device))
    workers, restore = _hook_page_actions(sp, page, {
        "stop": lambda name, cfg=None: None, "preview": lambda *a, **k: None})
    original_question = sp.QMessageBox.question
    sp.QMessageBox.question = staticmethod(
        lambda *a, **k: sp.QMessageBox.StandardButton.Yes)
    ok = True

    def expect(what: str, want: list[str]) -> None:
        nonlocal ok
        if messages != want:
            print(f"gui smoke: FAILED (tray {what}: messages {messages}, expected {want})")
            ok = False
        messages.clear()

    try:
        win.show()
        win._on_snapshot(_running())
        messages.clear()
        pending = [{"id": "1", "name": "steamdeck", "address": "192.168.1.50"}]
        win.poll.probed.emit(pending)
        win.poll.probed.emit(pending)
        expect("pairing", ["Moonlight client 'steamdeck' waits for pairing."])
        tray._on_message_clicked()
        if paired != [("b", "steamdeck")]:
            print(f"gui smoke: FAILED (pairing click opened {paired})")
            ok = False
        gone = monitor.Snapshot(False)
        win._on_snapshot(gone)
        expect("ended held", [])
        win._on_snapshot(gone)
        expect("ended", ["The session of 'b' ended."])
        # The user's own stop through the tray: worker done, then stopped.
        win._on_snapshot(_running())
        tray._stop("b")
        for fn, done in workers:
            fn()
            done(True, "")
        win._on_snapshot(_running())
        win._on_snapshot(gone)
        win._on_snapshot(gone)
        expect("own stop", [])
        if page.own_stop:
            print("gui smoke: FAILED (tray left own_stop set after the stopped snapshot)")
            ok = False
        # The same sandbox running again on the next poll (login handover,
        # Deck or web restart): no "ended". A later real end still ends.
        login = monitor.Snapshot(running=True, client_profile="b", backend="sunshine",
                                 login=True, logged_in=True)
        win._on_snapshot(login)
        win._on_snapshot(gone)
        win._on_snapshot(dataclasses.replace(login, login=False))
        win._on_snapshot(gone)
        expect("same sandbox restart", [])
        win._on_snapshot(gone)
        expect("end after restart", ["The session of 'b' ended."])
        # Remote-supplied names reach the message escaped (markup bodies).
        win._on_snapshot(_running())
        win.poll.probed.emit([{"id": "2", "name": "<a href='x'>deck</a>"}])
        expect("escaped pairing",
               ["Moonlight client '&lt;a href='x'&gt;deck&lt;/a&gt;' waits for pairing."])
        tray.notify_request({"id": "r", "name": "<b>deck</b>", "address": "a&b",
                             "check": 42})
        expect("escaped request", ["Allow device '&lt;b&gt;deck&lt;/b&gt;' (a&amp;b)?\n"
                                   + "Allow only if the device shows 42."])
        win._on_snapshot(monitor.Snapshot(False))
        messages.clear()
        # Refusals are said.
        tray._start("nope")
        expect("unknown sandbox", ["There is no sandbox 'nope'."])
        page._pending = "start"
        tray._start("b")
        expect("busy", ["A session is starting or stopping."])
        page._pending = None
        # A failing start from the tray is said; the same from the button
        # is not (the page shows it).
        def fail_start(req, cfg=None):
            raise RuntimeError("boom")

        sp.play.start_check = staticmethod(lambda req, cfg=None: [])
        sp.play.start = staticmethod(fail_start)
        for start in (lambda: tray._start("b"), lambda: page.start_sandbox("b")):
            workers.clear()
            start()
            for fn, done in workers:
                try:
                    fn()
                except RuntimeError as e:
                    done(False, str(e))
        expect("failed start", ["boom"])
    finally:
        sp.QMessageBox.question = original_question
        page.pair_sandbox = original_pair
        restore()
        tray.dispose()
    return ok


def main() -> int:
    from podstage.web import service

    # The window must never create the user unit; only ui.app.main does.
    unit_before = service.UNIT_FILE.exists()
    from podstage.core import runtime

    # The poll thread must not reach rootless podman through the temp
    # XDG_RUNTIME_DIR.
    runtime.status = lambda: runtime.RuntimeStatus(False)
    # Nothing here may reach the user manager or logind (systemctl,
    # systemd-run, loginctl through service._run and doctor._run): the live
    # web unit is not the smoke's. Status reads then see "inactive".
    from podstage.core import doctor

    blocked = {"systemctl", "systemd-run", "loginctl"}

    def no_systemctl(run):
        def guarded(cmd, *a, **k):
            if cmd and os.path.basename(cmd[0]) in blocked:
                return 1, f"gui smoke: {cmd[0]} blocked"
            return run(cmd, *a, **k)
        return guarded

    service._run = no_systemctl(service._run)
    doctor._run = no_systemctl(doctor._run)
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
    ok = check_profile_dialog_warns_on_a_retired_port() and ok
    ok = check_backend_switch(win) and ok
    ok = check_load_card_is_host_wide(win) and ok
    ok = check_pair_dialog_names_the_announced_host(win) and ok
    ok = check_desktop_warnings(win) and ok
    ok = check_start_sandbox_by_name(win) and ok
    ok = check_stop_confirm(win) and ok
    ok = check_setup_checked_signal(win) and ok
    ok = check_setup_badge_and_landing(win) and ok
    ok = check_session_login_button(win) and ok
    ok = check_session_continue_button(win) and ok
    ok = check_remote_close_checkbox(win) and ok
    ok = check_fix_all(win) and ok
    ok = check_at_login() and ok
    ok = check_login_offer(win) and ok
    ok = check_appimage_checkbox(win) and ok
    ok = check_sandbox_logins(win) and ok
    ok = check_games_stream_login(win) and ok
    ok = check_games_page() and ok
    ok = check_config_reload() and ok
    ok = check_web_service_card(win, app) and ok
    ok = check_web_listen_and_port(win, app) and ok
    ok = check_access_request_dialog(win, app) and ok
    ok = check_devices_page(win, app) and ok
    ok = check_single_instance(win, app) and ok
    ok = check_tray_icon(win, app) and ok
    ok = check_close_without_tray(win, app) and ok
    ok = check_tray_wait(win, app) and ok
    ok = check_quit_stops_threads(win, app) and ok
    ok = check_deferred_questions(win, app) and ok
    ok = check_tray_notifications(win, app) and ok
    ok = check_tray(win, app) and ok   # last: its quit paths stop the poll
    if _SPAWNED:
        print(f"gui smoke: FAILED (a check started a process: {_SPAWNED})")
        ok = False
    if service.UNIT_FILE.exists() and not unit_before:
        print("gui smoke: FAILED (building the window created the web service unit)")
        ok = False
    if win.poll is not None:
        win.poll.stop()
        win.poll.wait(5000)
    win._logs_page.shutdown()
    print("gui smoke: ok" if ok else "gui smoke: FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
