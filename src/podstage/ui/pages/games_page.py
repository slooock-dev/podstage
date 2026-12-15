"""Games page: non-Steam games per sandbox.

A cover grid of the selected sandbox's games with an editor beside it, a
folder scan that suggests entries (desktop shortcuts among them taken over),
and an empty state with the ways to get a first game in. Everything saves to
config.toml; core.games.sync writes it into the sandbox Steam at the next
session start. The editor also holds the
game's save sync: folder pairs, vault status, conflicts and snapshots
(core.savesync); actions on a vault go through Session.save_command.
"""

from __future__ import annotations

import dataclasses
import html
import os
import zlib
from datetime import UTC, datetime
from pathlib import Path

from PyQt6.QtCore import QEvent, QRect, QSettings, QSize, Qt, pyqtSignal
from PyQt6.QtGui import QColor, QFont, QIcon, QPainter, QPixmap
from PyQt6.QtWidgets import (
    QAbstractItemView,
    QButtonGroup,
    QCheckBox,
    QDialog,
    QFileDialog,
    QFormLayout,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QHeaderView,
    QInputDialog,
    QLabel,
    QLineEdit,
    QListView,
    QListWidget,
    QListWidgetItem,
    QMenu,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QStackedWidget,
    QStyledItemDelegate,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from ... import config
from ...config import GameEntry
from ...core import (
    games,
    gamescan,
    hostshortcuts,
    mo2,
    provisioner,
    runtime,
    sandbox,
    savesync,
    takeover,
)
from ...core.actions import ActionError, FieldErrors, StartRequest, app_config, play
from ...core.actions import games as game_actions
from ...core.hostshortcuts import HostShortcut
from .. import codes, tables, theme
from ..i18n import tr
from ..widgets import ComboBox, ElideLabel, card
from ..workers import start_action
from .sandbox_page import blocker_errors
from .takeover import OwnCopiesCard, TakeoverDialog, TakeoverSummaryDialog, state_text

COVER = QSize(120, 180)
# Grid items: True when the game's save vault has an open conflict.
CONFLICT_ROLE = Qt.ItemDataRole.UserRole + 1
# Grid items: True when the game is taken over from the desktop.
DESKTOP_ROLE = Qt.ItemDataRole.UserRole + 4
# Folder table rows: the access core derives for the folder (None for an
# added one), and whether the loaded entry listed the folder in its mounts.
DEFAULT_ROLE = Qt.ItemDataRole.UserRole + 2
LISTED_ROLE = Qt.ItemDataRole.UserRole + 3
_TILE_COLOURS = ("#2b3a55", "#3a2b55", "#2b5546", "#553a2b", "#4a2b3f",
                 "#2b4a55", "#454a2b", "#3f3f4a")


def kind_label(kind: str) -> str:
    return codes.game_kind_text(kind)


def short_kind_label(kind: str) -> str:
    return {"proton": tr("Proton"), "umu": "umu", "native": tr("Linux")}.get(kind, kind)


def status_label(status: str) -> str:
    return codes.game_status_text(status)


def _art_path(g: GameEntry, slot: str) -> Path | None:
    raw = g.art.get(slot, "").strip()
    if not raw:
        return None
    p = Path(games.expand(raw))
    return p if p.is_file() else None


def cover_pixmap(name: str, art: Path | None, size: QSize = COVER) -> QPixmap:
    """The game's cover cropped to ``size``, else a tile with its name."""
    if art is not None:
        src = QPixmap(str(art))
        if not src.isNull():
            scaled = src.scaled(size, Qt.AspectRatioMode.KeepAspectRatioByExpanding,
                                Qt.TransformationMode.SmoothTransformation)
            x = (scaled.width() - size.width()) // 2
            y = (scaled.height() - size.height()) // 2
            return scaled.copy(x, y, size.width(), size.height())
    pix = QPixmap(size)
    pix.fill(QColor(_TILE_COLOURS[zlib.crc32(name.encode()) % len(_TILE_COLOURS)]))
    if size.height() < 100:
        return pix  # too small for a readable name
    p = QPainter(pix)
    p.setPen(QColor(theme.FG))
    font = QFont()
    font.setPointSize(10)
    font.setBold(True)
    p.setFont(font)
    p.drawText(pix.rect().adjusted(8, 8, -8, -8),
               Qt.AlignmentFlag.AlignCenter | Qt.TextFlag.TextWordWrap, name)
    p.end()
    return pix


def mark_cover(pix: QPixmap, conflict: bool, desktop: bool) -> QPixmap:
    """``pix`` with its badges stacked in the top left corner: "Saves
    differ" for an open save conflict, "Desktop" for a taken-over game. The
    tile text has no room for them: a long status elides them away."""
    badges = [(tr("Saves differ"), theme.WARN, theme.BG)] if conflict else []
    if desktop:
        badges.append((tr("Desktop"), theme.ACCENT, theme.FG))
    if not badges:
        return pix
    out = QPixmap(pix)
    p = QPainter(out)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    font = QFont()
    font.setPointSize(8)
    font.setBold(True)
    p.setFont(font)
    fm = p.fontMetrics()
    y = 6
    for label, fill, ink in badges:
        text = fm.elidedText(label, Qt.TextElideMode.ElideRight, out.width() - 22)
        rect = QRect(6, y, fm.horizontalAdvance(text) + 10, fm.height() + 4)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(fill))
        p.drawRoundedRect(rect, 4, 4)
        p.setPen(QColor(ink))
        p.drawText(rect, Qt.AlignmentFlag.AlignCenter, text)
        y += rect.height() + 4
    p.end()
    return out


def saves_when(ts: float | None) -> str:
    """Local time of ``ts``: the clock alone today, else date and clock."""
    if not ts:
        return tr("never")
    t = datetime.fromtimestamp(ts)
    if t.date() == datetime.now().date():
        return t.strftime("%H:%M")
    return t.strftime("%Y-%m-%d %H:%M")


def snapshot_texts(name: str, sandbox: str, held: set[str]) -> tuple[str, str, str]:
    """``(when, what, side)`` of a vault snapshot named
    ``<UTC stamp>-<side>-<reason>``; an unknown name is shown as it is."""
    parts = name.split("-", 2)
    try:
        ts = datetime.strptime(parts[0], "%Y%m%dT%H%M%SZ").replace(tzinfo=UTC)
    except ValueError:
        return name, "", ""
    if len(parts) < 3 or parts[1] not in ("host", "sandbox"):
        return saves_when(ts.timestamp()), name, ""
    side = tr("Host") if parts[1] == "host" else sandbox
    reason = parts[2]
    if name in held:
        what = tr("{side}, kept for the open conflict", side=side)
    elif reason == "conflict":
        what = tr("{side}, at a conflict", side=side)
    elif reason == "sync":
        what = tr("{side}, before it was overwritten", side=side)
    elif reason == "restore":
        what = tr("{side}, before a restore", side=side)
    else:
        what = f"{side}, {reason}"
    return saves_when(ts.timestamp()), what, parts[1]


def _caption(text: str) -> QLabel:
    lab = QLabel(text)
    lab.setProperty("muted", True)
    lab.setWordWrap(True)
    return lab


# -- artwork slot -------------------------------------------------------------


def _combo(table: QTableWidget, row: int, col: int) -> ComboBox:
    """The combo box a table cell holds (set with setCellWidget)."""
    w = table.cellWidget(row, col)
    assert isinstance(w, ComboBox)
    return w


class ArtSlot(QLabel):
    """One picture of an entry: click to pick, drop a file, right-click to
    clear. Pictures from the game's folder come first in the picker."""

    changed = pyqtSignal()

    def __init__(self, label: str, size: QSize, start_dir) -> None:
        super().__init__()
        self._label = label
        self._size = size
        self._start_dir = start_dir   # callable → folder the picker opens in
        self.path = ""
        self.setFixedSize(size)
        self.setAcceptDrops(True)
        self.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.setWordWrap(True)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setToolTip(tr("Click to pick, drop a picture, right-click to remove."))
        self.setAccessibleName(label)
        self._render()

    def set_path(self, path: str) -> None:
        self.path = path
        self._render()

    def _render(self) -> None:
        p = Path(games.expand(self.path)) if self.path else None
        if p is not None and p.is_file():
            pix = QPixmap(str(p))
            if not pix.isNull():
                self.setPixmap(pix.scaled(self._size, Qt.AspectRatioMode.KeepAspectRatio,
                                          Qt.TransformationMode.SmoothTransformation))
                self.setStyleSheet(f"border: 1px solid {theme.BORDER}; border-radius: 4px;")
                return
        self.setPixmap(QPixmap())
        self.setText(self._label)
        self.setStyleSheet(f"border: 1px dashed {theme.FAINT}; border-radius: 4px; "
                           f"color: {theme.MUTED}; font-size: 10px;")

    def mousePressEvent(self, event) -> None:
        if event.button() == Qt.MouseButton.LeftButton:
            path, _ = QFileDialog.getOpenFileName(
                self, self._label, str(self._start_dir()),
                tr("Pictures (*.png *.jpg *.jpeg)"))
            if path:
                self.set_path(gamescan.home_relative(Path(path)))
                self.changed.emit()
        elif event.button() == Qt.MouseButton.RightButton and self.path:
            menu = QMenu(self)
            act = menu.addAction(tr("Remove picture"))
            if menu.exec(event.globalPosition().toPoint()) is act:
                self.set_path("")
                self.changed.emit()

    def dragEnterEvent(self, event) -> None:
        urls = event.mimeData().urls()
        if urls and urls[0].toLocalFile().lower().endswith(games.ART_EXTS):
            event.acceptProposedAction()

    def dropEvent(self, event) -> None:
        self.set_path(gamescan.home_relative(Path(event.mimeData().urls()[0].toLocalFile())))
        self.changed.emit()


# -- editor -------------------------------------------------------------------


def origin_label(origin: str) -> str:
    return {"target": tr("from start file"), "workdir": tr("from working folder"),
            "prefix": tr("from prefix"), "added": tr("added")}.get(origin, origin)


class SavePairRow(QFrame):
    """One save folder pair: host folder with Browse, session path.

    An empty session path is stored empty (core.games derives it); the
    placeholder shows what it derives to.
    """

    changed = pyqtSignal()
    focused = pyqtSignal(object)
    browse = pyqtSignal(object)
    drop = pyqtSignal(object)

    def __init__(self, host: str, sandbox: str) -> None:
        super().__init__()
        grid = QGridLayout(self)
        grid.setContentsMargins(10, 8, 10, 8)
        grid.setHorizontalSpacing(8)
        grid.setVerticalSpacing(6)
        self.host = QLineEdit(host)
        self.host.setAccessibleName(tr("Save folder on the host"))
        self.host.setPlaceholderText(tr("folder on the host, e.g. ~/.local/share/SomeGame"))
        self.sandbox = QLineEdit(sandbox)
        self.sandbox.setAccessibleName(tr("Save folder in the session"))
        for edit in (self.host, self.sandbox):
            edit.setStyleSheet(f"font-family: {theme.MONO}; font-size: 12px;")
            edit.textChanged.connect(self.changed)
            edit.installEventFilter(self)
        browse = QPushButton(tr("Browse …"))
        browse.clicked.connect(lambda: self.browse.emit(self))
        drop = QPushButton("✕")
        drop.setToolTip(tr("Remove folder pair"))
        drop.setAccessibleName(tr("Remove folder pair"))
        drop.clicked.connect(lambda: self.drop.emit(self))
        for col, text in enumerate((tr("Host"), tr("Sandbox"))):
            lab = QLabel(text)
            lab.setProperty("muted", True)
            grid.addWidget(lab, col, 0)
        grid.addWidget(self.host, 0, 1)
        grid.addWidget(browse, 0, 2)
        grid.addWidget(drop, 0, 3)
        grid.addWidget(self.sandbox, 1, 1, 1, 3)
        grid.setColumnStretch(1, 1)
        self.set_selected(False)

    def set_selected(self, on: bool) -> None:
        colour = theme.ACCENT if on else theme.BORDER
        self.setStyleSheet(f"SavePairRow {{ border: 1px solid {colour}; "
                           "border-radius: 6px; }")

    def eventFilter(self, obj, event) -> bool:
        if event.type() == QEvent.Type.FocusIn:
            self.focused.emit(self)
        return False



class GameEditor(QWidget):
    """Edits a copy of one entry; ``saved``/``removed`` report to the page."""

    saved = pyqtSignal(object, object)   # (new entry, original or None)
    removed = pyqtSignal(object)
    copy_requested = pyqtSignal(object)
    # (action, arg) for Session.save_command: resolve host|sandbox,
    # restore <snapshot>, sync
    saves_action = pyqtSignal(str, str)

    def __init__(self) -> None:
        super().__init__()
        self._orig: GameEntry | None = None
        self._entry = GameEntry(id="", name="")
        self._home = Path()
        self._sandbox_name = ""
        self._sc: config.SessionConfig | None = None
        # Set by a takeover of an official Proton into an overlay sandbox:
        # the page switches the sandbox to library_rw with the Save.
        self.library_rw_pending = False
        self._mo2: mo2.Mo2Info | None = None
        self._extra_mounts: list[str] = []
        self._saves_status: dict | None = None
        self._pair_rows: list[SavePairRow] = []
        self._current_pair: SavePairRow | None = None
        self._busy = False
        self._last_note = ""
        self._loading = False
        self._build()

    # layout
    def _build(self) -> None:
        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(10)

        head = QHBoxLayout()
        self._name = QLineEdit()
        self._name.setPlaceholderText(tr("Name in Big Picture"))
        self._name.setAccessibleName(tr("Name"))
        self._name.setStyleSheet("font-size: 15px; font-weight: 600;")
        self._status = QLabel("")
        head.addWidget(self._name, 1)
        head.addWidget(self._status)
        root.addLayout(head)

        # save conflict banner
        self._conflict = QFrame()
        self._conflict.setProperty("card", True)
        self._conflict.setStyleSheet(f"QFrame {{ border-color: {theme.WARN}; }}")
        cl = QVBoxLayout(self._conflict)
        cl.setContentsMargins(14, 12, 14, 12)
        cl.setSpacing(8)
        self._conflict_title = QLabel()
        self._conflict_title.setProperty("status", "warn")
        self._conflict_title.setStyleSheet("font-weight: 600;")
        self._conflict_title.setWordWrap(True)
        cl.addWidget(self._conflict_title)
        cl.addWidget(_caption(tr(
            "Both sides changed since the last sync. Nothing was overwritten; "
            "the sandbox plays its own copy until you choose.")))
        self._conflict_pending = _caption("")
        cl.addWidget(self._conflict_pending)
        row = QHBoxLayout()
        self._keep_host = QPushButton(tr("Keep host"))
        self._keep_host.clicked.connect(lambda: self.saves_action.emit("resolve", "host"))
        self._keep_sandbox = QPushButton()
        self._keep_sandbox.clicked.connect(
            lambda: self.saves_action.emit("resolve", "sandbox"))
        row.addWidget(self._keep_host)
        row.addWidget(self._keep_sandbox)
        row.addStretch(1)
        cl.addLayout(row)
        cl.addWidget(_caption(tr("The other state stays as a snapshot.")))
        self._conflict.hide()
        root.addWidget(self._conflict)

        # START
        frame, lay = card(tr("Start"))
        kinds = QHBoxLayout()
        self._kind_group = QButtonGroup(self)
        self._kind_btns: dict[str, QPushButton] = {}
        for kind in ("proton", "umu", "native"):
            b = QPushButton(kind_label(kind))
            b.setCheckable(True)
            b.setProperty("segment", True)
            self._kind_group.addButton(b)
            self._kind_btns[kind] = b
            kinds.addWidget(b)
            b.toggled.connect(self._on_kind)
        kinds.addStretch(1)
        lay.addLayout(kinds)
        form = QFormLayout()
        form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.AllNonFixedFieldsGrow)
        self._target = QLineEdit()
        browse = QPushButton(tr("Browse …"))
        browse.clicked.connect(self._on_browse_target)
        row = QHBoxLayout()
        row.addWidget(self._target, 1)
        row.addWidget(browse)
        self._target_label = QLabel(tr("Start file"))
        form.addRow(self._target_label, row)
        self._takeover_row = QWidget()
        col = QVBoxLayout(self._takeover_row)
        col.setContentsMargins(0, 0, 0, 0)
        col.setSpacing(4)
        row = QHBoxLayout()
        self._takeover_btn = QPushButton(tr("Take over from the desktop …"))
        self._takeover_btn.clicked.connect(self._on_takeover)
        row.addWidget(self._takeover_btn)
        row.addStretch(1)
        col.addLayout(row)
        self._takeover_note = _caption("")
        self._takeover_note.hide()
        col.addWidget(self._takeover_note)
        self._takeover_label = QLabel("")
        form.addRow(self._takeover_label, self._takeover_row)
        self._starts = ComboBox()
        self._starts.setAccessibleName(tr("Starts"))
        self._starts.activated.connect(self._on_starts)
        self._starts_label = QLabel(tr("Starts"))
        form.addRow(self._starts_label, self._starts)
        self._args = QLineEdit()
        self._args.setPlaceholderText(tr("optional"))
        form.addRow(tr("Arguments"), self._args)
        self._workdir = QLineEdit()
        self._workdir.setPlaceholderText(tr("folder of the start file"))
        form.addRow(tr("Working folder"), self._workdir)
        self._tool = ComboBox()
        self._tool.setEditable(True)
        self._tool_label = QLabel(tr("Compat tool"))
        form.addRow(self._tool_label, self._tool)
        self._shared_row = QWidget()
        col = QVBoxLayout(self._shared_row)
        col.setContentsMargins(0, 0, 0, 0)
        col.setSpacing(2)
        self._shared_path = ElideLabel("", Qt.TextElideMode.ElideLeft)
        self._shared_path.setProperty("mono", True)
        col.addWidget(self._shared_path)
        row = QHBoxLayout()
        row.addWidget(_caption(tr("(the desktop's, used in place)")), 1)
        detach = QPushButton(tr("Detach"))
        detach.clicked.connect(self._on_detach)
        row.addWidget(detach)
        col.addLayout(row)
        self._shared_label = QLabel(tr("Shared prefix"))
        form.addRow(self._shared_label, self._shared_row)
        self._prefix = QLineEdit()
        self._prefix.setPlaceholderText(tr("WINEPREFIX, e.g. ~/Games/SomeGame/pfx"))
        self._prefix_label = QLabel(tr("Wine prefix"))
        form.addRow(self._prefix_label, self._prefix)
        lay.addLayout(form)
        root.addWidget(frame)

        # FOLDERS
        frame, lay = card(tr("Folders in the session"))
        self._folders = QTableWidget(0, 3)
        self._folders.setHorizontalHeaderLabels([tr("Folder"), tr("Origin"), tr("Access")])
        hdr = self._folders.horizontalHeader()
        hdr.setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(1, QHeaderView.ResizeMode.ResizeToContents)
        hdr.setSectionResizeMode(2, QHeaderView.ResizeMode.ResizeToContents)
        self._folders.verticalHeader().setVisible(False)
        self._folders.setSelectionBehavior(QAbstractItemView.SelectionBehavior.SelectRows)
        self._folders.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        self._folders.setMinimumHeight(110)
        tables.setup(self._folders)
        lay.addWidget(self._folders)
        row = QHBoxLayout()
        add = QPushButton(tr("Add folder …"))
        add.clicked.connect(self._on_add_folder)
        self._drop_folder = QPushButton(tr("Remove folder"))
        self._drop_folder.clicked.connect(self._on_remove_folder)
        row.addWidget(add)
        row.addWidget(self._drop_folder)
        row.addStretch(1)
        lay.addLayout(row)
        lay.addWidget(_caption(tr(
            "Folders the game reads stay read-only: its writes land in the "
            "sandbox. Write access writes through to the host, needed for a "
            "prefix shared with the desktop. For saves, use Saves below.")))
        root.addWidget(frame)

        # OWN COPIES
        self._own = OwnCopiesCard()
        root.addWidget(self._own)

        # ENVIRONMENT
        frame, lay = card(tr("Environment"))
        self._env = QTableWidget(0, 2)
        self._env.setHorizontalHeaderLabels([tr("Variable"), tr("Value")])
        self._env.horizontalHeader().setSectionResizeMode(1, QHeaderView.ResizeMode.Stretch)
        self._env.verticalHeader().setVisible(False)
        self._env.setMinimumHeight(90)
        # Sorting is off while a cell is edited: the row stays under the
        # cursor until the edit ends.
        self._env_delegate = _EditDelegate(self._env)
        self._env.setItemDelegate(self._env_delegate)
        tables.setup(self._env)
        lay.addWidget(self._env)
        row = QHBoxLayout()
        add = QPushButton(tr("Add variable"))
        add.clicked.connect(lambda: self._add_env_row("", "", edit=True))
        rm = QPushButton(tr("Remove variable"))
        rm.clicked.connect(lambda: self._env.removeRow(self._env.currentRow()))
        row.addWidget(add)
        row.addWidget(rm)
        row.addStretch(1)
        lay.addLayout(row)
        lay.addWidget(_caption(tr(
            "${HOST_HOME} is your home on the desktop, ${SANDBOX_HOME} the "
            "sandbox's home in the session ($HOME there).")))
        root.addWidget(frame)

        # LOCK / AUTOSTART
        frame, lay = card(tr("Desktop and session"))
        form = QFormLayout()
        self._lock = QLineEdit()
        self._lock.setPlaceholderText(tr("process pattern (regex), e.g. [g]ame[.]exe"))
        form.addRow(tr("Warn if this runs on the desktop"), self._lock)
        lay.addLayout(form)
        self._lock_note = _caption(tr("The shared prefix is always checked."))
        lay.addWidget(self._lock_note)
        self._autostart = QCheckBox(tr("Start with the session"))
        lay.addWidget(self._autostart)
        root.addWidget(frame)

        # ARTWORK
        frame, lay = card(tr("Artwork"))
        row = QHBoxLayout()
        self._art: dict[str, ArtSlot] = {
            "grid": ArtSlot(tr("Cover 2:3"), QSize(80, 120), self._art_dir),
            "wide": ArtSlot(tr("Wide 92:43"), QSize(150, 70), self._art_dir),
            "hero": ArtSlot(tr("Hero 96:31"), QSize(186, 60), self._art_dir),
            "logo": ArtSlot(tr("Logo"), QSize(110, 60), self._art_dir),
        }
        row.addWidget(self._art["grid"], 0, Qt.AlignmentFlag.AlignTop)
        col = QVBoxLayout()
        col.addWidget(self._art["wide"])
        col.addWidget(self._art["hero"])
        col.addWidget(self._art["logo"])
        row.addLayout(col)
        row.addStretch(1)
        lay.addLayout(row)
        root.addWidget(frame)

        # SAVES
        frame, lay = card(tr("Saves"))
        title = lay.itemAt(0).widget()
        lay.removeWidget(title)
        head = QHBoxLayout()
        head.addWidget(title)
        head.addStretch(1)
        self._saves_state = QLabel("")
        head.addWidget(self._saves_state)
        self._sync_now = QPushButton(tr("Sync now"))
        self._sync_now.setToolTip(tr("Push the saves of games that ended and "
                                     "apply a pending choice (running session)"))
        self._sync_now.clicked.connect(lambda: self.saves_action.emit("sync", ""))
        head.addWidget(self._sync_now)
        lay.insertLayout(0, head)
        self._pairs_box = QVBoxLayout()
        self._pairs_box.setSpacing(6)
        lay.addLayout(self._pairs_box)
        self._save_problems = QLabel("")
        self._save_problems.setProperty("status", "fail")
        self._save_problems.setWordWrap(True)
        self._save_problems.setTextInteractionFlags(
            Qt.TextInteractionFlag.TextSelectableByMouse)
        self._save_problems.hide()
        lay.addWidget(self._save_problems)
        row = QHBoxLayout()
        self._find_saves = QPushButton(tr("Find save folder …"))
        self._find_saves.clicked.connect(self._on_find_saves)
        self._add_pair_btn = QPushButton(tr("Add folder pair"))
        self._add_pair_btn.clicked.connect(
            lambda: self._select_pair(self._add_pair("", "")))
        row.addWidget(self._find_saves)
        row.addWidget(self._add_pair_btn)
        row.addStretch(1)
        lay.addLayout(row)
        self._saves_details = QLabel("")
        self._saves_details.setWordWrap(True)
        self._saves_details.setTextInteractionFlags(
            Qt.TextInteractionFlag.TextSelectableByMouse)
        self._saves_details.hide()
        lay.addWidget(self._saves_details)
        self._saves_note = _caption(tr(
            "Synced at every game start and end; the host holds the truth. "
            "Before anything is overwritten, the old state goes into a "
            "snapshot. Changed folders apply at the next session start."))
        lay.addWidget(self._saves_note)
        self._saves_shared = _caption(tr(
            "Shared prefix: saves are the desktop's, no sync"))
        lay.addWidget(self._saves_shared)
        root.addWidget(frame)

        # SNAPSHOTS
        self._snap_card, lay = card(tr("Snapshots"))
        self._snapshots = QVBoxLayout()
        self._snapshots.setSpacing(2)
        self._snapshot_names: list[str] = []
        lay.addLayout(self._snapshots)
        lay.addWidget(_caption(tr(
            "The last {n} are kept, and both sides of an open conflict.",
            n=savesync.KEEP_SNAPSHOTS)))
        self._snap_card.hide()
        root.addWidget(self._snap_card)

        # footer
        foot = QHBoxLayout()
        self._save = QPushButton(tr("Save"))
        self._save.setProperty("primary", True)
        self._save.clicked.connect(self._on_save)
        self._copy = QPushButton(tr("Copy to sandbox …"))
        self._copy.clicked.connect(lambda: self.copy_requested.emit(self._orig))
        self._remove = QPushButton(tr("Remove"))
        self._remove.setProperty("danger", True)
        self._remove.clicked.connect(self._on_remove)
        foot.addWidget(self._save)
        foot.addWidget(self._copy)
        foot.addStretch(1)
        foot.addWidget(self._remove)
        root.addLayout(foot)
        root.addStretch(1)

        for w in (self._target, self._workdir, self._prefix):
            w.editingFinished.connect(self._refresh_folders)
        for w in (self._target, self._args):
            w.editingFinished.connect(self._refresh_starts)

    # data in / out
    def load(self, g: GameEntry, home: Path, status: str, is_new: bool, *,
             sandbox_name: str = "", extra_mounts: list[str] | tuple[str, ...] = (),
             saves_status: dict | None = None,
             sc: config.SessionConfig | None = None) -> None:
        """``saves_status``: savesync.status of the game's vault, None for
        a new entry (no vault yet). ``sc`` is the sandbox, needed for a
        takeover."""
        self._orig = None if is_new else g
        self._home = home
        self._sc = sc
        self._sandbox_name = sandbox_name
        self._extra_mounts = list(extra_mounts)
        self._saves_status = saves_status
        self._last_note = ""
        self.library_rw_pending = False
        self._set_takeover_note("")
        self._status.setText(status_label(status) if status else "")
        self._remove.setVisible(not is_new)
        self._copy.setVisible(not is_new)
        self._keep_sandbox.setText(tr("Keep {sandbox}", sandbox=sandbox_name))
        self._show(g)

    def _show(self, g: GameEntry) -> None:
        """Fill the form with ``g``; fields without a widget stay in
        ``self._entry``."""
        self._loading = True
        self._entry = GameEntry.from_dict(g.to_dict())
        home = self._home
        self._name.setText(g.name)
        self._kind_btns.get(g.kind, self._kind_btns["proton"]).setChecked(True)
        self._target.setText(g.target)
        self._args.setText(g.args)
        self._workdir.setText(g.workdir)
        default = provisioner.default_compat_tool(home) or "proton_experimental"
        self._tool.clear()
        self._tool.addItem(tr("Sandbox default ({tool})", tool=default), "")
        for t in sorted(provisioner.usable_compat_tools(home)):
            self._tool.addItem(t, t)
        if g.compat_tool:
            i = self._tool.findData(g.compat_tool)
            if i < 0:
                self._tool.addItem(g.compat_tool, g.compat_tool)
                i = self._tool.count() - 1
            self._tool.setCurrentIndex(i)
        self._prefix.setText(g.prefix)
        with tables.refilling(self._env):
            self._env.setRowCount(0)
            for k, v in g.env.items():
                self._add_env_row(k, v)
        self._lock.setText(g.host_lock)
        self._autostart.setChecked(g.autostart)
        for slot, w in self._art.items():
            w.set_path(g.art.get(slot, ""))
        for r in list(self._pair_rows):
            self._drop_pair_row(r)
        self._current_pair = None
        for pair in g.saves:
            self._add_pair(pair.host, pair.sandbox)
        self._own.load(self._sandbox_name, g.own_files,
                       self._orig.own_files if self._orig is not None else [])
        # Rows of the entry shown before would be kept as the user's own
        # and replace this entry's mounts.
        self._folders.setRowCount(0)
        self._loading = False
        self._on_kind()
        self._refresh_folders()
        self._refresh_starts()
        self._render_saves_status()

    def entry(self) -> GameEntry:
        """The entry as the form shows it (fields without a widget kept)."""
        g = GameEntry.from_dict(self._entry.to_dict())
        g.name = self._name.text().strip()
        g.kind = next(k for k, b in self._kind_btns.items() if b.isChecked())
        g.target = self._target.text().strip()
        g.args = self._args.text().strip()
        g.workdir = self._workdir.text().strip()
        g.compat_tool = (self._tool.currentData() or "") if g.kind == "proton" else ""
        if g.kind == "proton" and self._tool.currentData() is None:
            g.compat_tool = self._tool.currentText().strip()
        g.prefix = self._prefix.text().strip() if g.kind == "umu" else ""
        g.env = {}
        # Saved in the order the variables were loaded or added, not the
        # view's sort.
        for r in sorted(range(self._env.rowCount()),
                        key=lambda r: tables.order_at(self._env, r)):
            k = (self._env.item(r, 0).text() if self._env.item(r, 0) else "").strip()
            if k:
                g.env[k] = self._env.item(r, 1).text() if self._env.item(r, 1) else ""
        g.host_lock = self._lock.text().strip()
        g.autostart = self._autostart.isChecked()
        for slot, w in self._art.items():
            if w.path:
                g.art[slot] = w.path
            else:
                g.art.pop(slot, None)
        g.mounts = self._mounts_from_table(g)
        g.saves = [config.SavePair(host=r.host.text().strip(),
                                   sandbox=r.sandbox.text().strip())
                   for r in self._pair_rows]
        g.own_files = self._own.files()
        return g

    def is_dirty(self) -> bool:
        if self._orig is None:
            return bool(self._name.text().strip() or self._target.text().strip())
        return self.entry().to_dict() != self._orig.to_dict()

    # behaviour
    def _on_kind(self) -> None:
        if self._loading:
            return
        kind = next((k for k, b in self._kind_btns.items() if b.isChecked()), "proton")
        self._tool.setVisible(kind == "proton")
        self._tool_label.setVisible(kind == "proton")
        self._prefix.setVisible(kind == "umu")
        self._prefix_label.setVisible(kind == "umu")
        self._show_takeover_rows()
        self._target_label.setText(tr("Program or script") if kind == "native"
                                   else tr("Windows exe"))
        self._find_saves.setToolTip(
            tr("Linux games: choose the folder with Browse …") if kind == "native"
            else tr("Lists the user folders of a Wine prefix, newest first"))
        self._refresh_folders()

    # takeover
    def _kind(self) -> str:
        return next((k for k, b in self._kind_btns.items() if b.isChecked()), "proton")

    def _show_takeover_rows(self) -> None:
        proton = self._kind() == "proton"
        shared = self._entry.shared_prefix.strip()
        self._shared_path.set_full_text(shared)
        for w, on in ((self._takeover_row, proton), (self._takeover_label, proton),
                      (self._starts, proton and self._mo2 is not None),
                      (self._starts_label, proton and self._mo2 is not None),
                      # Detach stays reachable on another kind: Save
                      # refuses a shared prefix there.
                      (self._shared_row, bool(shared)),
                      (self._shared_label, bool(shared)),
                      (self._lock_note, proton and bool(shared)),
                      (self._saves_shared, proton and bool(shared)),
                      (self._saves_note, not (proton and bool(shared)))):
            w.setVisible(on)
        self._takeover_btn.setEnabled(self._sc is not None)
        # The shared prefix is the desktop's: a save pair would sync it
        # against itself (games.save_problems refuses it at Save).
        locked = proton and bool(shared)
        self._find_saves.setEnabled(not locked and self._kind() != "native")
        self._add_pair_btn.setEnabled(not locked)
        for r in self._pair_rows:
            r.setEnabled(not locked)

    def _refresh_starts(self) -> None:
        """Offer MO2's executables when the start file is ModOrganizer.exe
        with its ini; the current one is the ``moshortcut://`` title in
        the arguments."""
        if self._loading:
            return
        raw = games.expand(self._target.text().strip())
        self._mo2 = mo2.read_mo2(Path(raw)) if raw.startswith("/") else None
        self._starts.clear()
        if self._mo2 is not None:
            for title in self._mo2.titles:
                self._starts.addItem(title, title)
            self._starts.addItem(tr("MO2 window"), "")
            current = takeover.mo2_start(self._args.text())
            i = self._starts.findData(current)
            if i < 0:
                self._starts.insertItem(0, current, current)
                i = 0
            self._starts.setCurrentIndex(i)
        self._show_takeover_rows()

    def _on_starts(self, _index: int) -> None:
        self._args.setText(takeover.with_mo2_start(
            self._args.text(), self._starts.currentData() or ""))

    def _set_takeover_note(self, text: str) -> None:
        self._takeover_note.setText(text)
        self._takeover_note.setVisible(bool(text))

    def _on_takeover(self) -> None:
        if self._sc is None:
            return
        dlg = TakeoverDialog(self, self._sc, self._target.text().strip(),
                             game_id=self._entry.id or None)
        if dlg.exec() and dlg.result_takeover is not None:
            self.apply_takeover(dlg.result_takeover)
        dlg.deleteLater()

    def apply_takeover(self, t: takeover.Takeover) -> bool:
        """Fill the form with ``t``'s entry; Save persists it. An official
        Proton in an overlay sandbox needs library_rw: declined, nothing is
        filled."""
        if t.entry is None:
            return False
        if t.needs_library_rw:
            answer = QMessageBox.question(self, tr("Take over from the desktop"), tr(
                "This game uses an official Proton. Switch this sandbox to "
                "library_rw?"))
            if answer != QMessageBox.StandardButton.Yes:
                self._set_takeover_note(tr(
                    "Not taken over: an overlay sandbox cannot share an "
                    "official Proton prefix."))
                return False
        self.library_rw_pending = t.needs_library_rw
        g = GameEntry.from_dict(t.entry.to_dict())
        g.id = self._entry.id
        g.autostart = self._autostart.isChecked()
        self._show(g)
        self._set_takeover_note(
            tr("Filled from the desktop shortcut. Save keeps it and switches "
               "this sandbox to library_rw.") if self.library_rw_pending
            else tr("Filled from the desktop shortcut. Save keeps it."))
        return True

    def _on_detach(self) -> None:
        answer = QMessageBox.question(self, tr("Detach the shared prefix"), tr(
            "The sandbox then starts an empty prefix of its own."))
        if answer != QMessageBox.StandardButton.Yes:
            return
        self._entry.shared_prefix = ""
        # Without the prefix the entry no longer stands for the desktop
        # shortcut: no Desktop badge, no drift checks.
        self._entry.desktop_appid = 0
        self.library_rw_pending = False
        self._set_takeover_note("")
        self._show_takeover_rows()
        self._refresh_folders()

    def _art_dir(self) -> Path:
        t = Path(games.expand(self._target.text().strip() or "~"))
        return t.parent if t.parent.is_dir() else Path.home()

    def _on_browse_target(self) -> None:
        start = self._art_dir()
        path, _ = QFileDialog.getOpenFileName(self, tr("Start file"), str(start))
        if path:
            self._target.setText(gamescan.home_relative(Path(path)))
            if not self._name.text().strip():
                self._name.setText(Path(path).parent.name)
            self._refresh_folders()
            self._refresh_starts()

    def _add_env_row(self, key: str, value: str, edit: bool = False) -> None:
        """Append a variable. ``edit``: select it and open its name for
        typing; sorting stays off until the edit ends, so the row does not
        jump away."""
        resort = self._env.isSortingEnabled()
        self._env.setSortingEnabled(False)
        r = self._env.rowCount()
        self._env.insertRow(r)
        self._env.setItem(r, 0, tables.SortItem(key))
        self._env.setItem(r, 1, tables.SortItem(value))
        tables.tag(self._env, r, 1 + max(
            (tables.order_at(self._env, i) for i in range(r)), default=-1))
        if edit:
            self._env.selectRow(r)
            self._env.scrollToItem(self._env.item(r, 0))
            self._env.editItem(self._env.item(r, 0))
            # No editor opened: nothing would turn sorting back on.
            if resort and (self._env.state()
                           != QAbstractItemView.State.EditingState):
                self._env.setSortingEnabled(True)
        elif resort:
            self._env.setSortingEnabled(True)

    def _access_combo(self, writable: bool, forced: bool = False) -> ComboBox:
        """``forced``: core mounts the folder writable whatever is chosen
        (a Wine prefix); the combo shows write and cannot change."""
        c = ComboBox()
        c.setMinimumWidth(90)
        c.addItem(tr("read"), False)
        c.addItem(tr("write"), True)
        c.setCurrentIndex(1 if writable or forced else 0)
        if forced:
            c.setEnabled(False)
            c.setToolTip(tr("Wine writes here: always mounted for writing"))
        c.currentIndexChanged.connect(self._check_saves)
        c.currentIndexChanged.connect(self._refresh_own)
        return c

    def _refresh_folders(self) -> None:
        if self._loading:
            return
        # Keep the user's access choices and added rows across a rebuild,
        # keyed by the expanded path the derived rows carry.
        current: dict[str, tuple[str, bool, bool]] = {}
        for r in self._folder_rows():
            item = self._folders.item(r, 0)
            current[str(Path(games.expand(item.text())))] = (
                item.data(Qt.ItemDataRole.UserRole),
                bool(_combo(self._folders, r, 2).currentData()),
                bool(item.data(LISTED_ROLE)))
        g = self.entry() if self._folders.rowCount() else self._entry
        probe = GameEntry.from_dict(g.to_dict())
        probe.mounts = []
        # [path, origin, writable, derived access (None: added), listed]
        rows: list[list] = []
        try:
            for row in games.game_mount_rows(probe):
                path = str(row.path)
                _origin, chosen, listed = current.get(path, ("", False, False))
                rows.append([path, row.origin, row.writable or chosen,
                             row.writable, listed])
        except ValueError:
            pass
        seen = {r[0] for r in rows}
        for m in (g.mounts if self._folders.rowCount() == 0 else []):
            p, writable = config.parse_extra_mount(games.expand(m))
            if str(p) in seen:
                for r in rows:
                    if r[0] == str(p):
                        r[2] = r[3] or writable
                        r[4] = True
            else:
                rows.append([str(p), "added", writable, None, False])
                seen.add(str(p))
        for path, (origin, writable, _listed) in current.items():
            if origin == "added" and path not in seen:
                rows.append([path, "added", writable, None, False])
                seen.add(path)
        with tables.refilling(self._folders):
            self._folders.setRowCount(0)
            for path, origin, writable, derived, listed in rows:
                item = self._append_folder(path, origin, writable, derived is True)
                item.setData(DEFAULT_ROLE, derived)
                item.setData(LISTED_ROLE, listed)
        self._check_saves()
        self._refresh_own()

    def _refresh_own(self) -> None:
        """Own copies follow the folders shared live."""
        if not self._loading:
            self._own.render(self.entry(), self._art_dir())

    def _folder_rows(self) -> list[int]:
        """View rows of the folder table in the order they were built or
        added, not the view's sort: the saved mounts keep that order."""
        return sorted(range(self._folders.rowCount()),
                      key=lambda r: tables.order_at(self._folders, r))

    def _append_folder(self, path: str, origin: str, writable: bool,
                       forced: bool) -> QTableWidgetItem:
        """Add a folder row at the end (sorting off meanwhile) and return its
        first cell."""
        r = self._folders.rowCount()
        self._folders.insertRow(r)
        item = tables.SortItem(gamescan.home_relative(Path(path)))
        item.setData(Qt.ItemDataRole.UserRole, origin)
        item.setToolTip(path)
        self._folders.setItem(r, 0, item)
        tables.tag(self._folders, r, 1 + max(
            (tables.order_at(self._folders, i) for i in range(r)), default=-1))
        self._folders.setItem(r, 1, tables.SortItem(origin_label(origin)))
        access = tables.SortItem()
        combo = self._access_combo(writable, forced)
        tables.bind_combo(access, combo)
        self._folders.setItem(r, 2, access)
        self._folders.setCellWidget(r, 2, combo)
        return item

    def _mounts_from_table(self, g: GameEntry) -> list[str]:
        if self._folders.rowCount() == 0:
            return list(g.mounts)
        out: list[str] = []
        for r in self._folder_rows():
            item = self._folders.item(r, 0)
            path = item.text()
            derived = item.data(DEFAULT_ROLE)
            writable = bool(_combo(self._folders, r, 2).currentData())
            # Derived rows come back on their own with their derived access;
            # stored are added rows, a changed access, and a writable line
            # the entry already had (a redundant prefix ":rw": dropping it
            # would make the entry dirty on load).
            if (item.data(Qt.ItemDataRole.UserRole) == "added"
                    or writable != bool(derived)
                    or (writable and item.data(LISTED_ROLE))):
                out.append(f"{path}:rw" if writable else path)
        return out

    def _on_add_folder(self) -> None:
        path = QFileDialog.getExistingDirectory(self, tr("Add folder …"), str(self._art_dir()))
        if not path:
            return
        with tables.refilling(self._folders):
            item = self._append_folder(path, "added", False, False)
        row = self._folders.row(item)
        self._folders.selectRow(row)
        self._folders.scrollToItem(item)
        self._check_saves()
        self._refresh_own()

    def _on_remove_folder(self) -> None:
        r = self._folders.currentRow()
        if r < 0:
            return
        if self._folders.item(r, 0).data(Qt.ItemDataRole.UserRole) != "added":
            QMessageBox.information(self, tr("Remove folder"), tr(
                "This folder comes from the start file, working folder or "
                "prefix and is always mounted."))
            return
        self._folders.removeRow(r)
        self._check_saves()
        self._refresh_own()

    # save sync
    def _add_pair(self, host: str, sandbox: str) -> SavePairRow:
        row = SavePairRow(host, sandbox)
        row.changed.connect(self._check_saves)
        row.focused.connect(self._select_pair)
        row.browse.connect(self._on_pair_browse)
        row.drop.connect(self.remove_pair)
        self._pair_rows.append(row)
        self._pairs_box.addWidget(row)
        self._check_saves()
        return row

    def _drop_pair_row(self, row: SavePairRow) -> None:
        self._pair_rows.remove(row)
        self._pairs_box.removeWidget(row)
        row.hide()   # deleteLater waits for the event loop
        row.deleteLater()
        if self._current_pair is row:
            self._current_pair = None

    def remove_pair(self, row: SavePairRow) -> None:
        self._drop_pair_row(row)
        self._check_saves()

    def _select_pair(self, row: SavePairRow | None) -> None:
        self._current_pair = row
        for r in self._pair_rows:
            r.set_selected(r is row and len(self._pair_rows) > 1)

    def _on_pair_browse(self, row: SavePairRow) -> None:
        self._select_pair(row)
        start = Path(games.expand(row.host.text().strip() or "~"))
        path = QFileDialog.getExistingDirectory(
            self, tr("Save folder on the host"),
            str(start if start.is_dir() else Path.home()))
        if not path:
            return
        row.host.setText(gamescan.home_relative(Path(path)))
        if not row.sandbox.text().strip():
            row.sandbox.setText(games.default_sandbox_path(self.entry(), row.host.text()))

    def apply_found(self, host: str | None, sandbox: str) -> None:
        """Fill the selected pair (a new one without a selection) with a
        "Find save folder" result; ``host`` None keeps its host folder."""
        row = self._current_pair if self._current_pair in self._pair_rows else None
        if row is None:
            row = self._add_pair("", "")
        if host is not None:
            row.host.setText(host)
        row.sandbox.setText(sandbox)
        self._select_pair(row)

    def _on_find_saves(self) -> None:
        row = self._current_pair if self._current_pair in self._pair_rows else None
        dlg = SaveScanDialog(self, self.entry(), self._home, self._sandbox_name,
                             row.host.text().strip() if row else "")
        if dlg.exec() and dlg.sandbox:
            self.apply_found(dlg.host, dlg.sandbox)
        dlg.deleteLater()

    def _check_saves(self) -> None:
        """Name broken pairs inline and block Save while there are any."""
        if self._loading:
            return
        g = self.entry()
        problems = games.save_problems(g, self._extra_mounts)
        tag = f"game {g.id!r}, "
        self._save_problems.setText("\n".join(
            p.removeprefix(tag)[:1].upper() + p.removeprefix(tag)[1:] for p in problems))
        self._save_problems.setVisible(bool(problems))
        self._save.setEnabled(not problems)
        self._save.setToolTip(tr("Fix the save folders first") if problems else "")
        for r in self._pair_rows:
            host = r.host.text().strip()
            r.sandbox.setPlaceholderText(
                games.default_sandbox_path(g, host) if host
                else tr("path in the session, derived from the host folder"))
        self._render_saves_details(g)

    def set_saves_status(self, status: dict | None) -> None:
        self._saves_status = status
        self._render_saves_status()

    def set_saves_busy(self, busy: bool, note: str = "") -> None:
        """Lock the vault actions while one runs; ``note`` replaces the
        last action's message."""
        self._busy = busy
        self._last_note = note
        self._render_saves_status()

    def _render_saves_status(self) -> None:
        st = self._saves_status
        saved = self._orig is not None and bool(self._orig.saves)
        conflict = bool(st) and st.get("status") == "conflict"
        if not saved or not st:
            self._saves_state.setText("")
        elif conflict:
            self._saves_state.setText(tr("● Conflict"))
            self._saves_state.setProperty("status", "warn")
        elif st.get("status") == "synced":
            self._saves_state.setText(tr("Synced {time}", time=saves_when(st.get("last_sync"))))
            self._saves_state.setProperty("status", "ok")
        else:
            self._saves_state.setText(tr("Not synced yet"))
            self._saves_state.setProperty("status", "info")
        theme.repolish(self._saves_state)

        self._conflict.setVisible(saved and conflict)
        if conflict:
            cs = [c for c in (st.get("conflicts") or {}).values() if isinstance(c, dict)]
            host_t = max((c.get("host_mtime") or 0 for c in cs), default=0)
            sb_t = max((c.get("sandbox_mtime") or 0 for c in cs), default=0)
            self._conflict_title.setText(tr(
                "Saves differ: host {host} | {sandbox} {time}",
                host=saves_when(host_t), sandbox=self._sandbox_name,
                time=saves_when(sb_t)))
            keep = st.get("pending_resolution")
            self._conflict_pending.setText(
                tr("Keeping {side} at the next session start.",
                   side=tr("host") if keep == "host" else self._sandbox_name)
                if keep else "")
            self._conflict_pending.setVisible(bool(keep))
        for b in (self._keep_host, self._keep_sandbox):
            b.setEnabled(not self._busy)
        self._sync_now.setVisible(saved)
        self._sync_now.setEnabled(not self._busy)
        self._render_snapshots()
        if not self._loading:
            self._render_saves_details(self.entry())

    def _render_snapshots(self) -> None:
        st = self._saves_status
        names = list(reversed(st.get("snapshots") or [])) if st else []
        self._snap_card.setVisible(self._orig is not None and bool(names))
        held = {n for c in ((st or {}).get("conflicts") or {}).values()
                if isinstance(c, dict)
                for n in (c.get("host_snapshot"), c.get("sandbox_snapshot")) if n}
        while self._snapshots.count():
            w = self._snapshots.takeAt(0).widget()
            if w is not None:
                w.hide()   # deleteLater waits for the event loop
                w.deleteLater()
        self._snapshot_names = names
        for name in names:
            when, what, side = snapshot_texts(name, self._sandbox_name, held)
            row = QWidget()
            h = QHBoxLayout(row)
            h.setContentsMargins(0, 0, 0, 0)
            lab = QLabel(when)
            lab.setToolTip(name)
            lab.setMinimumWidth(110)
            h.addWidget(lab)
            h.addWidget(_caption(what), 1)
            b = QPushButton(tr("Restore"))
            b.setEnabled(bool(side) and not self._busy)
            b.clicked.connect(lambda _=False, n=name, w=when, s=side:
                              self._on_restore(n, w, s))
            h.addWidget(b)
            self._snapshots.addWidget(row)

    def _on_restore(self, name: str, when: str, side: str) -> None:
        target = tr("host") if side == "host" else self._sandbox_name
        answer = QMessageBox.question(self, tr("Restore snapshot"), tr(
            "Restore the snapshot of {when} into {side}? The current state "
            "there goes into a snapshot first.", when=when, side=target))
        if answer == QMessageBox.StandardButton.Yes:
            self.saves_action.emit("restore", name)

    def _render_saves_details(self, g: GameEntry) -> None:
        """Running marker, pending choice, missing host folders, last note."""
        st = self._saves_status or {}
        lines: list[str] = []
        warn = False
        running = st.get("running")
        if isinstance(running, dict):
            if running.get("failed_at"):
                warn = True
                lines.append(tr("The sync after the game ended failed: {error}",
                                error=running.get("error", "")))
            else:
                lines.append(tr("Running in the session since {time}",
                                time=saves_when(running.get("since"))))
        keep = st.get("pending_resolution")
        if keep and st.get("status") != "conflict":
            lines.append(tr("Pending: keep {side} at the next session start",
                            side=tr("host") if keep == "host" else self._sandbox_name))
        if g.id and self._sandbox_name:
            for i, pair in enumerate(g.saves):
                host = games.host_save_path(pair)
                if not pair.host.strip() or not host.is_absolute() or host.is_dir():
                    continue
                verdict, reason = games.missing_host_folder(
                    host, games.pair_synced(self._sandbox_name, g, i))
                if verdict == "create":
                    lines.append(tr("Save folder {n}: {path} is created at the "
                                    "next session start", n=i + 1, path=host))
                elif verdict == "pending":
                    lines.append(tr("Pending: save folder {n} waits for its Wine "
                                    "prefix on the host (no drive_c yet)", n=i + 1))
                else:
                    warn = True
                    lines.append(tr("Save folder {n}: {path} {reason}",
                                    n=i + 1, path=host, reason=reason))
        if self._busy:
            lines.append(tr("Working …"))
        elif self._last_note:
            lines.append(self._last_note)
        self._saves_details.setText("\n".join(lines))
        self._saves_details.setProperty("status", "warn" if warn else "")
        self._saves_details.setProperty("muted", not warn)
        theme.repolish(self._saves_details)
        self._saves_details.setVisible(bool(lines))

    def _on_save(self) -> None:
        self.saved.emit(self.entry(), self._orig)

    def _on_remove(self) -> None:
        if self._orig is None:
            return
        answer = QMessageBox.question(self, tr("Remove game"), tr(
            "Remove '{name}' from this sandbox? Its shortcut and pictures "
            "disappear from Big Picture at the next session start; the game's "
            "files stay.", name=self._orig.name))
        if answer == QMessageBox.StandardButton.Yes:
            self.removed.emit(self._orig)


# -- scan dialog --------------------------------------------------------------


class _EditDelegate(QStyledItemDelegate):
    """Turns the table's sorting off while a cell is edited, on again when
    the editor closes."""

    def __init__(self, table: QTableWidget) -> None:
        super().__init__(table)
        self._table = table
        self.closeEditor.connect(self._on_close)

    def _on_close(self, *_args) -> None:
        try:
            self._table.setSortingEnabled(True)
        except RuntimeError:
            pass   # the table is already deleted (teardown)

    def createEditor(self, parent, option, index):
        self._table.setSortingEnabled(False)
        return super().createEditor(parent, option, index)


class ScanDialog(QDialog):
    """Folders to scan (the global game_dirs) and the suggestions found.

    A row whose folder holds a desktop shortcut's exe (or start folder)
    starts with that exe and takes the shortcut over while it is picked;
    a refused takeover is added as a plain entry. Accepted leaves the
    entries in ``added``, and ``library_rw`` True when the sandbox must
    switch to library_rw with them. ``steam_root`` None looks the host
    Steam up (on the worker).
    """

    COL_CHECK, COL_COVER, COL_NAME, COL_START, COL_KIND, COL_HINT = range(6)

    def __init__(self, parent, ctx, sc: config.SessionConfig,
                 steam_root: Path | None = None) -> None:
        super().__init__(parent)
        self._ctx = ctx
        self._sc = sc
        self._steam_root = steam_root
        self._pool: list = []
        self._found: list[gamescan.Suggestion] = []
        self._matches: dict[int, HostShortcut] = {}   # index into _found
        self._rows: list[gamescan.Suggestion] = []
        self._row_sh: list[HostShortcut | None] = []
        self._row_ready: list[bool] = []
        self._busy = False
        self._closed = False
        self._generation = 0      # bumped per table fill; row indices change
        self.added: list[GameEntry] = []
        self.library_rw = False
        self.setWindowTitle(tr("Scan folders"))
        self.resize(900, 560)
        root = QVBoxLayout(self)

        self._chips = QHBoxLayout()
        self._chips.setSpacing(6)
        root.addLayout(self._chips)

        self._table = QTableWidget(0, 6)
        self._table.setHorizontalHeaderLabels(
            ["", "", tr("Name"), tr("Starts with"), tr("Kind"), tr("Note")])
        hdr = self._table.horizontalHeader()
        for c in (self.COL_CHECK, self.COL_COVER, self.COL_KIND):
            hdr.setSectionResizeMode(c, QHeaderView.ResizeMode.ResizeToContents)
        hdr.setSectionResizeMode(self.COL_NAME, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(self.COL_START, QHeaderView.ResizeMode.Stretch)
        hdr.setSectionResizeMode(self.COL_HINT, QHeaderView.ResizeMode.ResizeToContents)
        self._table.verticalHeader().setVisible(False)
        self._table.verticalHeader().setDefaultSectionSize(54)
        self._table.setIconSize(QSize(32, 48))
        tables.setup(self._table)
        root.addWidget(self._table, 1)

        self._status = _caption("")
        root.addWidget(self._status)
        self._desktop_status = _caption("")
        self._desktop_status.hide()
        root.addWidget(self._desktop_status)
        foot = QHBoxLayout()
        self._show_ignored = QCheckBox(tr("Show ignored"))
        self._show_ignored.toggled.connect(self._fill)
        self._add = QPushButton(tr("Add games"))
        self._add.setProperty("primary", True)
        self._add.clicked.connect(self._on_add)
        cancel = QPushButton(tr("Cancel"))
        cancel.clicked.connect(self.reject)
        all_btn = QPushButton(tr("Select all"))
        all_btn.clicked.connect(lambda: self._set_all(Qt.CheckState.Checked))
        none_btn = QPushButton(tr("Select none"))
        none_btn.clicked.connect(lambda: self._set_all(Qt.CheckState.Unchecked))
        foot.addWidget(self._show_ignored)
        foot.addWidget(all_btn)
        foot.addWidget(none_btn)
        foot.addStretch(1)
        foot.addWidget(cancel)
        foot.addWidget(self._add)
        root.addLayout(foot)
        self._table.itemChanged.connect(self._update_count)
        self._render_chips()
        self._rescan()

    # folders
    def _render_chips(self) -> None:
        while self._chips.count():
            w = self._chips.takeAt(0).widget()
            if w is not None:
                w.deleteLater()
        self._chips.addWidget(QLabel(tr("Folders:")))
        for d in self._ctx.config.game_dirs:
            chip = QPushButton(f"{d}  ✕")
            chip.setToolTip(tr("Remove this folder from the scan"))
            chip.setAccessibleName(tr("Remove folder {path}", path=d))
            chip.clicked.connect(lambda _=False, d=d: self._drop_dir(d))
            self._chips.addWidget(chip)
        add = QPushButton(tr("+ Folder"))
        add.clicked.connect(self._add_dir)
        self._chips.addWidget(add)
        self._chips.addStretch(1)

    def _add_dir(self) -> None:
        path = QFileDialog.getExistingDirectory(self, tr("Folder with games"), str(Path.home()))
        if not path:
            return
        d = gamescan.home_relative(Path(path))
        if d not in self._ctx.config.game_dirs:
            self._ctx.config.game_dirs.append(d)
            self._ctx.save()
        self._render_chips()
        self._rescan()

    def _drop_dir(self, d: str) -> None:
        if d in self._ctx.config.game_dirs:
            self._ctx.config.game_dirs.remove(d)
            self._ctx.save()
        self._render_chips()
        self._rescan()

    # scan
    def _rescan(self) -> None:
        dirs = [Path(d) for d in self._ctx.config.game_dirs]
        if not dirs:
            self._found = []
            self._matches = {}
            self._fill()
            self._status.setText(tr("Add a folder that holds your games."))
            return
        self._status.setText(tr("Scanning …"))
        self._add.setEnabled(False)
        box: list = []
        games_now = list(self._sc.games)
        steam_root = self._steam_root
        # Sandbox HOMEs stay fenced as on the web: they hold Steam's own exes.
        fence = game_actions.fenced(app_config())

        def _scan() -> str:
            found = gamescan.scan(dirs, games_now, fence=fence)
            # Host reads stay on this worker (shortcuts.vdf, resolving every
            # shortcut's paths). A host without Steam or with an unreadable
            # file yields a reason, never an exception: the scan still shows.
            host = hostshortcuts.read_host_shortcuts(steam_root)
            usable = [i for i, s in enumerate(found) if not s.ignored]
            hits = takeover.match_scan([found[i] for i in usable], host.items)
            box.append((found, {usable[k]: sh for k, sh in hits.items()}, host.reason))
            return "scanned"

        def _done(ok: bool, msg: str) -> None:
            if self._closed:
                return
            if not ok:
                self._status.setText(tr("Scan failed: {msg}", msg=msg))
                return
            self._found, self._matches, reason = box[0]
            self._desktop_status.setText(tr("Desktop shortcuts: {reason}", reason=reason))
            self._desktop_status.setVisible(bool(reason))
            self._fill()

        start_action(self._pool, _scan, "Scan", _done)

    def _hint(self, s: gamescan.Suggestion) -> str:
        if s.present:
            return tr("Already in this sandbox")
        if s.ignored:
            return tr("Nothing to start found")
        parts = []
        if s.art.get("grid"):
            parts.append(tr("Cover in folder"))
        if s.more_exe:
            parts.append(tr("{n} more exe", n=s.more_exe))
        if s.linux_build:
            parts.append(tr("Also a Linux build here"))
        if s.installer:
            parts.append(tr("Looks like an installer"))
        return " | ".join(parts)

    def _fill(self) -> None:
        self._generation += 1
        self._table.blockSignals(True)
        shown = [i for i, s in enumerate(self._found)
                 if self._show_ignored.isChecked() or not s.ignored]
        rows = [self._found[i] for i in shown]
        self._rows = rows
        self._row_sh = [None if self._found[i].present else self._matches.get(i)
                        for i in shown]
        self._row_ready = [sh is not None and takeover.refusal(self._sc, sh)[0] == "ready"
                           for sh in self._row_sh]
        with tables.refilling(self._table):
            self._table.setRowCount(len(rows))
            for r, s in enumerate(rows):
                usable = not s.present and not s.ignored
                sh = self._row_sh[r]
                check = tables.CheckItem()
                check.setFlags(Qt.ItemFlag.ItemIsUserCheckable | Qt.ItemFlag.ItemIsEnabled
                               if usable else Qt.ItemFlag.NoItemFlags)
                # A refused takeover starts unchecked: checked, it becomes a
                # plain entry.
                pick = self._row_ready[r] if sh is not None else not s.installer
                check.setCheckState(Qt.CheckState.Checked if usable and pick
                                    else Qt.CheckState.Unchecked)
                check.setData(Qt.ItemDataRole.AccessibleTextRole, s.name)
                self._table.setItem(r, self.COL_CHECK, check)
                tables.tag(self._table, r, r)
                cover = tables.SortItem("", int(bool(s.art.get("grid"))))
                cover.setIcon(QIcon(cover_pixmap(s.name, s.art.get("grid"), QSize(32, 48))))
                cover.setFlags(Qt.ItemFlag.ItemIsEnabled)
                self._table.setItem(r, self.COL_COVER, cover)
                # A takeover keeps the desktop's name; a refused one is a plain
                # row (folder name, best start file), as with `game scan --add`.
                name = tables.SortItem(sh.name if sh is not None and usable
                                       and self._row_ready[r] else s.name)
                if not usable:
                    name.setFlags(Qt.ItemFlag.NoItemFlags)
                self._table.setItem(r, self.COL_NAME, name)
                start = ComboBox()
                for c in self._start_candidates(s, sh if self._row_ready[r] else None):
                    start.addItem(self._start_label(s, c.path), c)
                start.setEnabled(usable)
                self._table.setCellWidget(r, self.COL_START, start)
                start_key = tables.SortItem()
                tables.bind_combo(start_key, start)
                self._table.setItem(r, self.COL_START, start_key)
                kind = ComboBox()
                kind.setMinimumWidth(170)
                for k in config.GAME_KINDS:
                    kind.addItem(kind_label(k), k)
                if start.count():
                    kind.setCurrentIndex(config.GAME_KINDS.index(start.currentData().kind))
                kind.setEnabled(usable)
                start.currentIndexChanged.connect(
                    lambda _i, r=r, start=start, kind=kind: self._on_start(r, start, kind))
                self._table.setCellWidget(r, self.COL_KIND, kind)
                kind_key = tables.SortItem()
                tables.bind_combo(kind_key, kind)
                self._table.setItem(r, self.COL_KIND, kind_key)
                hint = tables.SortItem()
                hint.setFlags(Qt.ItemFlag.ItemIsEnabled if usable else Qt.ItemFlag.NoItemFlags)
                self._table.setItem(r, self.COL_HINT, hint)
                if usable:
                    self._show_row_takeover(r)
                else:
                    hint.setText(self._hint(s))
        self._table.blockSignals(False)
        if self._ctx.config.game_dirs:
            self._status.setText(tr("{n} folder(s) found.", n=len(rows)))
        self._update_count()

    @staticmethod
    def _start_candidates(s: gamescan.Suggestion,
                          sh: HostShortcut | None) -> list[gamescan.Candidate]:
        """``s``'s candidates, the exe of the shortcut ``sh`` (taken over)
        first, added when the scan did not list it (a start-folder match)."""
        if sh is None:
            return list(s.candidates)
        exe = os.path.realpath(sh.exe)
        own = next((c for c in s.candidates if os.path.realpath(c.path) == exe),
                   gamescan.Candidate(sh.exe, "proton", 0, 0))
        return [own, *(c for c in s.candidates if c is not own)]

    @staticmethod
    def _start_label(s: gamescan.Suggestion, path: Path) -> str:
        if path.is_relative_to(s.folder):
            return str(path.relative_to(s.folder))
        return gamescan.home_relative(path)

    def _row(self, i: int) -> int:
        """View row of scan row ``i``: the table may be sorted, so rows are
        addressed by list index and mapped here."""
        return tables.row_of(self._table, i)

    def _takes_over(self, r: int) -> bool:
        """Scan row ``r`` takes its desktop shortcut over: matched, not
        refused, started with the shortcut's exe."""
        return (self._row_sh[r] is not None and self._row_ready[r]
                and _combo(self._table, self._row(r), self.COL_START).currentIndex() == 0)

    def _on_start(self, r: int, start: ComboBox, kind: ComboBox) -> None:
        kind.setCurrentIndex(config.GAME_KINDS.index(start.currentData().kind))
        self._show_row_takeover(r)

    def _show_row_takeover(self, r: int) -> None:
        """Note and kind of a usable row: a takeover runs the shortcut's
        Proton, its kind is fixed; another start file is a plain entry. A
        refused takeover names its state whatever the start file."""
        s, sh = self._rows[r], self._row_sh[r]
        kind = _combo(self._table, self._row(r), self.COL_KIND)
        hint = self._table.item(self._row(r), self.COL_HINT)
        if self._takes_over(r):
            kind.setCurrentIndex(config.GAME_KINDS.index("proton"))
        kind.setEnabled(not self._takes_over(r))
        if sh is None or (self._row_ready[r] and not self._takes_over(r)):
            hint.setText(self._hint(s))
            hint.setToolTip("")
            return
        label, reason = state_text(self._sc, sh, None)
        if reason:
            text = tr("Desktop shortcut: {state}", state=label)
        elif takeover.needs_library_rw(self._sc, sh):
            text = tr("Desktop shortcut: take over (needs library_rw)")
        else:
            text = tr("Desktop shortcut: take over")
        hint.setText(text)
        hint.setToolTip(reason)

    def _checked(self) -> list[int]:
        """Scan rows ticked, in scan order whatever the table's sort (the
        order the games are added in)."""
        out: list[int] = []
        for r in range(self._table.rowCount()):
            idx = tables.index_at(self._table, r)
            if idx is not None and self._table.item(r, self.COL_CHECK).checkState() \
                    == Qt.CheckState.Checked:
                out.append(idx)
        return sorted(out)

    def _set_all(self, state: Qt.CheckState) -> None:
        """Check or uncheck every shown row that can be added."""
        with tables.refilling(self._table):
            for r in range(self._table.rowCount()):
                item = self._table.item(r, self.COL_CHECK)
                if item.flags() & Qt.ItemFlag.ItemIsUserCheckable:
                    item.setCheckState(state)

    def _update_count(self, *_args) -> None:
        n = len(self._checked())
        self._add.setText(tr("Add {n} game(s)", n=n))
        self._add.setEnabled(n > 0 and not self._busy)

    def _on_add(self) -> None:
        """Build the picked takeovers on a worker (MO2 ini, artwork walk of
        the game folder), then :meth:`_finish`."""
        rows = self._checked()
        picks = [(r, sh, self._table.item(self._row(r), self.COL_NAME).text())
                 for r in rows if self._takes_over(r)
                 and (sh := self._row_sh[r]) is not None]
        if not picks:
            self._finish(rows, {})
            return
        self._busy = True
        self._update_count()
        status = self._status.text()
        self._status.setText(tr("Reading the desktop shortcuts …"))
        box: dict[int, takeover.Takeover] = {}
        sc = self._sc
        generation = self._generation

        def _work() -> str:
            for r, sh, name in picks:
                box[r] = takeover.build(sc, sh, name=name)
            return "built"

        def _done(ok: bool, msg: str) -> None:
            if self._closed:
                return
            self._busy = False
            self._update_count()
            if generation != self._generation:
                return   # rescanned meanwhile: the rows are other games now
            if not ok:
                self._status.setText(tr("Reading the desktop shortcuts failed: {msg}",
                                        msg=msg))
                return
            self._status.setText(status)
            self._finish(rows, box)

        start_action(self._pool, _work, "Takeover", _done)

    def _finish(self, rows: list[int], built: dict[int, takeover.Takeover]) -> None:
        """Add ``rows``: built takeovers after one library_rw question,
        validation and the summary, the rest as plain entries. No to the
        question unchecks the rows that need it and adds nothing; a failed
        validation or Cancel adds nothing."""
        ready = {r: t for r, t in built.items() if t.entry is not None}
        need = [r for r, t in ready.items() if t.needs_library_rw]
        if need:
            answer = QMessageBox.question(self, tr("Take over from the desktop"), tr(
                "Official Proton: {names}. Switch this sandbox to library_rw?",
                names=", ".join(
                    self._table.item(self._row(r), self.COL_NAME).text() for r in need)))
            if answer != QMessageBox.StandardButton.Yes:
                self._table.blockSignals(True)
                with tables.refilling(self._table):
                    for r in need:
                        row = self._row(r)
                        self._table.item(row, self.COL_CHECK).setCheckState(
                            Qt.CheckState.Unchecked)
                        self._table.item(row, self.COL_HINT).setText(tr(
                            "Not taken over: an overlay sandbox cannot share an "
                            "official Proton prefix."))
                self._table.blockSignals(False)
                self._update_count()
                return
        taken = {g.id for g in self._sc.games}
        added: list[GameEntry] = []
        for r in rows:
            t = ready.get(r)
            if t is not None and t.entry is not None:
                g = GameEntry.from_dict(t.entry.to_dict())
                g.id = config.game_slug(g.name, taken)
            else:
                # Plain rows, a picked refused takeover among them.
                s = self._rows[r]
                row = self._row(r)
                cand = _combo(self._table, row, self.COL_START).currentData()
                g = s.to_entry(taken, cand, self._table.item(row, self.COL_NAME).text())
                g.kind = _combo(self._table, row, self.COL_KIND).currentData()
            taken.add(g.id)
            added.append(g)
        # The checks of editor Save and `game scan --add`, before the
        # summary: an entry failing them would stop the session start (two
        # takeovers suggesting one own file, a mount podman refuses).
        probe = dataclasses.replace(self._sc, games=[*self._sc.games, *added])
        try:
            probe.validate_games()
            for x in probe.games:
                games.game_mount_rows(x)
        except ValueError as e:
            QMessageBox.warning(self, tr("Not added"), str(e))
            return
        if ready:
            dlg = TakeoverSummaryDialog(self, [ready[r] for r in sorted(ready)])
            accepted = dlg.exec()
            dlg.deleteLater()
            if not accepted:
                return
        self.added = added
        self.library_rw = bool(need)
        self.accept()

    def done(self, result: int) -> None:
        # A QThread destroyed while it runs aborts the process; the flag
        # makes a result still queued skip the closed dialog.
        for worker in list(self._pool):
            worker.wait()
        self._closed = True
        super().done(result)


# -- save folder scan ---------------------------------------------------------


def _size_text(n: float) -> str:
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024
    return ""


def own_prefixes(g: GameEntry, home: Path, sandbox_name: str) -> list[tuple[str, Path, str]]:
    """``(label, folder on the host, side)`` of the game's own Wine prefix
    when it exists: in the sandbox (proton, umu without a host prefix) at
    ``home``, or the entry's umu prefix on the host."""
    return [(tr("Sandbox {name} | {path}", name=sandbox_name, path=shown)
             if side == "sandbox" else
             tr("Host | {path} (the entry's prefix)", path=shown), path, side)
            for path, side, shown in game_actions.own_prefixes(g, home)]


class SaveScanDialog(QDialog):
    """Save-like folders of a Wine prefix (games.prefix_save_candidates).

    Offers the game's own prefix (:func:`own_prefixes`) and any prefix the
    user picks. The choice is ``sandbox``
    (``${PREFIX}/drive_c/users/steamuser/<folder>``) and ``host``: the
    folder's real path for a host prefix, None for a sandbox prefix (the
    sandbox holds no host folder; the pair keeps its own).
    """

    def __init__(self, parent, g: GameEntry, home: Path, sandbox_name: str,
                 current_host: str) -> None:
        super().__init__(parent)
        self._pool: list = []
        self._home = home
        self._sandbox_name = sandbox_name
        self._current_host = current_host
        self._prefixes: list[tuple[Path, str]] = []
        self._found: list[games.SaveCandidate] = []
        self._side = ""
        self._token = 0
        self.host: str | None = None
        self.sandbox = ""
        self.setWindowTitle(tr("Find save folder: {name}", name=g.name or g.id))
        self.resize(820, 520)
        root = QVBoxLayout(self)
        root.setSpacing(10)
        root.addWidget(_caption(tr(
            "A Wine prefix usually belongs to one game, so its user folders "
            "show where it saves. Newest changes first.")))

        root.addWidget(QLabel(tr("Prefix to scan")))
        row = QHBoxLayout()
        self._prefix = ComboBox()
        self._prefix.setAccessibleName(tr("Prefix to scan"))
        self._prefix.currentIndexChanged.connect(self._scan)
        other = QPushButton(tr("Other prefix …"))
        other.clicked.connect(self._on_other)
        row.addWidget(self._prefix, 1)
        row.addWidget(other)
        root.addLayout(row)
        self._note = _caption("")
        self._note.hide()
        root.addWidget(self._note)

        self._table = QTableWidget(0, 4)
        self._table.setHorizontalHeaderLabels(
            [tr("Folder in the prefix"), tr("Files"), tr("Size"), tr("Changed")])
        hdr = self._table.horizontalHeader()
        hdr.setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        for c in (1, 2, 3):
            hdr.setSectionResizeMode(c, QHeaderView.ResizeMode.ResizeToContents)
        self._table.verticalHeader().setVisible(False)
        self._table.setSelectionBehavior(QAbstractItemView.SelectionBehavior.SelectRows)
        self._table.setSelectionMode(QAbstractItemView.SelectionMode.SingleSelection)
        self._table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        self._table.itemSelectionChanged.connect(self._on_pick)
        self._table.doubleClicked.connect(self._on_use)
        tables.setup(self._table)
        root.addWidget(self._table, 1)
        root.addWidget(_caption(tr(
            "Hidden: Windows and Wine defaults (Microsoft, Temp, wine…), caches "
            "(dxvk, NVIDIA, D3DSCache, shader caches) and empty folders.")))

        preview = QFrame()
        preview.setProperty("card", True)
        grid = QGridLayout(preview)
        grid.setContentsMargins(12, 10, 12, 10)
        self._show_host = QLabel("")
        self._show_sandbox = QLabel("")
        for i, (text, lab) in enumerate(((tr("Host"), self._show_host),
                                         (tr("Sandbox"), self._show_sandbox))):
            cap = QLabel(text)
            cap.setProperty("muted", True)
            lab.setProperty("mono", True)
            lab.setWordWrap(True)
            lab.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            grid.addWidget(cap, i, 0)
            grid.addWidget(lab, i, 1)
        grid.setColumnStretch(1, 1)
        root.addWidget(preview)

        foot = QHBoxLayout()
        foot.addStretch(1)
        cancel = QPushButton(tr("Cancel"))
        cancel.clicked.connect(self.reject)
        self._use = QPushButton(tr("Use this folder"))
        self._use.setProperty("primary", True)
        self._use.setEnabled(False)
        self._use.clicked.connect(self._on_use)
        foot.addWidget(cancel)
        foot.addWidget(self._use)
        root.addLayout(foot)

        for label, path, side in own_prefixes(g, home, sandbox_name):
            self._add(label, path, side)
        if not self._prefixes:
            self._set_note(tr(
                "This game has no Wine prefix yet: the sandbox creates it at "
                "the first start. Pick a prefix on the host with Other prefix …, "
                "or set the folders by hand with Browse … in the editor."))
        self._on_pick()

    def _set_note(self, text: str) -> None:
        self._note.setText(text)
        self._note.setVisible(bool(text))

    def _add(self, label: str, path: Path, side: str) -> None:
        for i, (p, _s) in enumerate(self._prefixes):
            if p == path:
                self._prefix.setCurrentIndex(i)
                return
        self._prefixes.append((path, side))
        self._prefix.addItem(label)
        # The first item becomes current on its own; both emit the change
        # that starts the scan.
        self._prefix.setCurrentIndex(len(self._prefixes) - 1)

    def add_prefix(self, path: Path) -> bool:
        """Scan a prefix the user picked; its ``drive_c`` or the folder
        holding ``drive_c``. False when it is no prefix."""
        path = Path(path)
        if path.name == "drive_c":
            path = path.parent
        if not (path / "drive_c/users").is_dir():
            return False
        if path.is_relative_to(self._home):
            shown = str(path.relative_to(self._home))
            self._add(tr("Sandbox {name} | {path}", name=self._sandbox_name, path=shown),
                      path, "sandbox")
        else:
            self._add(tr("Host | {path}", path=gamescan.home_relative(path)), path, "host")
        return True

    def _on_other(self) -> None:
        path = QFileDialog.getExistingDirectory(self, tr("Wine prefix"), str(Path.home()))
        if path and not self.add_prefix(Path(path)):
            QMessageBox.information(self, tr("Other prefix …"), tr(
                "{path} is no Wine prefix: it has no drive_c/users.", path=path))

    def _scan(self) -> None:
        i = self._prefix.currentIndex()
        if i < 0:
            return
        self._set_note("")
        pfx, side = self._prefixes[i]
        self._token += 1
        token = self._token
        self._found = []
        self._fill()
        self._set_note(tr("Scanning …"))
        box: list = []

        def _work() -> str:
            box.append(games.prefix_save_candidates(pfx))
            return "scanned"

        def _done(ok: bool, msg: str) -> None:
            if token != self._token:
                return   # another prefix was chosen meanwhile
            if not ok:
                self._set_note(tr("Scan failed: {msg}", msg=msg))
                return
            self._side = side
            self._found = box[0]
            self._set_note("" if self._found else tr(
                "No folder with files in this prefix's user folders."))
            self._fill()

        start_action(self._pool, _work, "Save folder scan", _done)

    def _fill(self) -> None:
        with tables.refilling(self._table):
            self._table.setRowCount(len(self._found))
            for r, c in enumerate(self._found):
                item = tables.SortItem(c.rel)
                item.setToolTip(str(c.path))
                self._table.setItem(r, 0, item)
                tables.tag(self._table, r, r)
                self._table.setItem(r, 1, tables.SortItem(str(c.files), c.files))
                self._table.setItem(r, 2, tables.SortItem(_size_text(c.size), c.size))
                self._table.setItem(r, 3, tables.SortItem(saves_when(c.newest), c.newest))
        self._on_pick()

    def _choice(self) -> tuple[str | None, str] | None:
        i = tables.selected_index(self._table)
        if i is None or i >= len(self._found):
            return None
        c = self._found[i]
        sandbox = f"{games.PREFIX_TOKEN}/drive_c/users/steamuser/{c.rel}"
        host = gamescan.home_relative(c.path.resolve()) if self._side == "host" else None
        return host, sandbox

    def _on_pick(self) -> None:
        choice = self._choice()
        self._use.setEnabled(choice is not None)
        if choice is None:
            self._show_host.setText("–")
            self._show_sandbox.setText("–")
            return
        host, sandbox = choice
        if host is None:
            host = (tr("{path} (kept)", path=self._current_host) if self._current_host
                    else tr("not set: choose it with Browse … in the editor"))
        self._show_host.setText(host)
        self._show_sandbox.setText(sandbox)

    def _on_use(self, *_args) -> None:
        choice = self._choice()
        if choice is None:
            return
        self.host, self.sandbox = choice
        self.accept()

    def done(self, result: int) -> None:
        # A QThread destroyed while it runs aborts the process; the bumped
        # token makes a result still queued skip the deleted widgets.
        for worker in list(self._pool):
            worker.wait()
        self._token += 1
        super().done(result)


# -- host lock dialog (used by the Session page) ------------------------------


class HostLockDialog(QDialog):
    """A non-Steam game the session would start runs on the desktop.
    ``exec()`` is Accepted for "Start anyway"; "Check again" closes itself
    once nothing matches any more."""

    def __init__(self, parent, hits: list[games.LockHit],
                 recheck) -> None:
        super().__init__(parent)
        self._recheck = recheck
        self.setWindowTitle(tr("Game running on the desktop"))
        self.setMinimumWidth(520)
        lay = QVBoxLayout(self)
        self._text = QLabel()
        self._text.setWordWrap(True)
        self._text.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        lay.addWidget(self._text)
        self._show(hits)
        row = QHBoxLayout()
        anyway = QPushButton(tr("Start anyway"))
        anyway.setProperty("danger", True)
        anyway.clicked.connect(self.accept)
        again = QPushButton(tr("Check again"))
        again.clicked.connect(self._on_again)
        cancel = QPushButton(tr("Cancel"))
        cancel.clicked.connect(self.reject)
        row.addWidget(anyway)
        row.addStretch(1)
        row.addWidget(again)
        row.addWidget(cancel)
        lay.addLayout(row)
        cancel.setDefault(True)
        cancel.setFocus()
        self.clear = False

    def _show(self, hits: list[games.LockHit]) -> None:
        self._text.setText("<br><br>".join(map(self._hit_text, hits)))

    @staticmethod
    def _hit_text(h: games.LockHit) -> str:
        """Rich text of one hit. A prefix hit has no pattern to show (the
        entry's ``host_lock`` may be empty); a taken-over game is left out
        when forced (:func:`games.session_games`), so its saves line does
        not apply."""
        esc = html.escape
        lines = [tr("<b>{name}</b> runs on the desktop. Its prefix or saves "
                    "are shared with the sandbox; running it twice can "
                    "damage them.", name=esc(h.game.name))]
        if h.via == "prefix":
            lines.append(tr("Process {pid} uses the shared prefix "
                            "<code>{prefix}</code>",
                            pid=h.pid, prefix=esc(h.game.shared_prefix)))
        else:
            lines.append(tr("Process {pid}, pattern <code>{pattern}</code>",
                            pid=h.pid, pattern=esc(h.game.host_lock)))
        if games.takes_over(h.game):
            lines.append(tr("Started anyway, this game is left out of the "
                            "session."))
        elif h.game.saves:
            lines.append(tr("If started anyway, its saves are not synced "
                            "during that session."))
        return "<br>".join(lines)

    def _on_again(self) -> None:
        hits = self._recheck()
        if not hits:
            self.clear = True
            self.accept()
            return
        self._show(hits)


# -- page ---------------------------------------------------------------------


class GamesPage(QWidget):
    def __init__(self, ctx) -> None:
        super().__init__()
        self._ctx = ctx
        self._pool: list = []
        self._settings = QSettings("podstage", "podstage-ui")
        self._editing_id: str | None = None
        self._build()
        ctx.config_changed.connect(self.refresh)
        self.refresh()

    # layout
    def _build(self) -> None:
        root = QVBoxLayout(self)
        root.setContentsMargins(24, 20, 24, 20)
        root.setSpacing(12)

        head = QHBoxLayout()
        title = QLabel(tr("Non-Steam games"))
        title.setObjectName("pageTitle")
        head.addWidget(title)
        head.addSpacing(16)
        head.addWidget(QLabel(tr("Sandbox")))
        self._sandbox = ComboBox()
        self._sandbox.setAccessibleName(tr("Sandbox"))
        self._sandbox.currentIndexChanged.connect(self._on_sandbox)
        head.addWidget(self._sandbox)
        head.addStretch(1)
        self._scan_btn = QPushButton(tr("Scan folders …"))
        self._scan_btn.setProperty("primary", True)
        self._scan_btn.clicked.connect(self._on_scan)
        add = QPushButton(tr("Add game …"))
        add.clicked.connect(self._on_add)
        head.addWidget(add)
        head.addWidget(self._scan_btn)
        root.addLayout(head)

        self._login_banner = QFrame()
        self._login_banner.setProperty("card", True)
        self._login_banner.setStyleSheet(f"QFrame {{ border-color: {theme.WARN}; }}")
        bl = QHBoxLayout(self._login_banner)
        bl.setContentsMargins(12, 8, 12, 8)
        msg = QLabel(tr("This sandbox has no Steam login yet. Games stay saved "
                        "and show up in Big Picture after the first login."))
        msg.setProperty("status", "warn")
        msg.setWordWrap(True)
        bl.addWidget(msg, 1)
        login = QPushButton(tr("Streamed login"))
        login.clicked.connect(self._on_stream_login)
        bl.addWidget(login)
        root.addWidget(self._login_banner)

        self._body = QStackedWidget()
        root.addWidget(self._body, 1)

        # library: filter row, grid, editor
        lib = QWidget()
        ll = QHBoxLayout(lib)
        ll.setContentsMargins(0, 0, 0, 0)
        ll.setSpacing(16)
        left = QVBoxLayout()
        frow = QHBoxLayout()
        self._filter = QLineEdit()
        self._filter.setPlaceholderText(tr("Filter"))
        self._filter.setAccessibleName(tr("Filter"))
        self._filter.textChanged.connect(self._apply_filter)
        self._count = QLabel("")
        self._count.setProperty("muted", True)
        frow.addWidget(self._filter, 1)
        frow.addWidget(self._count)
        left.addLayout(frow)
        self._grid = QListWidget()
        self._grid.setObjectName("covers")
        self._grid.setViewMode(QListView.ViewMode.IconMode)
        self._grid.setResizeMode(QListView.ResizeMode.Adjust)
        self._grid.setMovement(QListView.Movement.Static)
        self._grid.setIconSize(COVER)
        self._grid.setGridSize(QSize(COVER.width() + 28, COVER.height() + 58))
        self._grid.setWordWrap(True)
        self._grid.setUniformItemSizes(True)
        self._grid.setSpacing(6)
        self._grid.currentItemChanged.connect(self._on_select)
        left.addWidget(self._grid, 1)
        self._conflict_hint = _caption(tr(
            "A marked cover: its saves differ between the host and the "
            "sandbox. Open the game to choose."))
        self._conflict_hint.hide()
        left.addWidget(self._conflict_hint)
        ll.addLayout(left, 1)

        self._editor = GameEditor()
        self._editor.saved.connect(self._on_saved)
        self._editor.removed.connect(self._on_removed)
        self._editor.copy_requested.connect(self._on_copy)
        self._editor.saves_action.connect(self._on_saves_action)
        self._editor_scroll = QScrollArea()
        self._editor_scroll.setWidget(self._editor)
        self._editor_scroll.setWidgetResizable(True)
        self._editor_scroll.setFrameShape(QFrame.Shape.NoFrame)
        self._editor_scroll.setMinimumWidth(460)
        self._editor_scroll.setMaximumWidth(520)
        self._editor_scroll.hide()
        ll.addWidget(self._editor_scroll)
        self._body.addWidget(lib)

        # empty library
        empty = QWidget()
        el = QVBoxLayout(empty)
        el.addStretch(1)
        head_l = QLabel(tr("No non-Steam games in this sandbox yet"))
        head_l.setStyleSheet("font-size: 15px; font-weight: 600;")
        head_l.setAlignment(Qt.AlignmentFlag.AlignCenter)
        el.addWidget(head_l)
        sub = _caption(tr("podstage writes them into the sandbox's Steam: shortcut, "
                          "pictures, compat tool and folders. Nothing to set up in "
                          "Big Picture."))
        sub.setAlignment(Qt.AlignmentFlag.AlignCenter)
        el.addWidget(sub)
        row = QHBoxLayout()
        row.addStretch(1)
        b = QPushButton(tr("Scan folders …"))
        b.setProperty("primary", True)
        b.clicked.connect(self._on_scan)
        row.addWidget(b)
        b = QPushButton(tr("Add a game by hand …"))
        b.clicked.connect(self._on_add)
        row.addWidget(b)
        self._copy_from = QPushButton()
        self._copy_from.clicked.connect(self._on_copy_from)
        row.addWidget(self._copy_from)
        row.addStretch(1)
        el.addLayout(row)
        el.addStretch(2)
        self._body.addWidget(empty)

    # state
    def _current(self) -> config.SessionConfig | None:
        return self._ctx.config.get(self._sandbox.currentData() or "")

    def refresh(self) -> None:
        names = [s.name for s in self._ctx.config.sessions]
        want = self._sandbox.currentData() or self._settings.value("games/sandbox", "")
        self._sandbox.blockSignals(True)
        self._sandbox.clear()
        for n in names:
            self._sandbox.addItem(n, n)
        i = self._sandbox.findData(want)
        self._sandbox.setCurrentIndex(max(i, 0))
        self._sandbox.blockSignals(False)
        self._fill()

    def _on_sandbox(self) -> None:
        if (self._editor_scroll.isVisible() and self._editor.is_dirty()
                and not self._confirm_discard()):
            return
        self._settings.setValue("games/sandbox", self._sandbox.currentData() or "")
        self._editing_id = None
        self._editor_scroll.hide()
        self._fill()

    def _fill(self) -> None:
        sc = self._current()
        self._grid.blockSignals(True)
        self._grid.clear()
        if sc is None:
            self._grid.blockSignals(False)
            self._login_banner.hide()
            self._body.setCurrentIndex(1)
            return
        logged_in = sandbox.steam_logged_in(sc.home_dir())
        self._login_banner.setVisible(not logged_in)
        attention = 0
        conflicts = 0
        for g in sc.games:
            status = games.entry_status(g, logged_in)
            conflict = bool(g.saves) and self._saves_status(sc, g)["status"] == "conflict"
            attention += status == "path_missing" or conflict
            conflicts += conflict
            pix = cover_pixmap(g.name, _art_path(g, "grid"))
            desktop = bool(g.desktop_appid)
            item = QListWidgetItem(QIcon(mark_cover(pix, conflict, desktop)),
                                   f"{g.name}\n{short_kind_label(g.kind)} | {status_label(status)}")
            item.setData(Qt.ItemDataRole.UserRole, g.id)
            item.setData(CONFLICT_ROLE, conflict)
            item.setData(DESKTOP_ROLE, desktop)
            item.setToolTip(games.target(g))
            if status == "path_missing" or conflict:
                item.setForeground(QColor(theme.WARN))
            self._grid.addItem(item)
            if g.id == self._editing_id:
                self._grid.setCurrentItem(item)
        self._grid.blockSignals(False)
        self._conflict_hint.setVisible(bool(conflicts))
        n = len(sc.games)
        self._count.setText(tr("{n} games | {k} need attention", n=n, k=attention)
                            if attention else tr("{n} games", n=n))
        self._apply_filter()
        others = [s for s in self._ctx.config.sessions if s is not sc and s.games]
        self._copy_from.setVisible(bool(others))
        if others:
            self._copy_from.setText(tr("Copy from {name} …", name=others[0].name))
        editing_new = self._editor_scroll.isVisible() and self._editing_id is None
        self._body.setCurrentIndex(0 if sc.games or editing_new else 1)

    @staticmethod
    def _saves_status(sc: config.SessionConfig, g: GameEntry) -> dict:
        return savesync.status(config.saves_vault(sc.name, g.id))

    def showEvent(self, event) -> None:
        # A conflict appears while another page is open (a game ends in
        # the session): show the vault's state on every visit.
        super().showEvent(event)
        if self._current() is not None:
            self._fill()
            self._refresh_editor_saves()

    def _refresh_editor_saves(self) -> None:
        sc = self._current()
        g = sc.game(self._editing_id) if sc and self._editing_id else None
        if sc is not None and g is not None and not self._editor_scroll.isHidden():
            self._editor.set_saves_status(self._saves_status(sc, g))

    def _apply_filter(self) -> None:
        needle = self._filter.text().strip().lower()
        for i in range(self._grid.count()):
            item = self._grid.item(i)
            item.setHidden(bool(needle) and needle not in item.text().lower())

    def _confirm_discard(self) -> bool:
        return QMessageBox.question(
            self, tr("Unsaved changes"),
            tr("Discard the changes to this game?")) == QMessageBox.StandardButton.Yes

    def _open_editor(self, g: GameEntry, is_new: bool) -> None:
        sc = self._current()
        if sc is None:
            return
        logged_in = sandbox.steam_logged_in(sc.home_dir())
        status = "" if is_new else games.entry_status(g, logged_in)
        self._editing_id = None if is_new else g.id
        self._editor.load(g, sc.home_dir(), status, is_new, sandbox_name=sc.name,
                          extra_mounts=sc.extra_mounts,
                          saves_status=None if is_new else self._saves_status(sc, g),
                          sc=sc)
        self._editor_scroll.show()
        self._body.setCurrentIndex(0)

    def _on_select(self, cur: QListWidgetItem | None, prev: QListWidgetItem | None) -> None:
        if cur is None:
            return
        if (self._editor_scroll.isVisible() and self._editor.is_dirty()
                and not self._confirm_discard()):
            self._grid.blockSignals(True)
            self._grid.setCurrentItem(prev)
            self._grid.blockSignals(False)
            return
        sc = self._current()
        g = sc.game(cur.data(Qt.ItemDataRole.UserRole)) if sc else None
        if g is not None:
            self._open_editor(g, is_new=False)

    # actions
    def _on_add(self) -> None:
        if self._current() is None:
            return
        self._grid.clearSelection()
        self._open_editor(GameEntry(id="", name=""), is_new=True)

    def _ask_confirm(self, code: str, g: GameEntry, other: str) -> bool:
        """The question for one ``confirm_needed`` code of the save."""
        if code == "new_shortcut_id":
            title, text = tr("New shortcut id"), tr(
                "With this change Steam sees a new game: play time and the "
                "Steam Input layout start over, the Proton prefix with the "
                "saves moves along. Save anyway?")
        elif code == "autostart_moves":
            title, text = tr("Start with the session"), tr(
                "'{other}' starts with the session now. Start '{name}' "
                "instead?", other=other, name=g.name)
        elif code == "library_rw":
            title, text = tr("Take over from the desktop"), tr(
                "This game uses an official Proton. Switch this sandbox to "
                "library_rw?")
        else:
            return False
        return QMessageBox.question(self, title, text) == QMessageBox.StandardButton.Yes

    def _on_saved(self, g: GameEntry, orig: GameEntry | None) -> None:
        """Save through ``games.save_game``, which holds every rule; each
        condition it asks about is one question here."""
        sc = self._current()
        if sc is None:
            return
        if not g.name or not g.target:
            QMessageBox.warning(self, tr("Not saved"),
                                tr("A game needs a name and a start file."))
            return
        data = dataclasses.asdict(g)
        data["saves"] = [p.to_dict() for p in g.saves]
        data.pop("id")
        if orig is not None:
            # The file as written now: a web Save meanwhile may have replaced
            # a picture and deleted the one this form still names.
            stored = app_config().get(sc.name)
            now = stored.game(orig.id) if stored is not None else None
            data["art"] = game_actions.merged_art(
                g.art, orig.art, now.art if now is not None else orig.art)
        # The takeover's library_rw question was asked when it filled the form.
        confirm = ["library_rw"] if self._editor.library_rw_pending else []
        while True:
            try:
                result = game_actions.save_game(sc.name, data,
                                                orig.id if orig is not None else None,
                                                confirm)
                break
            except FieldErrors as e:
                QMessageBox.warning(self, tr("Not saved"), "\n".join(e.fields.values()))
                return
            except ActionError as e:
                if e.code != "confirm_needed":
                    QMessageBox.warning(self, tr("Not saved"), e.detail or e.code)
                    return
                for code in e.extra.get("confirm", []):
                    if not self._ask_confirm(code, g, e.extra.get("autostart_from", "")):
                        return
                    confirm.append(code)
        game_id: str = result["game"]["id"]
        self._editing_id = game_id
        self._ctx.reload_if_changed()
        for msg in result["own_errors"]:
            QMessageBox.warning(self, tr("Own copies in this sandbox"), msg)
        sc = self._current()
        saved = sc.game(game_id) if sc is not None else None
        if saved is not None:
            self._open_editor(saved, is_new=False)

    def _on_saves_action(self, action: str, arg: str) -> None:
        """Resolve, restore or sync the edited game's saves off the GUI
        thread (podman exec); a refusal is shown as its message."""
        sc = self._current()
        g = sc.game(self._editing_id) if sc and self._editing_id else None
        if sc is None or g is None:
            return
        self._editor.set_saves_busy(True)
        sandbox_name = sc.name

        def _run() -> str:
            return game_actions.save_command(sandbox_name, g.id, action, arg)

        def _done(ok: bool, msg: str) -> None:
            same = self._editing_id == g.id
            self._editor.set_saves_busy(False, msg if ok and same else "")
            if not ok:
                QMessageBox.warning(self, tr("Save sync"), msg)
            self._fill()
            self._refresh_editor_saves()

        start_action(self._pool, _run, f"Save sync {action} {g.id}", _done)

    def _on_removed(self, orig: GameEntry) -> None:
        sc = self._current()
        if sc is None:
            return
        try:
            result = game_actions.delete_game(sc.name, orig.id)
        except ActionError as e:
            QMessageBox.warning(self, tr("Remove game"), e.detail or e.code)
            return
        self._editing_id = None
        self._editor_scroll.hide()
        self._ctx.reload_if_changed()
        if result["own_error"]:
            QMessageBox.warning(self, tr("Own copies in this sandbox"), result["own_error"])

    def _copy_entries(self, src: config.SessionConfig, ids: list[str],
                      dst: config.SessionConfig) -> None:
        """Copy games ``ids`` of ``src`` into ``dst`` (``games.copy_games``).
        A taken-over game on Steam's own Proton is left out while ``dst`` is
        an overlay sandbox: its Proton build there would upgrade the
        desktop's prefix."""
        try:
            result = game_actions.copy_games(src.name, ids, dst.name)
        except ActionError as e:
            QMessageBox.warning(self, tr("Copy to sandbox"), e.detail or e.code)
            return
        self._ctx.reload_if_changed()
        names = {g.id: g.name for g in src.games}
        refused = [str(names.get(x["id"]) or x["id"]) for x in result["skipped"]
                   if x["code"] == "library_rw"]
        if refused:
            QMessageBox.information(self, tr("Copy to sandbox"), tr(
                "Not copied: {names}. An overlay sandbox cannot share an "
                "official Proton prefix; switch {sandbox} to library_rw first.",
                names=", ".join(refused), sandbox=dst.name))
        others = [x["detail"] for x in result["skipped"] if x["code"] != "library_rw"]
        if others:
            QMessageBox.warning(self, tr("Copy to sandbox"), "\n".join(others))

    def _on_copy(self, orig: GameEntry | None) -> None:
        sc = self._current()
        if sc is None or orig is None:
            return
        others = [s.name for s in self._ctx.config.sessions if s is not sc]
        if not others:
            QMessageBox.information(self, tr("Copy to sandbox"),
                                    tr("There is no other sandbox."))
            return
        name, ok = QInputDialog.getItem(self, tr("Copy to sandbox"),
                                        tr("Copy '{name}' to:", name=orig.name),
                                        others, 0, False)
        dst = self._ctx.config.get(name) if ok else None
        if dst is not None:
            self._copy_entries(sc, [orig.id], dst)

    def _on_copy_from(self) -> None:
        sc = self._current()
        if sc is None:
            return
        others = [s for s in self._ctx.config.sessions if s is not sc and s.games]
        if not others:
            return
        src = others[0]
        if len(others) > 1:
            name, ok = QInputDialog.getItem(self, tr("Copy games"), tr("Copy from:"),
                                            [s.name for s in others], 0, False)
            if not ok:
                return
            src = self._ctx.config.get(name)
            if src is None:
                return
        self._copy_entries(src, [g.id for g in src.games], sc)

    def _on_scan(self) -> None:
        sc = self._current()
        if sc is None:
            return
        dlg = ScanDialog(self, self._ctx, sc)
        if dlg.exec():
            self.add_scanned(sc, dlg.added, dlg.library_rw)

    def add_scanned(self, sc: config.SessionConfig, added: list[GameEntry],
                    library_rw: bool) -> None:
        """Store the scan's entries through ``games.add_game``, the editor's
        save path, in order; ``library_rw`` answers the question the scan
        asked for its takeovers. A refusal stops the rest and is shown with
        the game's name; the entries before it stay added."""
        confirm = ["library_rw"] if library_rw else []
        try:
            for g in added:
                data = dataclasses.asdict(g)
                data["saves"] = [p.to_dict() for p in g.saves]
                data.pop("id")
                try:
                    game_actions.add_game(sc.name, data, confirm)
                except FieldErrors as e:
                    QMessageBox.warning(self, tr("Not added"),
                                        f"{g.name}: " + "\n".join(e.fields.values()))
                    return
                except ActionError as e:
                    QMessageBox.warning(self, tr("Not added"),
                                        f"{g.name}: {e.detail or e.code}")
                    return
        finally:
            if added:
                self._ctx.reload_if_changed()

    def _on_stream_login(self) -> None:
        sc = self._current()
        if sc is None:
            return
        if runtime.status().running:
            QMessageBox.information(self, tr("Streamed login"), tr(
                "Stop the running streaming session first. Steam can only run once."))
            return
        body = tr(
            "The sandbox\n{home}\nboots into Big Picture's Steam sign-in over "
            "the stream: connect with moonlight and log in with the QR code "
            "(Steam Mobile App) or the on-screen keyboard.\n\nContinue?",
            home=sc.home_dir())
        if QMessageBox.question(self, tr("Streamed login"), body) != QMessageBox.StandardButton.Yes:
            return
        req, cfg = StartRequest(sc.name), self._ctx.config

        def _launch() -> str:
            # The Sandboxes page's login: play.login's gates and sentences.
            blocker_errors(lambda: play.login(req, cfg))
            return "started"

        def _done(ok: bool, msg: str) -> None:
            if not ok:
                QMessageBox.warning(self, tr("Streamed login"),
                                    tr("Login session failed: {msg}", msg=msg))

        start_action(self._pool, _launch, f"Streamed login {sc.name}", _done)
