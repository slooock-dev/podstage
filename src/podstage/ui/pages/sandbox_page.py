"""Sandboxen page — client profiles and their isolated Steam HOMEs.

Create/edit/delete profiles (config.toml), bootstrap a sandbox by running the
isolated Steam visibly for first-time login, and show per-sandbox state:
logged in, paired moonlight clients, disk usage.
"""


from pathlib import Path

from PyQt6.QtCore import QProcess, QProcessEnvironment, Qt
from PyQt6.QtWidgets import (
    QCheckBox,
    QDialog,
    QDialogButtonBox,
    QFileDialog,
    QFormLayout,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QRadioButton,
    QTableWidget,
    QVBoxLayout,
    QWidget,
)

from ... import config
from ...core import backends, provisioner, runtime, sandbox
from ...core.session import Session
from .. import tables
from ..i18n import tr
from ..widgets import ComboBox, SpinBox, card
from ..workers import start_action

# Labels are callables so tr() still sees literals (the i18n catalog test
# scans for them) while resolving after the language is set.
#
# EVERY access to a cell goes through COL[key], never a literal index, so a
# column can be inserted here without touching any other code.
_STRETCH, _FIT = True, False
_COLUMNS: tuple[tuple, ...] = (
    ("name", lambda: tr("Name"), _STRETCH, False),
    ("resolution", lambda: tr("Resolution"), _FIT, False),
    ("backend", lambda: tr("Backend"), _FIT, False),
    ("port", lambda: tr("Port"), _FIT, True),
    ("login", lambda: tr("Login"), _FIT, False),
    ("pairings", lambda: tr("Pairings"), _STRETCH, False),
    ("size", lambda: tr("Size"), _FIT, True),
    ("overlay", lambda: tr("Overlay"), _FIT, True),
)
COL: dict[str, int] = {key: i for i, (key, *_rest) in enumerate(_COLUMNS)}


def _fmt_size(size: int | None) -> str:
    if size is None:
        return "—"
    gib = size / (1 << 30)
    return f"{gib:.1f} GiB" if gib >= 1 else f"{size / (1 << 20):.0f} MiB"


class ProfileDialog(QDialog):
    """Create or edit one client profile."""

    def __init__(self, parent, cfg: config.AppConfig,
                 existing: config.SessionConfig | None = None) -> None:
        super().__init__(parent)
        self._cfg = cfg
        self._existing = existing
        self.result_profile: config.SessionConfig | None = None
        self.setWindowTitle(tr("Edit profile") if existing else tr("New profile"))
        self.setMinimumWidth(480)
        # Translated combo labels that double as sentinels (compared by identity
        # below, never by a literal string): "custom" for a typed WxH@R, and
        # "Pick at startup" for the resolution-at-start ("ask") profile.
        self._custom_label = tr("custom")
        self._pick_label = tr("Pick at startup")

        form = QFormLayout(self)
        form.setSpacing(8)
        self._name = QLineEdit(existing.name if existing else "")
        self._name.setEnabled(existing is None)
        self._name.setPlaceholderText(tr("e.g. deck, laptop, livingroom"))
        form.addRow(tr("Name"), self._name)

        self._resolution = ComboBox()
        self._resolution.addItems(
            [*config.RESOLUTION_PRESETS.keys(), self._pick_label, self._custom_label])
        self._custom = QLineEdit()
        self._custom.setPlaceholderText(tr("WidthxHeight@Hz, e.g. 1920x1080@60"))
        current = existing.resolution if existing else "deck"
        if current in config.RESOLUTION_PRESETS:
            self._resolution.setCurrentText(current)
        elif current == "ask":
            self._resolution.setCurrentText(self._pick_label)
        else:
            self._resolution.setCurrentText(self._custom_label)
            self._custom.setText(current)
        self._resolution.currentTextChanged.connect(self._sync_custom)
        form.addRow(tr("Resolution"), self._resolution)
        form.addRow("", self._custom)

        self._dynamic = QCheckBox(tr("Follow the client's resolution"))
        self._dynamic.setToolTip(tr(
            "Render at the connecting client's resolution. The one above is only "
            "the fallback. sunshine locks the first client's mode until the "
            "session restarts, moonshine follows every reconnect."))
        self._dynamic.setChecked(existing.dynamic_resolution if existing else True)
        form.addRow("", self._dynamic)
        self._sync_custom(self._resolution.currentText())

        self._port = SpinBox()
        self._port.setRange(1024, 64000)
        self._port.setValue(existing.sunshine_port_base if existing else 47989)
        form.addRow(tr("moonlight port"), self._port)

        # Streaming backend. The labels carry the backend key in UserData so
        # a translated label never has to be parsed back (same approach as
        # the resolution combo above).
        self._backend = ComboBox()
        for spec in backends.BACKENDS.values():
            self._backend.addItem(spec.label, spec.name)
        current_backend = existing.backend if existing else backends.DEFAULT
        idx = self._backend.findData(current_backend)
        self._backend.setCurrentIndex(max(idx, 0))
        self._backend.setToolTip(tr(
            "sunshine works on every supported GPU. moonshine encodes with Vulkan "
            "Video, which needs an NVIDIA RTX, AMD RDNA2+ or Intel Arc GPU. "
            "The Setup page checks this machine."))
        self._backend.currentIndexChanged.connect(self._sync_backend_note)
        form.addRow(tr("Backend"), self._backend)
        self._backend_note = QLabel()
        self._backend_note.setProperty("muted", True)
        self._backend_note.setWordWrap(True)
        form.addRow("", self._backend_note)

        # moonshine-only: the streamed session's XKB layout. The sunshine
        # pipeline has no equivalent, so the row appears and disappears with
        # the backend rather than sitting there inert.
        self._kb_row = QWidget()
        kb = QHBoxLayout(self._kb_row)
        kb.setContentsMargins(0, 0, 0, 0)
        kb.setSpacing(8)
        self._kb_layout = QLineEdit(existing.moonshine_keyboard_layout if existing else "")
        self._kb_layout.setPlaceholderText("de")
        self._kb_variant = QLineEdit(existing.moonshine_keyboard_variant if existing else "")
        self._kb_variant.setPlaceholderText(tr("variant, e.g. nodeadkeys"))
        kb.addWidget(self._kb_layout, 1)
        kb.addWidget(self._kb_variant, 2)
        self._kb_row.setToolTip(tr(
            "XKB layout of the streamed session. Empty keeps moonshine's default "
            "(us)."))
        self._kb_label = QLabel(tr("Keyboard"))
        form.addRow(self._kb_label, self._kb_row)
        self._sync_backend_note()

        form.addRow(self._build_games(existing))

        self._mounts = QPlainTextEdit()
        self._mounts.setPlaceholderText("/path/to/games\n/path/to/launcher:rw")
        self._mounts.setFixedHeight(64)
        self._mounts.setToolTip(tr(
            "One host directory per line, mounted at the same path in the "
            "session. Read-only overlay by default. Append ':rw' for "
            "launchers that update themselves in place."))
        if existing and existing.extra_mounts:
            self._mounts.setPlainText("\n".join(existing.extra_mounts))
        # The list stays editable text (that is how a path gets removed or an
        # existing entry switched), with a picker on top so a mount can be
        # added without typing a path from memory.
        mount_box = QWidget()
        mv = QVBoxLayout(mount_box)
        mv.setContentsMargins(0, 0, 0, 0)
        mv.setSpacing(6)
        mv.addWidget(self._mounts)
        picker = QHBoxLayout()
        picker.setSpacing(8)
        browse = QPushButton(tr("Add folder …"))
        browse.setAutoDefault(False)  # otherwise Enter in a field opens it
        browse.clicked.connect(self._on_browse_mount)
        self._mount_writable = QCheckBox(tr("writable"))
        self._mount_writable.setToolTip(tr(
            "Add the chosen folder as ':rw', which lets the session change host "
            "files."))
        picker.addWidget(browse)
        picker.addWidget(self._mount_writable)
        picker.addStretch(1)
        mv.addLayout(picker)
        form.addRow(tr("Extra mounts"), mount_box)

        self._library_rw = QCheckBox(tr("Write game updates to the host library"))
        self._library_rw.setToolTip(tr(
            "Mounts the shared Steam libraries read/write. Updates from the "
            "sandbox persist on the host."))
        self._library_rw.setChecked(existing.library_rw if existing else False)
        form.addRow(tr("Host library"), self._library_rw)

        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok
                                   | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self._on_accept)
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)

    def _on_browse_mount(self) -> None:
        """Append a picked host directory to the extra-mount list.

        Starts in the last entry's parent so adding a second library next to
        the first is one dialog, not a walk from $HOME. Duplicates are dropped
        rather than reported: the same path twice is a no-op, not an error.
        """
        lines = [ln.strip() for ln in self._mounts.toPlainText().splitlines()
                 if ln.strip()]
        # A half-typed line must not break the picker, so parsing is
        # best-effort here; _on_accept is where an invalid entry is reported.
        paths = []
        for line in lines:
            try:
                paths.append(config.parse_extra_mount(line)[0])
            except ValueError:
                pass
        start = str(Path.home())
        if paths and paths[-1].parent.is_dir():
            start = str(paths[-1].parent)
        chosen = QFileDialog.getExistingDirectory(
            self, tr("Choose a folder to mount into the session"), start)
        if not chosen:
            return
        if Path(chosen) in paths:
            return  # already on the list, adding it twice is a no-op
        lines.append(f"{chosen}:rw" if self._mount_writable.isChecked() else chosen)
        self._mounts.setPlainText("\n".join(lines))

    def _sync_backend_note(self) -> None:
        """Follow the backend choice: spell out the moonshine trade-offs (the
        tooltip is not enough for a choice that can make a GPU unable to
        stream) and show only the fields that backend actually has."""
        moonshine = self._backend.currentData() == backends.MOONSHINE.name
        self._kb_row.setVisible(moonshine)
        self._kb_label.setVisible(moonshine)
        if moonshine:
            self._backend_note.setText(tr(
                "Needs Vulkan video encode (NVIDIA RTX, AMD RDNA2+, Intel Arc). Save "
                "the profile, then build its image on the Setup page."))
        else:
            self._backend_note.setText("")

    def _sync_custom(self, choice: str) -> None:
        self._custom.setVisible(choice == self._custom_label)
        # "ask" is an explicit fixed choice at start (config enforces this).
        ask = choice == self._pick_label
        self._dynamic.setEnabled(not ask)
        if ask:
            self._dynamic.setChecked(False)

    def _build_games(self, existing) -> QWidget:
        """A self-contained games picker: an 'all' toggle above a filterable,
        checkable list of installed games (clear name + AppID). Fewer games =
        a smaller sandbox (each game gets its own Proton prefix + shader cache)."""
        box = QWidget()
        v = QVBoxLayout(box)
        v.setContentsMargins(0, 6, 0, 0)
        v.setSpacing(6)
        v.addWidget(QLabel(tr("Games in this sandbox")))

        self._all_games = QCheckBox(
            tr("Include every installed game (and any you add later)"))
        self._all_games.toggled.connect(self._on_all_games_toggled)
        v.addWidget(self._all_games)

        self._game_filter = QLineEdit()
        self._game_filter.setPlaceholderText(tr("Filter games …"))
        self._game_filter.textChanged.connect(self._filter_games)
        v.addWidget(self._game_filter)

        self._game_list = QListWidget()
        self._game_list.setMinimumHeight(200)
        try:
            self._games = provisioner.installed_games()
        except Exception:  # noqa: BLE001 — dialog must open even if Steam is unreadable
            self._games = []
        selected = set(existing.app_ids) if existing else set()
        for app_id, name in self._games:
            item = QListWidgetItem(f"{name}   ({app_id})")
            item.setData(Qt.ItemDataRole.UserRole, app_id)
            item.setFlags(item.flags() | Qt.ItemFlag.ItemIsUserCheckable)
            item.setCheckState(Qt.CheckState.Checked
                               if (not selected or app_id in selected)
                               else Qt.CheckState.Unchecked)
            self._game_list.addItem(item)
        self._game_list.itemChanged.connect(self._on_item_changed)
        v.addWidget(self._game_list)

        self._game_count = QLabel()
        self._game_count.setProperty("muted", True)
        self._game_count.setWordWrap(True)
        v.addWidget(self._game_count)

        if not self._games:
            self._all_games.setEnabled(False)
            self._game_list.setEnabled(False)
            self._game_count.setText(tr("No installed games found. Log in to the "
                                        "sandbox's Steam first."))
        # New profile or empty app_ids → "all"; an explicit subset otherwise.
        self._all_games.setChecked(not existing or not existing.app_ids)
        self._on_all_games_toggled(self._all_games.isChecked())
        return box

    def _on_all_games_toggled(self, all_on: bool) -> None:
        # The list always stays enabled so it can be scrolled and browsed;
        # turning "all" on just (re)checks every game.
        if all_on and self._games:
            self._game_list.blockSignals(True)
            for i in range(self._game_list.count()):
                self._game_list.item(i).setCheckState(Qt.CheckState.Checked)
            self._game_list.blockSignals(False)
        self._update_game_count()

    def _on_item_changed(self, _item) -> None:
        # Touching a game means the user wants a custom set → leave "all" mode.
        if self._all_games.isChecked():
            self._all_games.blockSignals(True)
            self._all_games.setChecked(False)
            self._all_games.blockSignals(False)
        self._update_game_count()

    def _filter_games(self, text: str) -> None:
        needle = text.lower()
        for i in range(self._game_list.count()):
            item = self._game_list.item(i)
            item.setHidden(needle not in item.text().lower())

    def _update_game_count(self, *_a) -> None:
        if not self._games:
            return
        total = len(self._games)
        if self._all_games.isChecked():
            self._game_count.setText(tr("All {total} games included.", total=total))
        else:
            n = sum(self._game_list.item(i).checkState() == Qt.CheckState.Checked
                    for i in range(self._game_list.count()))
            self._game_count.setText(
                tr("{n} of {total} games selected.", n=n, total=total))

    def _on_accept(self) -> None:
        name = self._name.text().strip()
        try:
            # Single source of truth — the same guard AppConfig.upsert enforces.
            config.validate_client_name(name)
        except ValueError:
            QMessageBox.warning(self, tr("Invalid name"),
                                tr("Only letters, digits, '-' and '_' are allowed "
                                   "(must start with a letter or digit)."))
            return
        if self._existing is None and self._cfg.get(name) is not None:
            QMessageBox.warning(self, tr("Name taken"),
                                tr("A profile '{name}' already exists.", name=name))
            return
        resolution = self._resolution.currentText()
        if resolution == self._pick_label:
            resolution = "ask"
        elif resolution == self._custom_label:
            resolution = self._custom.text().strip()
            try:
                config.parse_dimensions(resolution)
            except (ValueError, TypeError):
                QMessageBox.warning(self, tr("Invalid resolution"),
                                    tr("Format: WidthxHeight@Hz, e.g. 1920x1080@60"))
                return
        if self._all_games.isChecked() or not self._games:
            app_ids: list[int] = []
        else:
            app_ids = [self._game_list.item(i).data(Qt.ItemDataRole.UserRole)
                       for i in range(self._game_list.count())
                       if self._game_list.item(i).checkState() == Qt.CheckState.Checked]
        port = self._port.value()
        clash = next((s for s in self._cfg.sessions
                      if s.sunshine_port_base == port and s.name != name), None)
        if clash is not None:
            QMessageBox.warning(self, tr("Port in use"),
                                tr("Port {port} is already used by profile '{name}'.",
                                   port=port, name=clash.name))
            return
        mounts = [ln.strip() for ln in self._mounts.toPlainText().splitlines()
                  if ln.strip()]
        try:
            for m in mounts:
                config.parse_extra_mount(m)
        except ValueError as e:
            QMessageBox.warning(self, tr("Invalid extra mount"), str(e))
            return
        base = self._existing or config.SessionConfig(name=name)
        self.result_profile = config.SessionConfig(
            name=name, resolution=resolution,
            dynamic_resolution=self._dynamic.isChecked(), app_ids=app_ids,
            backend=self._backend.currentData() or backends.DEFAULT,
            sunshine_port_base=port, home=base.home,
            sunshine_extra=dict(base.sunshine_extra),
            preview_interval_s=base.preview_interval_s,
            extra_mounts=mounts,
            library_rw=self._library_rw.isChecked(),
            moonshine_fec_percent=base.moonshine_fec_percent,
            moonshine_keyboard_layout=self._kb_layout.text().strip(),
            moonshine_keyboard_variant=self._kb_variant.text().strip(),
        )
        self.accept()


class DeleteDialog(QDialog):
    """Delete a profile — optionally including the sandbox data (gigabytes!)."""

    def __init__(self, parent, name: str, home, size: int | None) -> None:
        super().__init__(parent)
        self.setWindowTitle(tr("Delete '{name}'", name=name))
        self.delete_data = False
        lay = QVBoxLayout(self)
        lay.setSpacing(8)
        self._profile_only = QRadioButton(
            tr("Remove only the profile (keep sandbox data)"))
        self._profile_only.setChecked(True)
        self._with_data = QRadioButton(
            tr("Delete profile AND sandbox data: {home} ({size})",
               home=home, size=_fmt_size(size)))
        lay.addWidget(self._profile_only)
        lay.addWidget(self._with_data)

        self._confirm = QLineEdit()
        self._confirm.setPlaceholderText(tr("Type '{name}' to confirm", name=name))
        self._confirm.setVisible(False)
        lay.addWidget(self._confirm)

        warn = QLabel(tr("The sandbox holds a logged-in Steam account, settings "
                         "and save games for this client."))
        warn.setProperty("muted", True)
        warn.setWordWrap(True)
        lay.addWidget(warn)

        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok
                                   | QDialogButtonBox.StandardButton.Cancel)
        self._ok = buttons.button(QDialogButtonBox.StandardButton.Ok)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        lay.addWidget(buttons)

        def _update() -> None:
            with_data = self._with_data.isChecked()
            self._confirm.setVisible(with_data)
            self._ok.setEnabled(not with_data or self._confirm.text() == name)
            self.delete_data = with_data

        self._with_data.toggled.connect(_update)
        self._confirm.textChanged.connect(_update)
        _update()


class SandboxPage(QWidget):
    def __init__(self, ctx) -> None:
        super().__init__()
        self._ctx = ctx
        self._pool: list = []
        self._steam_proc: QProcess | None = None
        self._bootstrap_profile: str | None = None
        self._sizes: dict[str, int | None] = {}
        self._overlay_sizes: dict[str, int | None] = {}
        self._was_running = False
        self._build()
        ctx.config_changed.connect(self.refresh)
        self.refresh()

    # -- layout ----------------------------------------------------------
    def _build(self) -> None:
        root = QVBoxLayout(self)
        root.setContentsMargins(20, 16, 20, 16)
        root.setSpacing(12)

        frame, lay = card(tr("Steam sandboxes"))
        self._table = QTableWidget(0, len(_COLUMNS))
        self._table.setHorizontalHeaderLabels(
            [label() for _key, label, _s, _a in _COLUMNS])
        self._table.verticalHeader().setVisible(False)
        self._table.setSelectionBehavior(QTableWidget.SelectionBehavior.SelectRows)
        self._table.setSelectionMode(QTableWidget.SelectionMode.SingleSelection)
        self._table.setEditTriggers(QTableWidget.EditTrigger.NoEditTriggers)
        self._table.setAlternatingRowColors(True)
        # Fixed-token columns take exactly what they need; Name and Pairings
        # split the rest, so a long profile name or client list still fits at
        # the minimum window width.
        header = self._table.horizontalHeader()
        for col, (_key, _label, stretch, _align) in enumerate(_COLUMNS):
            header.setSectionResizeMode(
                col, QHeaderView.ResizeMode.Stretch if stretch
                else QHeaderView.ResizeMode.ResizeToContents)
        self._table.setMinimumHeight(160)
        self._table.itemSelectionChanged.connect(self._update_login_btn)
        tables.setup(self._table)
        lay.addWidget(self._table)

        buttons = QHBoxLayout()
        buttons.setSpacing(8)
        new_btn = QPushButton(tr("New …"))
        new_btn.clicked.connect(self._on_new)
        edit_btn = QPushButton(tr("Edit …"))
        edit_btn.clicked.connect(self._on_edit)
        self._delete_btn = QPushButton(tr("Delete …"))
        self._delete_btn.setProperty("danger", True)
        self._delete_btn.clicked.connect(self._on_delete)
        self._clear_overlay_btn = QPushButton(tr("Clear overlay …"))
        self._clear_overlay_btn.setToolTip(tr(
            "Discards this sandbox's writes onto the shared game libraries. Host "
            "libraries and the sandbox HOME are untouched."))
        self._clear_overlay_btn.clicked.connect(self._on_clear_overlay)
        self._stream_login_btn = QPushButton(tr("Streamed login"))
        self._stream_login_btn.setProperty("primary", True)
        self._stream_login_btn.setToolTip(tr(
            "Boots this sandbox into Big Picture's Steam sign-in over the "
            "stream. No window opens on the host."))
        self._stream_login_btn.clicked.connect(self._on_stream_login)
        self._login_btn = QPushButton(tr("Start Steam login"))
        self._login_btn.clicked.connect(self._on_bootstrap)
        buttons.addWidget(new_btn)
        buttons.addWidget(edit_btn)
        buttons.addWidget(self._delete_btn)
        buttons.addWidget(self._clear_overlay_btn)
        buttons.addStretch(1)
        buttons.addWidget(self._stream_login_btn)
        buttons.addWidget(self._login_btn)
        lay.addLayout(buttons)

        self._status = QLabel("")
        self._status.setProperty("muted", True)
        self._status.setWordWrap(True)
        lay.addWidget(self._status)
        root.addWidget(frame)

        hint = QLabel(tr(
            "'Streamed login' signs in over the stream, 'Start Steam login' opens "
            "the isolated Steam on the desktop. Either way the game library "
            "is provisioned afterwards."))
        hint.setProperty("muted", True)
        hint.setWordWrap(True)
        root.addWidget(hint)
        root.addStretch(1)

    # -- table -----------------------------------------------------------
    def _selected(self) -> config.SessionConfig | None:
        row = self._table.currentRow()
        if row < 0:
            return None
        return self._ctx.config.get(self._table.item(row, COL["name"]).text())

    def refresh(self) -> None:
        current = self._selected()
        selected = current.name if current is not None else None
        sessions = self._ctx.config.sessions
        with tables.refilling(self._table):
            self._table.setRowCount(len(sessions))
            for row, sc in enumerate(sessions):
                info = sandbox.inspect(sc)
                if sc.dynamic_resolution:
                    resolution = tr("Client (auto)")
                elif sc.is_ask():
                    resolution = tr("Pick at startup")
                else:
                    resolution = sc.resolution
                login = tr("✓ logged in") if info.logged_in else (
                    tr("empty") if not info.exists else tr("✗ no login"))
                paired = ", ".join(info.paired) if info.paired else "—"
                # Keyed, not positional: a column declared without a value raises
                # KeyError here instead of shifting every later cell one to the
                # left. An assert would not, it disappears under python -O.
                values = {
                    "name": sc.name,
                    "resolution": resolution,
                    "backend": backends.get_or_default(sc.backend).label,
                    "port": str(sc.sunshine_port_base),
                    "login": login,
                    "pairings": paired,
                    "size": _fmt_size(self._sizes.get(sc.name)),
                    "overlay": _fmt_size(self._overlay_sizes.get(sc.name)),
                }
                keys = {"port": sc.sunshine_port_base,
                        "size": self._sizes.get(sc.name) or -1,
                        "overlay": self._overlay_sizes.get(sc.name) or -1}
                for key, _label, _stretch, right in _COLUMNS:
                    value = values[key]
                    item = tables.SortItem(value, keys.get(key))
                    if right:
                        item.setTextAlignment(Qt.AlignmentFlag.AlignRight
                                              | Qt.AlignmentFlag.AlignVCenter)
                    # A long name or client list still elides at the minimum
                    # window width; the tooltip keeps it readable.
                    item.setToolTip(value)
                    self._table.setItem(row, COL[key], item)
        row = next((r for r in range(self._table.rowCount())
                    if self._table.item(r, COL["name"]).text() == selected), -1)
        if row >= 0:
            self._table.selectRow(row)
        self._update_login_btn()
        self._refresh_sizes()

    def _update_login_btn(self) -> None:
        """'Start Steam login' until the selected sandbox is logged in; after
        that the same button opens the sandbox Steam for settings/Proton."""
        sc = self._selected()
        logged_in = sc is not None and sandbox.steam_logged_in(sc.home_dir())
        self._login_btn.setText(tr("Open sandbox Steam") if logged_in
                                else tr("Start Steam login"))

    def on_snapshot(self, snap) -> None:
        """Re-measure the sizes once a session ends.

        The cached size is the reason: it is filled on first sight and never
        recomputed, so a sandbox that shrank during a session (the provisioner
        purges orphaned download staging at every start) kept showing its old
        number until the GUI restarted. A session end is the one moment the
        number can have changed without this page doing anything.
        """
        if self._was_running and not snap.running:
            name = snap.client_profile
            if name:
                self._sizes.pop(name, None)
                self._overlay_sizes.pop(name, None)
            else:
                self._sizes.clear()
                self._overlay_sizes.clear()
            self._refresh_sizes()
        self._was_running = snap.running

    def _refresh_sizes(self) -> None:
        profiles = [(sc.name, sc.home_dir()) for sc in self._ctx.config.sessions
                    if sc.name not in self._sizes and sc.home_dir().is_dir()]
        if not profiles:
            return

        def _measure() -> str:
            for name, home in profiles:
                self._sizes[name] = sandbox.size_bytes(home)
                self._overlay_sizes[name] = sandbox.overlay_size_bytes(home)
            return "sizes"

        start_action(self._pool, _measure, "Sizes", self._on_sizes_done)

    def _on_sizes_done(self, ok: bool, _msg: str) -> None:
        """Fill in the two size cells the background du just measured.

        By key, never by index: this writes into a rendered table, so a wrong
        index silently overwrites a neighbouring column.
        """
        if not ok:
            return
        with tables.refilling(self._table):
            for row in range(self._table.rowCount()):
                name = self._table.item(row, COL["name"]).text()
                for key, values in (("size", self._sizes),
                                    ("overlay", self._overlay_sizes)):
                    item = self._table.item(row, COL[key])
                    text = _fmt_size(values.get(name))
                    item.setText(text)
                    item.setToolTip(text)
                    if isinstance(item, tables.SortItem):
                        item.set_key(values.get(name) or -1)

    # -- profile CRUD ----------------------------------------------------
    def _on_new(self) -> None:
        dlg = ProfileDialog(self, self._ctx.config)
        if dlg.exec() and dlg.result_profile:
            self._ctx.config.upsert(dlg.result_profile)
            self._ctx.save()
            self._status.setText(tr(
                "Profile '{name}' created. Now use 'Start Steam login' to set "
                "it up.", name=dlg.result_profile.name))

    def _on_edit(self) -> None:
        sc = self._selected()
        if sc is None:
            self._status.setText(tr("No profile selected."))
            return
        dlg = ProfileDialog(self, self._ctx.config, existing=sc)
        if dlg.exec() and dlg.result_profile:
            self._ctx.config.upsert(dlg.result_profile)
            self._ctx.save()
            self._status.setText(tr("Profile '{name}' saved.", name=sc.name))

    def _on_delete(self) -> None:
        sc = self._selected()
        if sc is None:
            self._status.setText(tr("No profile selected."))
            return
        st = runtime.status()
        if st.running and st.client in (None, "", sc.name):
            self._status.setText(tr("Stop the running session first."))
            return
        home = sc.home_dir()
        dlg = DeleteDialog(self, sc.name, home, self._sizes.get(sc.name))
        if not dlg.exec():
            return
        self._ctx.config.remove(sc.name)
        self._ctx.save()
        self._sizes.pop(sc.name, None)
        self._overlay_sizes.pop(sc.name, None)
        if dlg.delete_data and home.exists():
            self._status.setText(tr("Deleting {home} …", home=home))
            self._delete_btn.setEnabled(False)

            def _delete() -> str:
                sandbox.delete(home)
                return tr("Deleted profile and sandbox data of '{name}'.", name=sc.name)

            start_action(self._pool, _delete, "Delete", self._on_delete_done)
        else:
            self._status.setText(tr(
                "Profile '{name}' removed (sandbox data kept at {home}).",
                name=sc.name, home=home))

    def _on_delete_done(self, ok: bool, msg: str) -> None:
        self._delete_btn.setEnabled(True)
        self._status.setText(msg if ok else tr("Error: {msg}", msg=msg))
        self.refresh()

    # -- overlay cleanup -------------------------------------------------
    def _on_clear_overlay(self) -> None:
        sc = self._selected()
        if sc is None:
            self._status.setText(tr("No profile selected."))
            return
        st = runtime.status()
        if st.running and st.client in (None, "", sc.name):
            self._status.setText(tr("Stop the running session first."))
            return
        size = self._overlay_sizes.get(sc.name)
        answer = QMessageBox.question(
            self, tr("Clear overlay?"),
            tr("Discard '{name}'s writes onto the shared game libraries "
               "({size})? Game updates applied in a session are lost and "
               "re-apply next time. The host libraries and the sandbox HOME "
               "are untouched.", name=sc.name, size=_fmt_size(size)),
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
            QMessageBox.StandardButton.Cancel)
        if answer != QMessageBox.StandardButton.Yes:
            return
        home = sc.home_dir()
        self._clear_overlay_btn.setEnabled(False)

        def _clear() -> str:
            sandbox.clear_overlays(home)
            return tr("Overlay of '{name}' cleared.", name=sc.name)

        # Force a re-measure of both sizes on the next refresh.
        self._sizes.pop(sc.name, None)
        self._overlay_sizes.pop(sc.name, None)
        start_action(self._pool, _clear, "Overlay", self._on_overlay_cleared)

    def _on_overlay_cleared(self, ok: bool, msg: str) -> None:
        self._clear_overlay_btn.setEnabled(True)
        self._status.setText(msg if ok else tr("Error: {msg}", msg=msg))
        self.refresh()

    # -- streamed login (Big Picture sign-in over the stream) ------------
    def _on_stream_login(self) -> None:
        sc = self._selected()
        if sc is None:
            self._status.setText(tr("No profile selected."))
            return
        if self._steam_proc is not None:
            self._status.setText(tr("A Steam login is already running."))
            return
        if runtime.status().running:
            self._status.setText(tr("Stop the running streaming session first. "
                                    "Steam can only run once."))
            return
        body = tr(
            "The sandbox\n{home}\nboots into Big Picture's Steam sign-in over "
            "the stream: connect with moonlight and log in with the QR code "
            "(Steam Mobile App) or the on-screen keyboard.\n\nContinue?",
            home=sc.home_dir())
        answer = QMessageBox.question(self, tr("Streamed login"), body)
        if answer != QMessageBox.StandardButton.Yes:
            return
        session = Session(sc)
        self._stream_login_btn.setEnabled(False)
        self._status.setText(tr("Starting login session …"))

        def _launch() -> str:
            session.login()
            return "started"

        start_action(self._pool, _launch, f"Streamed login {sc.name}",
                     self._on_stream_login_started)

    def _on_stream_login_started(self, ok: bool, msg: str) -> None:
        self._stream_login_btn.setEnabled(True)
        if not ok:
            self._status.setText(tr("Login session failed: {msg}", msg=msg))
            return
        self._status.setText(tr(
            "Login session running: connect with moonlight and sign in. "
            "Stop the session on the Session page when you are done. The "
            "next regular start provisions the game library."))

    # -- bootstrap (first-time Steam login) ------------------------------
    def _on_bootstrap(self) -> None:
        sc = self._selected()
        if sc is None:
            self._status.setText(tr("No profile selected."))
            return
        if self._steam_proc is not None:
            self._status.setText(tr("A Steam login is already running."))
            return
        if runtime.status().running:
            self._status.setText(tr("Stop the running streaming session first. "
                                    "Steam can only run once."))
            return
        if self._ctx.config.close_desktop_steam:
            body = tr("Steam will now start visibly with the isolated sandbox\n{home}\n"
                      "Any running desktop Steam will be closed.\n\n"
                      "Log in there (confirm Steam Guard), then close Steam.\n"
                      "Continue?", home=sc.home_dir())
        else:
            body = tr("Steam will now start visibly with the isolated sandbox\n{home}\n\n"
                      "Log in there (confirm Steam Guard), then close Steam.\n"
                      "Continue?", home=sc.home_dir())
        answer = QMessageBox.question(self, tr("Steam login"), body)
        if answer != QMessageBox.StandardButton.Yes:
            return
        self._bootstrap_profile = sc.name
        self._login_btn.setEnabled(False)
        self._status.setText(tr("Closing desktop Steam …")
                             if self._ctx.config.close_desktop_steam
                             else tr("Preparing sandbox …"))
        session = Session(sc)

        def _prepare() -> str:
            session.home.mkdir(parents=True, exist_ok=True)
            # The launcher resolves .steam/steam before anything else, so a
            # link escaping the sandbox would launch the desktop install.
            sandbox.drop_foreign_steam_links(session.home)
            session.close_host_steam()
            return "prepared"

        start_action(self._pool, _prepare, "Prepare", self._on_prepared)

    def _on_prepared(self, ok: bool, msg: str) -> None:
        sc = self._ctx.config.get(self._bootstrap_profile or "")
        if not ok or sc is None:
            self._finish_bootstrap(tr("Preparation failed: {msg}", msg=msg))
            return
        # Not systemEnvironment()+HOME: Steam prefers XDG over HOME, so the
        # sandbox env has to repoint both (see sandbox.steam_env).
        env = QProcessEnvironment()
        for key, val in sandbox.steam_env(sc.home_dir()).items():
            env.insert(key, val)
        proc = QProcess(self)
        proc.setProcessEnvironment(env)
        proc.finished.connect(self._on_steam_finished)
        proc.errorOccurred.connect(self._on_steam_error)
        self._steam_proc = proc
        proc.start("steam", [])
        self._status.setText(tr(
            "Steam is running isolated for '{name}'. Log in, then close "
            "Steam (Steam → Exit).", name=sc.name))

    def _on_steam_error(self, _error) -> None:
        if self._steam_proc is not None and \
                self._steam_proc.state() == QProcess.ProcessState.NotRunning:
            self._steam_proc = None
            self._finish_bootstrap(tr("Steam could not be started. Is it installed?"))

    def _on_steam_finished(self, _code: int, _status) -> None:
        self._steam_proc = None
        sc = self._ctx.config.get(self._bootstrap_profile or "")
        if sc is None:
            self._finish_bootstrap(tr("Profile vanished. Nothing was provisioned."))
            return
        session = Session(sc)
        if not session.is_bootstrapped():
            self._finish_bootstrap(tr("Steam exited but no login was found. Try "
                                      "'Start Steam login' again."))
            return
        self._status.setText(tr("Login detected, provisioning the game library …"))

        def _provision() -> str:
            session.provision_apps()
            return tr("'{name}' is set up. Start the session on the "
                      "'Session' page.", name=sc.name)

        start_action(self._pool, _provision, "Provision", self._on_provisioned)

    def _on_provisioned(self, ok: bool, msg: str) -> None:
        self._finish_bootstrap(msg if ok else tr("Provisioning failed: {msg}", msg=msg))

    def _finish_bootstrap(self, msg: str) -> None:
        self._bootstrap_profile = None
        self._login_btn.setEnabled(True)
        self._status.setText(msg)
        self.refresh()
