"""Offscreen GUI smoke test: builds the real main window, visits every page,
renders one frame, and checks the table invariants that a render alone cannot
see. Covers what pytest cannot, since the suite runs without PyQt6 and errors
in ui/ stay green there.

    QT_QPA_PLATFORM=offscreen python tools/gui_smoke.py

Runs against a throwaway XDG_CONFIG_HOME in English, so the result does not
depend on the machine's config.toml.
"""

import atexit
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
# Before the podstage imports: CONFIG_DIR derives from XDG_CONFIG_HOME at
# import time, and the label checks below expect the English source strings.
_CFG_HOME = tempfile.mkdtemp(prefix="podstage-gui-smoke-")
atexit.register(shutil.rmtree, _CFG_HOME, True)
os.environ["XDG_CONFIG_HOME"] = _CFG_HOME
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
from podstage.ui.app import MainWindow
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
    page = win._session_page
    original = page._profile
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for backend, expected in (("sunshine", "locked until"),
                                  ("moonshine", "follows the connected")):
            home = Path(tmp) / backend
            (home / ".cache/podstage").mkdir(parents=True)
            (home / ".cache/podstage/client-mode").write_text("1920 1080 60\n")
            sc = config.SessionConfig(name=backend, backend=backend,
                                      home=str(home), preview_interval_s=10)
            page._profile = lambda sc=sc: sc

            page._load_preview(sc)
            if not page._preview_interval.isEnabled():
                print(f"gui smoke: FAILED ({backend}: preview interval disabled)")
                ok = False
            page._update_thumbnail(True)
            # No thumb.png yet: the honest placeholder, not a refusal.
            if "preview" not in page._thumb.text().lower():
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
    sc = config.SessionConfig(name="probe", backend="sunshine")
    page._profile = lambda: sc
    ok = True
    try:
        page._load_backend(sc)
        if page._backend.currentData() != "sunshine":
            print(f"gui smoke: FAILED (backend box shows "
                  f"{page._backend.currentData()!r}, expected 'sunshine')")
            ok = False
        idx = page._backend.findData("moonshine")
        page._backend.setCurrentIndex(idx)          # as a click would
        if sc.backend != "moonshine":
            print(f"gui smoke: FAILED (picking moonshine left the profile at "
                  f"{sc.backend!r})")
            ok = False
        # isHidden(), not isVisible(): the page is not the current one in the
        # stack here, so every widget on it reports invisible regardless.
        if not page._sunshine_panel.isHidden() or page._moonshine_panel.isHidden():
            print("gui smoke: FAILED (quality panel did not follow the backend)")
            ok = False
    finally:
        page._profile = original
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
            sc = config.SessionConfig(name=name, backend=backend)
            page._profile = lambda sc=sc: sc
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
                           game_dirs=[str(root / "Games")])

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
    saved_root = config.SAVES_ROOT
    config.SAVES_ROOT = root / "vaults"
    try:
        return _check_games_page(root)
    finally:
        config.SAVES_ROOT = saved_root


def _check_games_page(root: Path) -> bool:
    from podstage.core import games
    from podstage.ui import theme
    from podstage.ui.pages import games_page

    g, sc, cfg = games_fixture(root)
    page = games_page.GamesPage(_StubCtx(cfg))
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

    dlg = games_page.ScanDialog(page, page._ctx, sc)
    for worker in list(dlg._pool):
        worker.wait(10000)
    QApplication.processEvents()
    names = [dlg._table.item(r, dlg.COL_NAME).text() for r in range(dlg._table.rowCount())]
    if names != ["Free Game", "Other"]:
        print(f"gui smoke: FAILED (scan dialog rows {names})")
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
    lock = games_page.HostLockDialog(page, [games.LockHit(g, 4242, "free.exe")],
                                     list)
    if shots:
        lock.grab().save(f"{shots}/games-lock.png")
        sc.games = []
        page._fill()
        QApplication.processEvents()
        page.grab().save(f"{shots}/games-empty.png")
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

    real_session, real_warning = games_page.Session, games_page.QMessageBox.warning
    games_page.Session = _RefusingSession
    games_page.QMessageBox.warning = staticmethod(
        lambda _parent, _title, text, *a, **k: shown.append(text))
    try:
        page._editor._sync_now.click()
        for worker in list(page._pool):
            worker.wait(10000)
        QApplication.processEvents()
    finally:
        games_page.Session = real_session
        games_page.QMessageBox.warning = real_warning
    if not any("session is not running" in t for t in shown):
        print(f"gui smoke: FAILED (refused sync showed {shown})")
        return False
    if not page._editor._sync_now.isEnabled():
        print("gui smoke: FAILED (Sync now stays disabled after a refusal)")
        return False
    return True


def main() -> int:
    app = QApplication(sys.argv)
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
    ok = check_backend_switch(win) and ok
    ok = check_load_card_is_host_wide(win) and ok
    ok = check_pair_dialog_names_the_announced_host(win) and ok
    ok = check_games_page() and ok
    if win._poll is not None:
        win._poll.stop()
        win._poll.wait(5000)
    win._logs_page.shutdown()
    print("gui smoke: ok" if ok else "gui smoke: FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
