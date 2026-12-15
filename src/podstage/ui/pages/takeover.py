"""Take over a desktop non-Steam shortcut into a sandbox game entry.

The dialogs render :mod:`core.takeover` results and write nothing: the
editor fills its form with the built entry, its Save persists it. Host reads
(``shortcuts.vdf``, the MO2 ini, the artwork walk of a modlist folder) run
on worker threads; a modlist root holds every mod, a walk there on the GUI
thread freezes the window. :class:`TakeoverSummaryDialog` confirms the
folder scan's takeovers. :class:`OwnCopiesCard` is the editor's view of the
entry's own copies. :class:`DesktopSteamDialog` asks the Session page what to
do when desktop Steam shares the sandbox's account.
"""

from __future__ import annotations

from datetime import datetime
from pathlib import Path

from PyQt6.QtCore import Qt, QUrl
from PyQt6.QtGui import QDesktopServices, QFont
from PyQt6.QtWidgets import (
    QAbstractItemView,
    QDialog,
    QFileDialog,
    QFrame,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QTableWidget,
    QVBoxLayout,
    QWidget,
)

from ... import config
from ...core import games, gamescan, hostshortcuts, takeover
from ...core.hostshortcuts import HostShortcut
from ...core.takeover import Takeover
from .. import tables
from ..i18n import tr
from ..widgets import ElideLabel
from ..workers import start_action


def _caption(text: str) -> QLabel:
    lab = QLabel(text)
    lab.setProperty("muted", True)
    lab.setWordWrap(True)
    return lab


def state_text(sc: config.SessionConfig, sh: HostShortcut,
               game_id: str | None) -> tuple[str, str]:
    """``(label, reason)`` of the State column; ``reason`` is the core's
    English refusal, "" for a ready shortcut."""
    state, reason = takeover.refusal(sc, sh, game_id)
    if state == "ready":
        if takeover.needs_library_rw(sc, sh):
            return tr("ready, needs library_rw"), ""
        return tr("ready"), ""
    if state == "no_prefix":
        return tr("never started on the desktop"), reason
    if state == "tool_missing":
        return tr("compat tool {tool} not installed",
                  tool=sh.tool or tr("(none set)")), reason
    if state == "taken":
        return tr("already taken over"), reason
    return reason, reason


class TakeoverDialog(QDialog):
    """The host's Windows-game shortcuts, those starting ``target`` or lying
    in its folder first. ``exec()`` Accepted leaves the chosen row's ready
    :class:`Takeover` in ``result_takeover``.

    ``steam_root`` None looks the host Steam up (on the worker).
    ``game_id`` is the edited entry: refilling it is no second takeover.
    """

    COL_NAME, COL_START, COL_TOOL, COL_STATE = range(4)

    def __init__(self, parent, sc: config.SessionConfig, target: str,
                 steam_root: Path | None = None, game_id: str | None = None) -> None:
        super().__init__(parent)
        self._sc = sc
        self._target = target
        self._steam_root = steam_root
        self._game_id = game_id or None
        self._pool: list = []
        self._items: list[HostShortcut] = []
        self._built: Takeover | None = None
        self._token = 0
        self._closed = False
        self.result_takeover: Takeover | None = None
        self.setWindowTitle(tr("Take over from the desktop"))
        self.resize(860, 520)
        root = QVBoxLayout(self)
        root.setSpacing(10)
        root.addWidget(_caption(tr(
            "Non-Steam shortcuts of the desktop's Steam that start a Windows "
            "game. The sandbox uses the game folder and the Wine prefix in "
            "place.")))

        self._table = QTableWidget(0, 4)
        self._table.setHorizontalHeaderLabels(
            [tr("Name"), tr("Start file"), tr("Compat tool"), tr("State")])
        hdr = self._table.horizontalHeader()
        hdr.setSectionResizeMode(self.COL_NAME, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(self.COL_START, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(self.COL_TOOL, QHeaderView.ResizeMode.ResizeToContents)
        hdr.setSectionResizeMode(self.COL_STATE, QHeaderView.ResizeMode.ResizeToContents)
        self._table.verticalHeader().setVisible(False)
        self._table.setSelectionBehavior(QAbstractItemView.SelectionBehavior.SelectRows)
        self._table.setSelectionMode(QAbstractItemView.SelectionMode.SingleSelection)
        self._table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        self._table.itemSelectionChanged.connect(self._on_pick)
        tables.setup(self._table)
        root.addWidget(self._table, 1)
        self._footer = _caption(tr("Reading the desktop shortcuts …"))
        root.addWidget(self._footer)

        box = QFrame()
        box.setProperty("card", True)
        lay = QVBoxLayout(box)
        lay.setContentsMargins(12, 10, 12, 10)
        self._detail = QLabel("")
        self._detail.setWordWrap(True)
        self._detail.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        lay.addWidget(self._detail)
        root.addWidget(box)

        foot = QHBoxLayout()
        foot.addStretch(1)
        cancel = QPushButton(tr("Cancel"))
        cancel.clicked.connect(self.reject)
        self._take = QPushButton(tr("Take over"))
        self._take.setProperty("primary", True)
        self._take.setEnabled(False)
        self._take.clicked.connect(self._on_take)
        foot.addWidget(cancel)
        foot.addWidget(self._take)
        root.addLayout(foot)
        self._read()

    # host reads
    def _read(self) -> None:
        box: list[hostshortcuts.HostShortcuts] = []

        def _work() -> str:
            box.append(hostshortcuts.read_host_shortcuts(self._steam_root))
            return "read"

        def _done(ok: bool, msg: str) -> None:
            if self._closed:
                return
            if not ok:
                self._footer.setText(tr("Reading the desktop shortcuts failed: {msg}",
                                        msg=msg))
                return
            self._fill(box[0])

        start_action(self._pool, _work, "Desktop shortcuts", _done)

    def _fill(self, found: hostshortcuts.HostShortcuts) -> None:
        self._items = takeover.order_for(found.items, self._target)
        first_ready = -1
        with tables.refilling(self._table):
            self._table.setRowCount(len(self._items))
            for r, sh in enumerate(self._items):
                label, reason = state_text(self._sc, sh, self._game_id)
                if first_ready < 0 and not reason:
                    first_ready = r
                exe = gamescan.home_relative(sh.exe)
                cells = (sh.name, exe, sh.tool or tr("(none set)"), label)
                for c, text in enumerate(cells):
                    item = tables.SortItem(text)
                    item.setToolTip(reason if c == self.COL_STATE and reason
                                    else str(sh.exe) if c == self.COL_START else text)
                    self._table.setItem(r, c, item)
                tables.tag(self._table, r, r)
        if found.reason:
            self._footer.setText(found.reason)
        elif found.other == 1:
            self._footer.setText(tr("1 other shortcut is not a Windows game."))
        elif found.other:
            self._footer.setText(tr("{n} other shortcuts are not Windows games.",
                                    n=found.other))
        elif not self._items:
            self._footer.setText(tr("No desktop shortcut starts a Windows game."))
        else:
            self._footer.hide()
        if self._items:
            self._table.selectRow(max(tables.row_of(self._table, first_ready), 0))
        else:
            self._detail.setText(tr("Nothing to take over."))

    def _on_pick(self) -> None:
        """Build the chosen row on a worker: the build reads the MO2 ini and
        walks the game folder for artwork."""
        idx = tables.selected_index(self._table)
        self._token += 1
        token = self._token
        self._built = None
        self._take.setEnabled(False)
        if idx is None or idx >= len(self._items):
            self._detail.setText("")
            return
        sh = self._items[idx]
        self._detail.setText(tr("Reading {name} …", name=sh.name))
        box: list[Takeover] = []

        def _work() -> str:
            box.append(takeover.build(self._sc, sh, game_id=self._game_id))
            return "built"

        def _done(ok: bool, msg: str) -> None:
            if token != self._token:
                return   # another row was chosen meanwhile
            if not ok:
                self._detail.setText(tr("Reading {name} failed: {msg}",
                                        name=sh.name, msg=msg))
                return
            t = box[0]
            self._built = t
            self._detail.setText("\n".join(takeover.dry_run_lines(t)))
            self._take.setEnabled(t.state == "ready")

        start_action(self._pool, _work, "Takeover", _done)

    def _on_take(self) -> None:
        if self._built is None or self._built.state != "ready":
            return
        self.result_takeover = self._built
        self.accept()

    def done(self, result: int) -> None:
        # A QThread destroyed while it runs aborts the process; the bumped
        # token makes a result still queued skip the deleted widgets.
        for worker in list(self._pool):
            worker.wait()
        self._token += 1
        self._closed = True
        super().done(result)


class TakeoverSummaryDialog(QDialog):
    """What the folder scan's takeovers share with the desktop, shown before
    they are added. ``items`` are built takeovers with an entry. ``exec()``
    Accepted takes them over; Cancel adds nothing."""

    def __init__(self, parent, items: list[Takeover]) -> None:
        super().__init__(parent)
        self.setWindowTitle(tr("Take over from the desktop"))
        self.resize(720, 460)
        root = QVBoxLayout(self)
        root.setSpacing(10)
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setFrameShape(QFrame.Shape.NoFrame)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        body = QWidget()
        scroll.setWidget(body)
        lay = QVBoxLayout(body)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(8)
        for t in items:
            if t.entry is not None:
                lay.addWidget(self._game(t, t.entry))
        lay.addStretch(1)
        root.addWidget(scroll, 1)
        if any(t.needs_library_rw for t in items):
            root.addWidget(_caption(tr(
                "Take over also switches this sandbox to library_rw.")))
        warn = QLabel(tr("Never run it on both sides at once. podstage checks at "
                         "session start."))
        warn.setWordWrap(True)
        warn.setProperty("status", "warn")
        root.addWidget(warn)
        foot = QHBoxLayout()
        foot.addStretch(1)
        cancel = QPushButton(tr("Cancel"))
        cancel.clicked.connect(self.reject)
        take = QPushButton(tr("Take over"))
        take.setProperty("primary", True)
        take.clicked.connect(self.accept)
        foot.addWidget(cancel)
        foot.addWidget(take)
        root.addLayout(foot)

    @staticmethod
    def lines(t: Takeover, g: config.GameEntry) -> list[str]:
        """The shared folders and prefix, compat tool and start, own copies
        of ``t``'s entry ``g``."""
        folders = [m.removesuffix(":rw") for m in g.mounts]
        if len(folders) == 1:
            shared = tr("Shared with the desktop: folder {folder}, prefix {prefix}",
                        folder=folders[0], prefix=g.shared_prefix)
        else:
            shared = tr("Shared with the desktop: folders {folders}, prefix {prefix}",
                        folders=", ".join(folders), prefix=g.shared_prefix)
        if t.mo2 is None:
            start = tr("Compat tool: {tool}  Starts: {start}", tool=g.compat_tool,
                       start=Path(games.expand(g.target)).name)
        elif t.start:
            start = tr("Compat tool: {tool}  Starts: {start} (through MO2)",
                       tool=g.compat_tool, start=t.start)
        else:
            start = tr("Compat tool: {tool}  Starts: the MO2 window",
                       tool=g.compat_tool)
        out = [shared, start]
        own = [Path(f).name for f in map(games.own_file_path, g.own_files) if f]
        if own:
            out.append(tr("Own copy in this sandbox: {files}", files=", ".join(own)))
        return out

    def _game(self, t: Takeover, g: config.GameEntry) -> QFrame:
        box = QFrame()
        box.setProperty("card", True)
        lay = QVBoxLayout(box)
        lay.setContentsMargins(12, 10, 12, 10)
        lay.setSpacing(4)
        name = QLabel(g.name)
        font = QFont(name.font())
        font.setBold(True)
        name.setFont(font)
        lay.addWidget(name)
        for line in self.lines(t, g):
            lab = QLabel(line)
            lab.setWordWrap(True)
            lab.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            lay.addWidget(lab)
        # Wrappers left out and the builder's notes: core text, English.
        for line in takeover.dry_run_lines(t)[1:]:
            lay.addWidget(_caption(line))
        return box


class DesktopSteamDialog(QDialog):
    """Desktop Steam runs with the sandbox's account and the sandbox has
    taken-over games (:meth:`Session.desktop_steam_conflict`). After
    ``exec()``, ``choice`` is "close" (close desktop Steam, then start),
    "force" (start, taken-over games left out) or "" (cancelled)."""

    def __init__(self, parent) -> None:
        super().__init__(parent)
        self.choice = ""
        self.setWindowTitle(tr("Desktop Steam is running"))
        self.setMinimumWidth(520)
        lay = QVBoxLayout(self)
        text = QLabel(tr("Desktop Steam is running with the same account. "
                         "Taken-over games fail on both sides while both run."))
        text.setWordWrap(True)
        lay.addWidget(text)
        lay.addWidget(_caption(tr("Start anyway leaves the taken-over games "
                                  "out of this session.")))
        row = QHBoxLayout()
        anyway = QPushButton(tr("Start anyway"))
        anyway.setProperty("danger", True)
        anyway.clicked.connect(lambda: self._pick("force"))
        close = QPushButton(tr("Close desktop Steam and start"))
        close.setProperty("primary", True)
        close.clicked.connect(lambda: self._pick("close"))
        cancel = QPushButton(tr("Cancel"))
        cancel.clicked.connect(self.reject)
        row.addWidget(anyway)
        row.addStretch(1)
        row.addWidget(close)
        row.addWidget(cancel)
        lay.addLayout(row)
        close.setDefault(True)
        close.setFocus()

    def _pick(self, choice: str) -> None:
        self.choice = choice
        self.accept()


class OwnCopiesCard(QFrame):
    """The edited entry's ``own_files``: per file the state of this
    sandbox's copy, Edit, Reset from desktop and remove; Add file below.

    The list is part of the form, Save persists it. Edit and Reset act on
    the copy at once, so only on saved lines in a live folder: on an
    unsaved line a discard orphans the copy (and a new entry has no id, the
    copy's key in ``config.own_copy_path``); outside a live folder the copy
    is never bound. A removed line's copy is deleted by the page after the
    Save: deleted before, a discarded edit would still lose the sandbox's
    settings in it.
    """

    def __init__(self) -> None:
        super().__init__()
        self.setProperty("card", True)
        lay = QVBoxLayout(self)
        lay.setContentsMargins(16, 12, 16, 16)
        lay.setSpacing(8)
        title = QLabel(tr("Own copies in this sandbox").upper())
        title.setProperty("cardTitle", True)
        lay.addWidget(title)
        self._rows = QVBoxLayout()
        self._rows.setSpacing(8)
        lay.addLayout(self._rows)
        row = QHBoxLayout()
        add = QPushButton(tr("Add file …"))
        add.clicked.connect(self._on_add)
        row.addWidget(add)
        row.addStretch(1)
        lay.addLayout(row)
        lay.addWidget(_caption(tr(
            "The session sees these files instead of the desktop's. Changes "
            "apply at the next session start.")))
        self._sandbox = ""
        self._files: list[str] = []
        self._saved: set[str] = set()
        self._entry = config.GameEntry(id="", name="")
        self._live: list[Path] = []
        self._start_dir = Path.home()

    # data in / out
    def load(self, sandbox: str, files: list[str], saved: list[str]) -> None:
        """Show ``files`` of an entry in ``sandbox``; ``saved`` are the
        lines of the stored entry (empty for a new one)."""
        self._sandbox = sandbox
        self._files = list(files)
        self._saved = {f for f in map(games.own_file_path, saved) if f}

    def files(self) -> list[str]:
        return list(self._files)

    def render(self, g: config.GameEntry, start_dir: Path) -> None:
        """Rows for the form's entry ``g`` (its ``own_files`` ignored, the
        card holds them). Shown while ``g`` shares a folder live, or lists
        a file: a file left in a read-only folder must stay removable."""
        self._entry = config.GameEntry.from_dict(g.to_dict())
        self._entry.own_files = list(self._files)
        self._start_dir = start_dir
        try:
            self._live = [r.path for r in games.game_mount_rows(g) if r.writable]
        except ValueError:
            self._live = []
        self.setVisible(bool(self._live or self._files))
        self._render_rows()

    # rows
    def _relative(self, host: str) -> str:
        """``host`` below the deepest live folder holding it."""
        p = Path(host)
        roots = [r for r in self._live if p.is_relative_to(r)]
        if not roots:
            return gamescan.home_relative(p)
        return str(p.relative_to(max(roots, key=lambda r: len(r.parts))))

    def _states(self) -> list[games.OwnFile]:
        g = self._entry
        if g.id and self._sandbox:
            return games.own_files_state(self._sandbox, g)
        # A new entry has no id yet, so no copy either.
        out = []
        for f in map(games.own_file_path, g.own_files):
            if f:
                odd = games.not_regular_file(Path(f))
                out.append(games.OwnFile(Path(f), Path(), None,
                                         not odd and not Path(f).exists(), odd))
        return out

    def _render_rows(self) -> None:
        while self._rows.count():
            w = self._rows.takeAt(0).widget()
            if w is not None:
                w.hide()   # deleteLater waits for the event loop
                w.deleteLater()
        for st in self._states():
            host = str(st.host)
            probe = config.GameEntry.from_dict(self._entry.to_dict())
            probe.own_files = [host]
            if not (self._entry.id and self._sandbox and host in self._saved):
                why = tr("Save the game first")
            elif games.own_file_problems(probe):
                why = tr("Its folder is not shared live in the session")
            else:
                why = ""
            row = QWidget()
            col = QVBoxLayout(row)
            col.setContentsMargins(0, 0, 0, 0)
            col.setSpacing(2)
            top = QHBoxLayout()
            path = ElideLabel(self._relative(host), Qt.TextElideMode.ElideLeft)
            path.setProperty("mono", True)
            path.setToolTip(host)
            top.addWidget(path, 1)
            drop = QPushButton("✕")
            drop.setToolTip(tr("Remove own copy"))
            drop.setAccessibleName(tr("Remove own copy"))
            drop.clicked.connect(lambda _=False, h=host: self._on_drop(h))
            top.addWidget(drop)
            col.addLayout(top)
            low = QHBoxLayout()
            if st.not_regular:
                state = QLabel(tr("not applied, a link or a folder on the "
                                  "desktop"))
                state.setProperty("status", "warn")
            elif st.desktop_missing:
                state = QLabel(tr("gone on the desktop"))
                state.setProperty("status", "warn")
            elif st.copied is not None:
                state = _caption(tr("changed {date}", date=datetime.fromtimestamp(
                    st.copied).strftime("%Y-%m-%d")))
            else:
                state = _caption(tr("not copied yet"))
            low.addWidget(state, 1)
            edit = QPushButton(tr("Edit"))
            edit.setEnabled(not why and not st.not_regular
                            and (st.copied is not None or not st.desktop_missing))
            edit.clicked.connect(lambda _=False, h=host: self._on_edit(h))
            reset = QPushButton(tr("Reset from desktop"))
            reset.setEnabled(not why and not st.desktop_missing
                             and not st.not_regular)
            reset.clicked.connect(lambda _=False, h=host: self._on_reset(h))
            for b in (edit, reset):
                b.setToolTip(why)
                low.addWidget(b)
            col.addLayout(low)
            self._rows.addWidget(row)

    # actions
    def _on_edit(self, host: str) -> None:
        try:
            copy = games.ensure_own_copy(self._sandbox, self._entry, Path(host))
        except OSError as e:
            QMessageBox.warning(self, tr("Own copies in this sandbox"),
                                tr("Copying failed: {msg}", msg=str(e)))
            return
        self._render_rows()
        if not QDesktopServices.openUrl(QUrl.fromLocalFile(str(copy))):
            QMessageBox.warning(self, tr("Own copies in this sandbox"),
                                tr("No application opens {path}.", path=copy))

    def _on_reset(self, host: str) -> None:
        answer = QMessageBox.question(self, tr("Reset from desktop"), tr(
            "Copy the desktop's {name} over this sandbox's copy? The "
            "sandbox's changes to it are lost.", name=Path(host).name))
        if answer != QMessageBox.StandardButton.Yes:
            return
        try:
            games.reset_own_copy(self._sandbox, self._entry, Path(host))
        except OSError as e:
            QMessageBox.warning(self, tr("Own copies in this sandbox"),
                                tr("Copying failed: {msg}", msg=str(e)))
        self._render_rows()

    def _on_drop(self, host: str) -> None:
        answer = QMessageBox.question(self, tr("Remove own copy"), tr(
            "Remove {name} from the own copies? Save deletes this sandbox's "
            "copy; the desktop file stays.", name=Path(host).name))
        if answer != QMessageBox.StandardButton.Yes:
            return
        self._files = [x for x in self._files if games.own_file_path(x) != host]
        self._entry.own_files = list(self._files)
        self.setVisible(bool(self._live or self._files))
        self._render_rows()

    def _on_add(self) -> None:
        start = self._start_dir if self._start_dir.is_dir() else Path.home()
        path, _ = QFileDialog.getOpenFileName(self, tr("Add file …"), str(start))
        if not path:
            return
        line = takeover.own_entries([path])[0]
        host = games.own_file_path(line)
        if any(games.own_file_path(x) == host for x in self._files):
            QMessageBox.warning(self, tr("Add file …"),
                                tr("{path} is listed already.", path=host))
            return
        probe = config.GameEntry.from_dict(self._entry.to_dict())
        probe.own_files = [line]
        problems = games.own_file_problems(probe)
        if problems:
            text = problems[0].removeprefix(f"game {probe.id!r}, ")
            QMessageBox.warning(self, tr("Add file …"), text[:1].upper() + text[1:])
            return
        self._files.append(line)
        self._entry.own_files = list(self._files)
        self._render_rows()
