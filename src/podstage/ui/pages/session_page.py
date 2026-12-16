"""Session page — start/stop the stream, live telemetry, stream quality.

The page renders explicit states: stopped → starting… → running (client) →
stopping…, plus an error state with the failure message. Start/stop run on
worker threads; telemetry snapshots arrive from the app-owned PollWorker.
"""

import os
from collections.abc import Callable

from PyQt6.QtCore import QPoint, Qt, QUrl, pyqtSignal
from PyQt6.QtGui import QDesktopServices, QGuiApplication, QPixmap
from PyQt6.QtWidgets import (
    QCheckBox,
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QFrame,
    QHBoxLayout,
    QInputDialog,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QToolTip,
    QVBoxLayout,
    QWidget,
)

from ... import config
from ...core import backends, games, monitor, runtime
from ...core.actions import ActionError, Blocked, FieldErrors, StartRequest, play
from .. import codes, theme
from ..i18n import tr
from ..widgets import (
    AspectPixmapLabel,
    CaptionRow,
    ComboBox,
    InfoRow,
    Meter,
    SpinBox,
    align_captions,
    card,
)
from ..workers import PoolOwner, start_action
from .games_page import HostLockDialog
from .sandbox_page import start_streamed_login
from .takeover import DesktopSteamDialog

try:  # fallback reference for the RAM meter when /proc/meminfo is unreadable
    _RAM_TOTAL_MB = (os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")) >> 20
except (ValueError, OSError):
    _RAM_TOTAL_MB = 0

# sunshine NVENC quality knobs (sunshine.conf value → translated label builder).
# Built inside the widget so tr() resolves after the language is set.
_PRESET_LABELS = {
    "1": lambda: tr("fastest encoding (default)"), "2": lambda: tr("faster"),
    "3": lambda: tr("fast"), "4": lambda: tr("balanced"), "5": lambda: tr("slow"),
    "6": lambda: tr("slower"), "7": lambda: tr("best quality"),
}
_TWOPASS_LABELS = {
    "disabled": lambda: tr("off"),
    "quarter_res": lambda: tr("quarter resolution (default)"),
    "full_res": lambda: tr("full resolution"),
}
# sunshine VAAPI quality knobs (AMD path). Values verified against sunshine's
# configuration docs (vaapi_quality / vaapi_rc / vaapi_strict_rc_buffer).
_VAAPI_QUALITY_LABELS = {
    "auto": lambda: tr("auto (default)"), "speed": lambda: tr("speed"),
    "balanced": lambda: tr("balanced"), "quality": lambda: tr("quality"),
}
_VAAPI_RC_LABELS = {
    "auto": lambda: tr("auto (default)"),
    "vbr": lambda: tr("variable bitrate"),
    "cbr": lambda: tr("constant bitrate"),
    "cqp": lambda: tr("constant quality (QP)"),
    "icq": lambda: tr("intelligent constant quality"),
    "qvbr": lambda: tr("quality-defined VBR"),
    "avbr": lambda: tr("average VBR"),
}
# sunshine's virtual pad (sunshine.conf `gamepad`). Values verified against
# sunshine's configuration docs; xone/xseries are newer than plain x360 and
# switch/generic exist for clients that report themselves oddly.
_GAMEPAD_CHOICES = ("auto", "x360", "xone", "xseries", "ds4", "ds5",
                    "switch", "generic")
_GAMEPAD_LABELS = {
    "auto": lambda: tr("auto (client decides)"),
    "x360": lambda: tr("Xbox 360"),
    "xone": lambda: tr("Xbox One"),
    "xseries": lambda: tr("Xbox Series"),
    "ds4": lambda: tr("DualShock 4 (PS4)"),
    "ds5": lambda: tr("DualSense (PS5)"),
    "switch": lambda: tr("Switch Pro"),
    "generic": lambda: tr("generic HID"),
}


# Start gates the page answers with a dialog; any other blocker is shown.
_ASKED = ("sandbox_steam_open", "resolution_needed", "host_lock",
          "desktop_steam_account")


# play.finish_login's refusals while the shown state is older than the
# session (another front end continued first).
_CONTINUE_REFUSALS = {
    "not_login_session": lambda: tr("The login session is no longer running."),
    "no_login": lambda: tr("Steam has no login yet."),
}


def _ui_errors(fn):
    """Run ``fn`` on a worker; a refusal with a code becomes its UI sentence
    (the worker shows ``str`` of whatever is raised). Blocker texts apply to
    ``Blocked`` only: a stop refused with ``other_session`` names the owner."""
    try:
        return fn()
    except Blocked as e:
        b = e.blockers[0]
        raise RuntimeError(codes.blocker_text(b.code, b.detail)) from e
    except ActionError as e:
        if e.code in _CONTINUE_REFUSALS:
            raise RuntimeError(_CONTINUE_REFUSALS[e.code]()) from e
        if e.code == "sandbox_steam_close_failed":
            raise RuntimeError(tr(
                "Could not close the sandbox Steam. Close it manually.")) from e
        if e.code == "desktop_steam_close_failed":
            raise RuntimeError(tr(
                "Could not close desktop Steam. Close it manually.")) from e
        if e.code == "other_session" and e.extra.get("owner"):
            raise RuntimeError(tr(
                "The running session belongs to sandbox '{name}'. Select it "
                "to stop it.", name=e.extra["owner"])) from e
        raise


class PairDialog(QDialog):
    """Submit the PIN moonlight shows to pair a new client."""

    def __init__(self, parent, default_name: str, advertised: str = "") -> None:
        super().__init__(parent)
        self.setWindowTitle(tr("Pair client"))
        self.setMinimumWidth(320)
        form = QFormLayout(self)
        form.setSpacing(8)
        self.pin = QLineEdit()
        self.pin.setPlaceholderText(tr("PIN from Moonlight, e.g. 1234"))
        self.pin.setMaxLength(4)
        self.name = QLineEdit(default_name)
        form.addRow("PIN", self.pin)
        form.addRow(tr("Device name"), self.name)
        hint = QLabel(tr("Select '{server}' in Moonlight and enter the 4-digit "
                         "PIN it shows here.", server=advertised or default_name))
        hint.setProperty("muted", True)
        hint.setWordWrap(True)
        form.addRow(hint)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok
                                   | QDialogButtonBox.StandardButton.Cancel)
        ok = buttons.button(QDialogButtonBox.StandardButton.Ok)
        ok.setEnabled(False)
        self.pin.textChanged.connect(
            lambda t: ok.setEnabled(len(t.strip()) == 4 and t.strip().isdigit()))
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)


class WebUiDialog(QDialog):
    """The sunshine web-UI URL and its generated login, with a button to open
    it. The login is per install, so it is shown here rather than hidden."""

    def __init__(self, parent, url: str, user: str, password: str) -> None:
        super().__init__(parent)
        self.setWindowTitle(tr("sunshine web UI"))
        self.setMinimumWidth(400)
        form = QFormLayout(self)
        form.setSpacing(8)
        for label, value in (("URL", url), (tr("User"), user),
                             (tr("Password"), password)):
            field = QLineEdit(value)
            field.setReadOnly(True)
            field.setCursorPosition(0)
            form.addRow(label, field)
        buttons = QDialogButtonBox()
        copy_btn = buttons.addButton(tr("Copy password"),
                                     QDialogButtonBox.ButtonRole.ActionRole)
        open_btn = buttons.addButton(tr("Open in browser"),
                                     QDialogButtonBox.ButtonRole.ActionRole)
        buttons.addButton(tr("Close"), QDialogButtonBox.ButtonRole.RejectRole)
        copy_btn.clicked.connect(
            lambda: QGuiApplication.clipboard().setText(password))
        # Must not close the dialog: on Wayland openUrl goes through the
        # desktop portal and the request dies with the parent window.
        open_btn.clicked.connect(lambda: QDesktopServices.openUrl(QUrl(url)))
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)


class SessionPage(PoolOwner, QWidget):
    action_failed = pyqtSignal(str)  # a start or stop worker error, for the tray

    def __init__(self, ctx) -> None:
        super().__init__()
        self._ctx = ctx
        # Raises the window before a dialog or an error line the user must
        # see; MainWindow sets it, a hidden tray window otherwise swallows both.
        self.reveal: Callable[[], None] = lambda: None
        # Latch: a stop from this process ran. The tray clears it when it
        # handles the running -> stopped transition, so the user's own stop
        # raises no "session ended" message. A running snapshot after a stopped
        # one (a new session) clears it too.
        self.own_stop = False
        self._own_stop_seen_stopped = False
        # own_stop set by a continue: its stop may fall between two polls,
        # so the next running snapshot clears it as well.
        self._own_stop_continue = False
        self._pool: list = []
        # "start" | "continue" | "stop" while a worker runs
        self._pending: str | None = None
        self._running = False  # a session streams, per the last snapshot
        self._last_error = ""
        # GPU vendor decides which encoder-tuning panel and telemetry rows the
        # page shows (NVENC vs VAAPI). Resolved once; PS_GPU_VENDOR overrides.
        self._nvidia = runtime.gpu_vendor() not in runtime.MESA_VENDORS
        self._build()
        ctx.config_changed.connect(self._reload_profiles)
        self._reload_profiles()

    # -- layout ----------------------------------------------------------
    def _build(self) -> None:
        # The sunshine panel is taller than one window height at the minimum
        # size: scroll instead of letting the layout crush every row.
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setFrameShape(QFrame.Shape.NoFrame)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        body = QWidget()
        scroll.setWidget(body)
        outer.addWidget(scroll)
        root = QVBoxLayout(body)
        root.setContentsMargins(20, 16, 20, 16)
        root.setSpacing(12)
        root.addWidget(self._build_desktop_bar())
        root.addWidget(self._build_session_card())
        root.addWidget(self._build_preview_card())
        root.addWidget(self._build_load_card())
        root.addWidget(self._build_quality_card())
        root.addStretch(1)

    def _build_desktop_bar(self) -> QWidget:
        """Warning while the running session's desktop conflicts hold
        (``Snapshot.desktop_steam`` / ``desktop_games``). Detection only:
        podstage has no hook in host Steam."""
        self._desktop_bar = QFrame()
        self._desktop_bar.setProperty("card", True)
        self._desktop_bar.setStyleSheet(f"QFrame {{ border-color: {theme.WARN}; }}")
        lay = QVBoxLayout(self._desktop_bar)
        lay.setContentsMargins(12, 8, 12, 8)
        self._desktop_text = QLabel("")
        self._desktop_text.setProperty("status", "warn")
        self._desktop_text.setWordWrap(True)
        lay.addWidget(self._desktop_text)
        self._desktop_bar.hide()
        return self._desktop_bar

    def _build_session_card(self) -> QWidget:
        frame, lay = card(tr("Session"))
        top = QHBoxLayout()
        top.setSpacing(8)
        self._client = ComboBox()
        self._client.currentTextChanged.connect(self._on_profile_selected)
        self._start_btn = QPushButton(tr("Start"))
        self._start_btn.setProperty("primary", True)
        self._start_btn.clicked.connect(self._on_start)
        # Visible while the selected sandbox needs its Steam login (on_snapshot).
        self._login_btn = QPushButton(tr("Steam login"))
        self._login_btn.setToolTip(tr(
            "Sign in to Steam over the stream: connect with Moonlight and use "
            "the QR code (Steam Mobile App) or the on-screen keyboard."))
        self._login_btn.setVisible(False)
        self._login_btn.clicked.connect(self._on_login)
        # Visible while the selected sandbox streams its login and Steam
        # has the login (Snapshot.login, logged_in).
        self._continue_btn = QPushButton(tr("Continue with your library"))
        self._continue_btn.setProperty("primary", True)
        self._continue_btn.setVisible(False)
        self._continue_btn.clicked.connect(self._on_continue)
        self._stop_btn = QPushButton(tr("Stop"))
        self._stop_btn.setProperty("danger", True)
        self._stop_btn.clicked.connect(self._on_stop)
        self._pair_btn = QPushButton(tr("Pair …"))
        self._pair_btn.setToolTip(tr("Pair a Moonlight client by PIN"))
        self._pair_btn.setEnabled(False)
        self._pair_btn.clicked.connect(self._on_pair)
        # "Sandbox", not "Client": the box picks the profile whose
        # sandbox is streamed. The clients are the moonlight devices
        # paired to it, which is what the Pair button next to it means.
        top.addWidget(QLabel(tr("Sandbox")))
        top.addWidget(self._client, 1)
        top.addWidget(self._start_btn)
        top.addWidget(self._login_btn)
        top.addWidget(self._continue_btn)
        top.addWidget(self._stop_btn)
        top.addWidget(self._pair_btn)
        lay.addLayout(top)

        self._state = QLabel("…")
        self._state.setObjectName("sessionState")
        lay.addWidget(self._state)
        self._detail = QLabel("")
        self._detail.setProperty("muted", True)
        self._detail.setWordWrap(True)
        lay.addWidget(self._detail)

        self._game = InfoRow(tr("Game"))
        self._resolution = InfoRow(tr("Resolution"))
        # Per-profile setting, shown here and in the profile dialog. Editable
        # while stopped; locked and showing the running backend while running.
        # Hand-built to sit in the same caption column as the InfoRows
        # above it; align_captions takes anything carrying caption_label.
        self._backend_row = CaptionRow()
        brow = QHBoxLayout(self._backend_row)
        brow.setContentsMargins(0, 0, 0, 0)
        brow.setSpacing(8)
        caption = QLabel(tr("Backend"))
        caption.setProperty("muted", True)
        caption.setFixedWidth(
            max(48, caption.fontMetrics().horizontalAdvance(tr("Backend")) + 4))
        self._backend_row.caption_label = caption
        self._backend = ComboBox()
        for spec in backends.BACKENDS.values():
            self._backend.addItem(spec.label, spec.name)
        self._backend.currentIndexChanged.connect(self._on_backend_selected)
        brow.addWidget(caption)
        brow.addWidget(self._backend)
        brow.addStretch(1)

        # The name moonlight lists and the server announces. Durable here (in
        # sunshine it lives in the tmpfs config, rewritten at every start).
        self._stream_name_row = CaptionRow()
        nrow = QHBoxLayout(self._stream_name_row)
        nrow.setContentsMargins(0, 0, 0, 0)
        nrow.setSpacing(8)
        name_caption = QLabel(tr("Server name"))
        name_caption.setProperty("muted", True)
        name_caption.setFixedWidth(max(
            48, name_caption.fontMetrics().horizontalAdvance(
                tr("Server name")) + 4))
        self._stream_name_row.caption_label = name_caption
        self._stream_name = QLineEdit()
        self._stream_name.setMaxLength(play.STREAM_NAME_MAX)
        self._stream_name.setToolTip(tr(
            "Name in Moonlight. Empty: the default shown."))
        self._stream_name.editingFinished.connect(self._persist_stream_name)
        nrow.addWidget(name_caption)
        nrow.addWidget(self._stream_name, 1)
        align_captions(self._game, self._resolution, self._backend_row,
                       self._stream_name_row)
        for w in (self._game, self._resolution, self._backend_row,
                  self._stream_name_row):
            lay.addWidget(w)
        return frame

    def _build_preview_card(self) -> QWidget:
        frame, lay = card(tr("Preview"))
        header = QHBoxLayout()
        header.setSpacing(8)
        header.addWidget(QLabel(tr("Refresh every")))
        self._preview_interval = SpinBox()
        # Click-only focus: otherwise disabling Start on session start hands
        # keyboard focus to this box, which selects its value (blue highlight).
        self._preview_interval.setFocusPolicy(Qt.FocusPolicy.ClickFocus)
        self._preview_interval.setRange(0, 300)
        self._preview_interval.setSpecialValueText(tr("off"))  # 0 → off
        self._preview_interval.setToolTip(tr(
            "Capture interval, 0 = off."))
        # valueChanged only toggles the unit label (cheap, no save); persistence
        # is on editingFinished so typing isn't interrupted by a save→reload.
        self._preview_interval.valueChanged.connect(
            lambda v: self._sec_label.setVisible(v > 0))
        self._preview_interval.editingFinished.connect(self._persist_preview)
        header.addWidget(self._preview_interval)
        # "s" as a separate unit label, not baked into the editable field; hidden
        # when the value is 0 ("off").
        self._sec_label = QLabel("s")
        self._sec_label.setProperty("muted", True)
        header.addWidget(self._sec_label)
        header.addStretch(1)
        lay.addLayout(header)

        self._thumb = AspectPixmapLabel()
        self._thumb.setProperty("muted", True)
        self._thumb.hide()  # no empty box: shown while a session streams
        self._thumb_pix: QPixmap | None = None
        self._thumb_mtime = 0.0  # skip reloading an unchanged preview each poll
        lay.addWidget(self._thumb)
        return frame

    def _build_load_card(self) -> QWidget:
        frame, lay = card(tr("Performance"))
        # Game FPS from the in-container probe (experimental feature, off by
        # default): the row only exists while it is switched on.
        self._fps = InfoRow("FPS")
        lay.addWidget(self._fps)
        self._cpu = Meter("CPU")
        self._ram = Meter("RAM")
        self._gpu = Meter("GPU")
        self._vram = Meter("VRAM")
        rows: list[QWidget] = [self._cpu, self._ram, self._gpu, self._vram]
        # The NVENC session count is an NVIDIA-only signal (nvidia-smi); the
        # amdgpu kernel interface exposes no per-encoder counter (Intel gets
        # only a busy % via intel_gpu_top), so drop the row rather than show a
        # permanently empty one.
        self._nvenc = InfoRow("NVENC") if self._nvidia else None
        if self._nvenc is not None:
            rows.append(self._nvenc)
        for w in rows:
            lay.addWidget(w)
        return frame

    def _build_quality_card(self) -> QWidget:
        frame, lay = card(tr("Stream quality"))
        # The two backends expose entirely different knobs, so the card swaps
        # its panel with the selected profile's backend rather than greying
        # one set out (see _load_backend).
        self._sunshine_panel = QWidget()
        panel_lay = QVBoxLayout(self._sunshine_panel)
        panel_lay.setContentsMargins(0, 0, 0, 0)
        panel_lay.setSpacing(8)
        row = QHBoxLayout()
        row.setSpacing(8)
        # NVENC (NVIDIA) and VAAPI (AMD/Intel) expose different encoder knobs;
        # the runtime already picks the matching sunshine encoder by GPU vendor.
        if self._nvidia:
            self._build_nvenc_row(row)
        else:
            self._build_vaapi_row(row)
        panel_lay.addLayout(row)
        # Input is the other half of "server-side" quality: a client that
        # reports itself wrong otherwise gets the pad sunshine guesses.
        panel_lay.addLayout(self._build_gamepad_row())
        lay.addWidget(self._sunshine_panel)
        self._moonshine_panel = self._build_moonshine_row()
        lay.addWidget(self._moonshine_panel)

        bottom = QHBoxLayout()
        self._quality_hint = QLabel(tr("Bitrate and codec: set in Moonlight."))
        self._quality_hint.setProperty("muted", True)
        self._quality_hint.setWordWrap(True)
        self._apply_btn = QPushButton(tr("Apply live"))
        self._apply_btn.setToolTip(tr("Apply immediately to the running session "
                                      "(stream briefly reconnects)"))
        self._apply_btn.clicked.connect(self._on_apply_quality)
        self._web_btn = QPushButton(tr("Open sunshine web UI"))
        self._web_btn.clicked.connect(self._open_web_ui)
        bottom.addWidget(self._quality_hint, 1)
        bottom.addWidget(self._apply_btn)
        bottom.addWidget(self._web_btn)
        lay.addLayout(bottom)
        return frame

    def _build_gamepad_row(self) -> QHBoxLayout:
        """sunshine's virtual pad, persisted like the encoder knobs.

        With ``auto`` sunshine picks the pad from what the client reports, and
        some clients report incorrectly (that is the bug this fixes); pinning a
        type removes the guess.
        """
        row = QHBoxLayout()
        row.setSpacing(8)
        self._gamepad = ComboBox()
        for value in _GAMEPAD_CHOICES:
            self._gamepad.addItem(_GAMEPAD_LABELS[value](), value)
        self._gamepad.setToolTip(tr(
            "'auto' follows the client; pin one if a client gets the wrong "
            "pad."))
        self._gamepad.currentIndexChanged.connect(self._persist_gamepad)
        row.addWidget(QLabel(tr("Gamepad")))
        row.addWidget(self._gamepad, 1)
        row.addStretch(1)
        return row

    def _build_moonshine_row(self) -> QWidget:
        """moonshine's one transport knob. It has no config API, so this is
        saved to the profile and applied at the next session start."""
        panel = QWidget()
        row = QHBoxLayout(panel)
        row.setContentsMargins(0, 0, 0, 0)
        row.setSpacing(8)
        self._fec = SpinBox()
        self._fec.setFocusPolicy(Qt.FocusPolicy.ClickFocus)
        # -1 is the minimum so it can carry the special text: 0 is a real
        # setting of its own ("no FEC"), not a stand-in for "leave default".
        self._fec.setRange(-1, 100)
        # Spell the default out: the adjacent value (0) turns FEC off entirely.
        self._fec.setSpecialValueText(
            tr("moonshine default ({pct} %)", pct=config.MOONSHINE_FEC_DEFAULT))
        self._fec.setSuffix(" %")
        self._fec.setToolTip(tr(
            "Packet-loss redundancy; more costs bandwidth. 0 = off."))
        self._fec.editingFinished.connect(self._persist_moonshine)
        row.addWidget(QLabel(tr("Error correction")))
        row.addWidget(self._fec)
        self._grace = SpinBox()
        self._grace.setFocusPolicy(Qt.FocusPolicy.ClickFocus)
        self._grace.setRange(1, 240)
        self._grace.setSuffix(tr(" min"))
        self._grace.setToolTip(tr(
            "Time without a client before moonshine ends the session and "
            "game."))
        self._grace.editingFinished.connect(self._persist_moonshine)
        row.addWidget(QLabel(tr("Keep without client")))
        row.addWidget(self._grace)
        row.addStretch(1)
        return panel

    def _persist_moonshine(self) -> None:
        if self._patch({"moonshine_fec_percent": self._fec.value(),
                        "moonshine_disconnect_grace_min": self._grace.value()}):
            self._quality_hint.setText(tr("Saved. Applies at the next session start."))

    def _build_nvenc_row(self, row: QHBoxLayout) -> None:
        self._preset = ComboBox()
        for value in ("1", "2", "3", "4", "5", "6", "7"):
            self._preset.addItem(f"P{value} | {_PRESET_LABELS[value]()}", value)
        self._twopass = ComboBox()
        for value in ("disabled", "quarter_res", "full_res"):
            self._twopass.addItem(_TWOPASS_LABELS[value](), value)
        self._vbv = SpinBox()
        self._vbv.setRange(0, 400)
        self._vbv.setSingleStep(25)
        self._vbv.setToolTip(tr(
            "Larger: fewer artifacts in fast motion. 0 = default."))
        # Combos persist on change (survives restarts). The spinbox persists on
        # editingFinished (Enter / focus-out), NOT valueChanged: saving on every
        # keystroke emits config_changed → reload → setValue, which would clobber
        # the digits you're still typing. The button applies to a LIVE session.
        self._preset.currentIndexChanged.connect(self._persist_quality)
        self._twopass.currentIndexChanged.connect(self._persist_quality)
        self._vbv.editingFinished.connect(self._persist_quality)
        row.addWidget(QLabel(tr("NVENC preset")))
        row.addWidget(self._preset, 1)
        row.addWidget(QLabel("Two-Pass"))
        row.addWidget(self._twopass, 1)
        row.addWidget(QLabel("VBV"))
        row.addWidget(self._vbv)
        vbv_unit = QLabel("%")
        vbv_unit.setProperty("muted", True)
        row.addWidget(vbv_unit)

    def _build_vaapi_row(self, row: QHBoxLayout) -> None:
        self._vaapi_quality = ComboBox()
        for value in ("auto", "speed", "balanced", "quality"):
            self._vaapi_quality.addItem(_VAAPI_QUALITY_LABELS[value](), value)
        self._vaapi_quality.setToolTip(tr(
            "VAAPI quality profile: the encoder's speed/quality tradeoff."))
        self._vaapi_rc = ComboBox()
        for value in ("auto", "vbr", "cbr", "cqp", "icq", "qvbr", "avbr"):
            self._vaapi_rc.addItem(_VAAPI_RC_LABELS[value](), value)
        self._vaapi_rc.setToolTip(tr(
            "VAAPI rate-control mode. Not every mode works on every GPU."))
        self._vaapi_strict = QCheckBox(tr("Strict RC buffer"))
        self._vaapi_strict.setToolTip(tr(
            "Fewer dropped frames on scene changes, at the cost of quality "
            "during motion."))
        self._vaapi_quality.currentIndexChanged.connect(self._persist_quality)
        self._vaapi_rc.currentIndexChanged.connect(self._persist_quality)
        self._vaapi_strict.toggled.connect(self._persist_quality)
        row.addWidget(QLabel(tr("VAAPI quality")))
        row.addWidget(self._vaapi_quality, 1)
        row.addWidget(QLabel(tr("Rate control")))
        row.addWidget(self._vaapi_rc, 1)
        row.addWidget(self._vaapi_strict)

    # -- profiles --------------------------------------------------------
    def _profile(self) -> config.SessionConfig | None:
        return self._ctx.config.get(self._client.currentText())

    def _patch(self, patch: dict) -> bool:
        """Write ``patch`` to the selected sandbox and adopt the file. The
        page never edits ``ctx.config`` itself: a config changed in memory
        stops adopting foreign writes, silently. FieldErrors propagate."""
        sc = self._profile()
        if sc is None:
            return False
        play.update_sandbox(sc.name, patch, self._ctx.config)
        self._ctx.reload_if_changed()
        return True

    def _reload_profiles(self) -> None:
        current = self._client.currentText()
        self._client.blockSignals(True)
        self._client.clear()
        self._client.addItems([s.name for s in self._ctx.config.sessions])
        if current:
            idx = self._client.findText(current)
            self._client.setCurrentIndex(max(idx, 0))
        self._client.blockSignals(False)
        self._on_profile_selected()

    def _on_profile_selected(self, _name: str = "") -> None:
        sc = self._profile()
        if sc is None:
            return
        self._load_quality(sc)
        self._load_backend(sc)
        self._load_preview(sc)

    def _set_backend_combo(self, name: str) -> None:
        idx = self._backend.findData(name)
        if idx < 0 or idx == self._backend.currentIndex():
            return
        self._backend.blockSignals(True)
        self._backend.setCurrentIndex(idx)
        self._backend.blockSignals(False)

    def _on_backend_selected(self) -> None:
        """Write the picked backend to the profile.

        It cannot apply to a running session (different server, different
        pairings): the box is disabled while one runs, and
        ``play.update_sandbox`` refuses the change then.
        """
        sc = self._profile()
        chosen = self._backend.currentData()
        if sc is None or not chosen or chosen == sc.backend:
            return
        # The reload swaps the quality panel with it (_on_profile_selected).
        try:
            self._patch({"backend": chosen})
        except ActionError as e:
            # The box follows the last snapshot; a session that started
            # or is starting since then refuses the change.
            self._set_backend_combo(sc.backend)
            QToolTip.showText(
                self._backend.mapToGlobal(QPoint(0, self._backend.height())),
                tr("Stop the session to switch the backend.")
                if e.code == "session_running" else codes.blocker_text(e.code, str(e)),
                self._backend)

    def _load_backend(self, sc: config.SessionConfig) -> None:
        """Show the panel that belongs to this profile's backend.

        sunshine has encoder knobs applied through its config API; moonshine
        has one transport knob and no API, so its value is saved to the
        profile and takes effect at the next start. The web UI button is
        sunshine's alone.
        """
        spec = backends.get_or_default(sc.backend)
        self._set_backend_combo(spec.name)
        sunshine = spec.name == backends.SUNSHINE.name
        self._sunshine_panel.setVisible(sunshine)
        self._moonshine_panel.setVisible(not sunshine)
        self._apply_btn.setVisible(spec.live_config)
        self._web_btn.setVisible(spec.web_port_off is not None)
        self._load_stream_name(sc)
        if sunshine:
            self._quality_hint.setText(tr("Bitrate and codec: set in Moonlight."))
        else:
            self._fec.blockSignals(True)
            self._fec.setValue(sc.moonshine_fec_percent)
            self._fec.blockSignals(False)
            self._grace.blockSignals(True)
            self._grace.setValue(sc.moonshine_disconnect_grace_min)
            self._grace.blockSignals(False)
            self._quality_hint.setText(tr("Bitrate and codec: set in Moonlight."))

    def _load_preview(self, sc: config.SessionConfig) -> None:
        if self._preview_interval.hasFocus():  # don't clobber an in-progress edit
            return
        self._preview_interval.blockSignals(True)
        self._preview_interval.setValue(sc.preview_interval_s)
        self._preview_interval.blockSignals(False)
        self._sec_label.setVisible(sc.preview_interval_s > 0)

    def _persist_preview(self) -> None:
        """Save the preview interval to the profile; takes effect next start."""
        self._sec_label.setVisible(self._preview_interval.value() > 0)
        self._patch({"preview_interval_s": self._preview_interval.value()})

    def _load_quality(self, sc: config.SessionConfig) -> None:
        if self._nvidia:
            self._load_nvenc_quality(sc)
        else:
            self._load_vaapi_quality(sc)
        self._load_gamepad(sc)

    def _load_gamepad(self, sc: config.SessionConfig) -> None:
        value = sc.sunshine_extra.get("gamepad", "auto")
        self._gamepad.blockSignals(True)
        self._gamepad.setCurrentIndex(max(0, self._gamepad.findData(value)))
        self._gamepad.blockSignals(False)

    def _load_stream_name(self, sc: config.SessionConfig) -> None:
        if self._stream_name.hasFocus():  # never clobber an in-progress edit
            return
        self._stream_name.blockSignals(True)
        self._stream_name.setText(sc.stream_name)
        self._stream_name.setPlaceholderText(
            backends.get_or_default(sc.backend).advertised_name(sc.name))
        self._stream_name.blockSignals(False)

    def _persist_stream_name(self) -> None:
        """Save the announced name to the profile; applies at the next start."""
        try:
            self._patch({"stream_name": self._stream_name.text().strip()})
        except FieldErrors:
            # Not modal: a dialog takes the focus and fires editingFinished
            # a second time.
            QToolTip.showText(
                self._stream_name.mapToGlobal(QPoint(0, self._stream_name.height())),
                tr("Not saved: at most {n} characters, no control characters.",
                   n=play.STREAM_NAME_MAX), self._stream_name)

    def _load_nvenc_quality(self, sc: config.SessionConfig) -> None:
        preset = sc.sunshine_extra.get("nvenc_preset", "1")
        twopass = sc.sunshine_extra.get("nvenc_twopass", "quarter_res")
        # blockSignals: loading must not trip _persist_quality (it would write
        # the config back on every profile switch and could recurse).
        for box, data in ((self._preset, preset), (self._twopass, twopass)):
            box.blockSignals(True)
            box.setCurrentIndex(max(0, box.findData(data)))
            box.blockSignals(False)
        if not self._vbv.hasFocus():  # never overwrite an in-progress edit
            self._vbv.blockSignals(True)
            try:
                self._vbv.setValue(int(sc.sunshine_extra.get("nvenc_vbv_increase", "0")))
            except ValueError:
                self._vbv.setValue(0)
            self._vbv.blockSignals(False)

    def _load_vaapi_quality(self, sc: config.SessionConfig) -> None:
        quality = sc.sunshine_extra.get("vaapi_quality", "auto")
        rc = sc.sunshine_extra.get("vaapi_rc", "auto")
        strict = sc.sunshine_extra.get("vaapi_strict_rc_buffer", "disabled")
        for box, data in ((self._vaapi_quality, quality), (self._vaapi_rc, rc)):
            box.blockSignals(True)
            box.setCurrentIndex(max(0, box.findData(data)))
            box.blockSignals(False)
        self._vaapi_strict.blockSignals(True)
        self._vaapi_strict.setChecked(strict == "enabled")
        self._vaapi_strict.blockSignals(False)

    def _quality_changes(self) -> dict[str, str]:
        if self._nvidia:
            changes = {"nvenc_preset": self._preset.currentData(),
                       "nvenc_twopass": self._twopass.currentData(),
                       "nvenc_vbv_increase": str(self._vbv.value())}
        else:
            changes = {
                "vaapi_quality": self._vaapi_quality.currentData(),
                "vaapi_rc": self._vaapi_rc.currentData(),
                "vaapi_strict_rc_buffer":
                    "enabled" if self._vaapi_strict.isChecked() else "disabled"}
        return changes

    def _gamepad_pin(self) -> str | None:
        """The pad the profile pins, or None when sunshine should decide."""
        value = self._gamepad.currentData()
        return None if value in (None, "", "auto") else value

    def _persist_gamepad(self) -> None:
        """Save the pad pin, or drop the key when the select goes back to auto.

        Only an explicit pin is written: a `gamepad = auto` line saved by an
        unrelated quality change would sit next to the `gamepad_ds5` switch,
        and sunshine silently keeps one of the two.
        """
        sc = self._profile()
        if sc is None:
            return
        extra = dict(sc.sunshine_extra)
        pin = self._gamepad_pin()
        if pin is None:
            extra.pop("gamepad", None)
        else:
            extra["gamepad"] = pin
        self._patch({"sunshine_extra": extra})
        self._quality_hint.setText(tr("Saved. Applies at the next session start."))

    def _persist_quality(self) -> None:
        """Save the current dropdown selection to the profile immediately, so
        it survives restarts even without a live 'apply'."""
        sc = self._profile()
        if sc is None:
            return
        self._patch({"sunshine_extra": {**sc.sunshine_extra,
                                        **self._quality_changes()}})
        self._quality_hint.setText(tr("Saved. 'Apply live' applies it now."))

    # -- snapshot rendering ---------------------------------------------
    def on_snapshot(self, snap: monitor.Snapshot) -> None:
        self._running = snap.running
        if self.own_stop and self._pending is None:
            if not snap.running:
                self._own_stop_seen_stopped = True
            elif self._own_stop_seen_stopped or self._own_stop_continue:
                self.own_stop = self._own_stop_continue = False
        busy = self._pending is not None
        if busy:
            self._set_state("busy", tr("stopping …") if self._pending == "stop"
                            else tr("starting …"))
        elif snap.running:
            owner = f" | {snap.client_profile}" if snap.client_profile else ""
            self._set_state("running", tr("● running") + owner)
            self._detail.setText(self._last_error)
        elif self._last_error:
            self._set_state("error", tr("Error"))
            self._detail.setText(self._last_error)
        else:
            self._set_state("stopped", tr("○ stopped"))
            self._detail.setText("")

        self._start_btn.setEnabled(not busy and not snap.running)
        self._stop_btn.setEnabled(not busy and snap.running)
        self._pair_btn.setEnabled(not busy and snap.running)
        sc = self._profile()
        self._login_btn.setVisible(sc is not None and play.needs_login(sc))
        self._login_btn.setEnabled(not busy and not snap.running)
        self._continue_btn.setVisible(
            sc is not None and snap.running and snap.client_profile == sc.name
            and snap.login and snap.logged_in)
        self._continue_btn.setEnabled(not busy)

        self._game.set(snap.game.name if snap.game else
                       (tr("Big Picture / menu") if snap.running else None))
        self._update_resolution(snap.running)
        self._set_backend_combo(snap.backend if snap.running
                                else (sc.backend if sc else backends.DEFAULT))
        self._backend.setEnabled(not snap.running)
        self._backend.setToolTip(
            tr("Stop the session to switch the backend.") if snap.running
            else tr("Each backend pairs separately."))
        self._update_desktop_bar(snap)
        self._update_perf(snap)
        self._update_load(snap)
        self._update_thumbnail(snap.running)

    def _update_desktop_bar(self, snap: monitor.Snapshot) -> None:
        lines = [tr("Desktop Steam uses the same account: restart it "
                    "after the session.")] if snap.desktop_steam else []
        lines += [tr("{name} also runs on the desktop. Quit one side.",
                     name=name)
                  for name in snap.desktop_games]
        self._desktop_text.setText("\n".join(lines))
        self._desktop_bar.setVisible(bool(lines))

    def _update_resolution(self, running: bool) -> None:
        """With dynamic resolution the render size is only known once a client
        connects (the container drops it into the mounted HOME). sunshine locks
        the first client's mode until the session restarts; moonshine rebuilds
        compositor and gamescope per session, so it follows every reconnect."""
        sc = self._profile()
        if not running or sc is None:
            self._resolution.set(None)
            return
        if not sc.dynamic_resolution:
            self._resolution.set(None if sc.is_ask() else sc.resolution)
            return
        try:
            w, h, r = (sc.home_dir() / ".cache/podstage/client-mode") \
                .read_text().split()
        except (OSError, ValueError):
            self._resolution.set(tr("waiting for the first client …"))
            return
        if backends.get_or_default(sc.backend).res_locked:
            self._resolution.set(tr(
                "{w}x{h}@{r} | locked until the session restarts",
                w=w, h=h, r=r))
        else:
            self._resolution.set(tr(
                "{w}x{h}@{r} | follows the connected client", w=w, h=h, r=r))

    def _update_thumbnail(self, running: bool) -> None:
        """Show the preview frame of the selected sandbox (play.preview).
        The settings row is always visible; the image area exists while a
        session runs and shows a frame or a muted placeholder."""
        sc = self._profile()
        try:
            p = play.preview(sc.name, self._ctx.config) if sc and running else None
        except ActionError:
            p = None
        if p is None or p.reason == "stopped":
            self._thumb_pix = None
            self._thumb.set_source(None)
            self._thumb.setText("")
            self._thumb.hide()
            return
        self._thumb.show()
        if p.reason == "off":
            self._show_thumb_placeholder(tr("Preview is off"))
            return
        if p.reason == "getting_ready":
            self._show_thumb_placeholder(tr(
                "Steam is getting ready. The first start can take several minutes."))
            return
        if p.reason or p.path is None:
            self._show_thumb_placeholder(tr("waiting for preview …"))
            return
        if self._thumb_pix is not None and p.mtime == self._thumb_mtime:
            return  # unchanged since last poll: skip the reload + relayout
        pix = QPixmap()
        if pix.load(str(p.path)):
            self._thumb_pix = pix
            self._thumb_mtime = p.mtime
            self._thumb.set_source(pix)
        else:
            self._show_thumb_placeholder(tr("waiting for preview …"))

    def _show_thumb_placeholder(self, text: str) -> None:
        if self._thumb_pix is None and self._thumb.text() == text:
            return  # already showing this placeholder — avoid a per-poll relayout
        self._thumb_pix = None
        self._thumb.set_source(None)
        self._thumb.setText(text)

    def _set_state(self, state: str, text: str) -> None:
        self._state.setText(text)
        if self._state.property("state") != state:  # repolish only on change
            self._state.setProperty("state", state)
            theme.repolish(self._state)

    def _update_perf(self, snap: monitor.Snapshot) -> None:
        """Current FPS from the in-container probe. The row is hidden while
        the setting is off, so nobody stares at a permanent dash."""
        self._fps.setVisible(self._ctx.config.perf_metrics)
        perf = snap.perf if snap.running else None
        if perf is None:
            self._fps.set(None)
        elif perf.fps:
            self._fps.set(f"{perf.fps:.0f} fps")
        else:
            # gamescope reports a frametime only for a genuinely new present, so
            # a static Big Picture page yields nothing. That is a state, not a
            # missing reading, and a bare dash reads like a broken probe.
            self._fps.set(tr("no new frames"))

    def _update_load(self, snap: monitor.Snapshot) -> None:
        # Whole machine, both backends: the session's own cgroup was located
        # through labwc, which moonshine does not run (monitor.host_stats).
        h = snap.host
        if h and h.cpu_pct is not None:
            self._cpu.set(h.cpu_pct, f"{h.cpu_pct:.0f} %")
        else:
            self._cpu.set(None)
        total_mb = (h.mem_total_mb if h and h.mem_total_mb else _RAM_TOTAL_MB)
        if h and h.mem_used_mb and total_mb:
            self._ram.set(h.mem_used_mb * 100 / total_mb,
                          f"{h.mem_used_mb} / {total_mb} MB")
        else:
            self._ram.set(None)

        g = snap.gpu
        self._gpu.set(g.util_pct if g else None,
                      f"{g.util_pct} %" if g and g.util_pct is not None else "")
        if g and g.mem_used_mb and g.mem_total_mb:
            self._vram.set(g.mem_used_mb * 100 / g.mem_total_mb,
                           f"{g.mem_used_mb} / {g.mem_total_mb} MB")
        else:
            self._vram.set(None)
        if self._nvenc is not None:
            self._nvenc.set(tr("{n} session(s)", n=g.encoder_sessions)
                            if g and g.encoder_sessions is not None else None)

    # -- start / stop ----------------------------------------------------
    def busy(self) -> bool:
        """True from the start or stop click until its worker finished."""
        return self._pending is not None

    def _on_start(self) -> None:
        sc = self._profile()
        if sc is not None:
            self.start_sandbox(sc.name)

    def _on_login(self) -> None:
        sc = self._profile()
        if sc is None or self._pending is not None:
            return
        self._begin(tr("Starting login session …"))
        start_streamed_login(self, self._ctx, self._pool, sc.name,
                             self._on_action_done)

    def _on_continue(self) -> None:
        sc = self._profile()
        if sc is not None:
            self.continue_sandbox(sc.name)

    def _begin(self, detail: str, pending: str = "start") -> None:
        """The busy state from a start, login or continue click until its
        worker ends (:meth:`_on_action_done`)."""
        self._last_error = ""
        self._pending = pending
        for btn in (self._start_btn, self._login_btn, self._continue_btn, self._stop_btn):
            btn.setEnabled(False)
        self._set_state("busy", tr("starting …"))
        self._detail.setText(detail)

    def _select(self, name: str) -> bool:
        """Select ``name`` in the profile combo; False when it is unknown."""
        # The file as written now: a web or CLI edit within the last poll
        # interval would otherwise act on the config before it.
        self._ctx.reload_if_changed()
        index = self._client.findText(name)
        if index < 0:
            return False
        self._client.setCurrentIndex(index)
        return True

    def _refuse(self, text: str) -> None:
        self._last_error = text
        self.reveal()

    def start_sandbox(self, name: str) -> None:
        """Start ``name`` through the dialogs of the Start button."""
        self._run_start(name, play.start_check, play.start, "start")

    def continue_sandbox(self, name: str) -> None:
        """Replace ``name``'s streamed login with its regular session
        (:func:`play.finish_login`), answering its gates as a start's."""
        self._run_start(name, play.finish_login_check, play.finish_login, "continue")

    def _run_start(self, name: str, check: Callable[..., list],
                   action: Callable[..., dict], pending: str) -> None:
        """``check`` answered through the start dialogs, then ``action`` on a
        worker. ``pending`` "continue" stops the running session first: its
        stop must raise no "session ended" message (``own_stop``)."""
        if self._pending is not None or not self._select(name):
            return
        sc = self._profile()
        if sc is None:
            return
        cfg = self._ctx.config
        req = StartRequest(sc.name)
        # On the GUI thread: the dialogs need the answers. The probes are
        # pgrep, a /proc scan and two podman queries. A gate no dialog
        # answers (the seat rule first) ends the start before any dialog,
        # so nothing closes for a start that is refused anyway.
        while True:
            try:
                blockers = check(req, cfg)
            except ActionError as e:
                text = _CONTINUE_REFUSALS.get(e.code)
                self._refuse(text() if text else str(e))
                return
            if not blockers:
                break
            other = [b for b in blockers if b.code not in _ASKED]
            if other:
                self._refuse(codes.blocker_text(other[0].code, other[0].detail))
                return
            if not self._answer(blockers[0].code, sc, req):
                return

        self._begin(tr("Starting container (provisioning + podman) …"), pending)
        if pending == "continue":
            self.own_stop = self._own_stop_continue = True
            self._own_stop_seen_stopped = False
        start_action(self._pool, lambda: _ui_errors(lambda: action(req, cfg)),
                     f"Start {sc.name}", self._on_action_done)

    def _answer(self, code: str, sc: config.SessionConfig,
                req: StartRequest) -> bool:
        """Ask the dialog for one overridable gate and set the answer on
        ``req``. False when the user cancels."""
        self.reveal()
        if code == "sandbox_steam_open":
            answer = QMessageBox.question(
                self, tr("Close sandbox Steam?"),
                tr("The sandbox Steam is open on the desktop. Close it and "
                   "start the stream?"),
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
                QMessageBox.StandardButton.Yes)
            req.close_sandbox_steam = answer == QMessageBox.StandardButton.Yes
            return req.close_sandbox_steam
        if code == "resolution_needed":
            req.resolution = self._ask_resolution(sc.name)
            return req.resolution is not None
        if code == "desktop_steam_account":
            # Only with close_desktop_steam off: with it on, the start closes
            # desktop Steam itself and refuses when that fails.
            dlg = DesktopSteamDialog(self)
            dlg.exec()
            req.confirm_desktop_steam = dlg.choice == "close"
            req.leave_out_taken_over = dlg.choice == "force"
            return bool(dlg.choice)
        # host_lock: "Start anyway" and a clean "Check again" both accept.
        def rescan() -> list[games.LockHit]:
            return games.host_lock_hits(sc.games)
        req.force = bool(HostLockDialog(self, rescan(), rescan).exec())
        return req.force

    def _on_stop(self) -> None:
        sc = self._profile()
        if sc is not None:
            self.stop_sandbox(sc.name)

    def stop_sandbox(self, name: str, *, confirm: bool = False) -> None:
        """Stop ``name``; ``confirm`` asks first (the tray has no button to
        mis-click, the question guards a stream that ends)."""
        if self._pending is not None or not self._select(name):
            return
        sc = self._profile()
        if sc is None:
            return
        if confirm:
            self.reveal()
            answer = QMessageBox.question(
                self, tr("Stop session"),
                tr("Stop the session of '{name}'? The stream ends.", name=sc.name),
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
                QMessageBox.StandardButton.Cancel)
            if answer != QMessageBox.StandardButton.Yes:
                return
        cfg = self._ctx.config
        self._last_error = ""
        self._pending = "stop"
        self.own_stop = True
        self._own_stop_seen_stopped = self._own_stop_continue = False
        self._start_btn.setEnabled(False)
        self._stop_btn.setEnabled(False)
        self._set_state("busy", tr("stopping …"))
        self._detail.setText("")
        start_action(self._pool, lambda: _ui_errors(lambda: play.stop(sc.name, cfg)),
                     f"Stop {sc.name}", self._on_action_done)

    def _ask_resolution(self, name: str) -> str | None:
        presets = ["{}x{}@{}".format(*dims)
                   for dims in config.RESOLUTION_PRESETS.values()]
        value, ok = QInputDialog.getItem(
            self, tr("Resolution"),
            tr("'{name}' picks its resolution at startup.\nResolution for this "
               "session:", name=name),
            presets, 0, True)
        return value.strip() if ok and value.strip() else None

    def _on_action_done(self, ok: bool, msg: str) -> None:
        stopped = self._pending == "stop"
        self._pending = None
        if not ok:
            if stopped:
                self.own_stop = False
            self._refuse(msg)
            self.action_failed.emit(msg)
        # the next snapshot re-renders buttons + state

    # -- pairing ---------------------------------------------------------
    def pair_sandbox(self, name: str, device: str = "") -> None:
        """Pair a client with ``name`` through the PIN dialog; ``device``
        prefills the device name (the name a waiting pairing announced)."""
        if self._select(name):
            self.reveal()
            self._pair(device)

    def _on_pair(self) -> None:
        self._pair("")

    def _pair(self, device: str) -> None:
        sc = self._profile()
        if sc is None:
            return
        cfg = self._ctx.config
        moonshine = backends.get_or_default(sc.backend).name == backends.MOONSHINE.name
        dlg = PairDialog(self, sc.name, play.connect_info(sc.name, cfg)["name"])
        if device:
            dlg.name.setText(device)
        # moonshine records no client names, so asking for one would suggest
        # a label that is never stored anywhere.
        dlg.name.setEnabled(not moonshine)
        if not dlg.exec():
            return
        pin = dlg.pin.text().strip()
        name = dlg.name.text().strip() or sc.name
        sandbox = sc.name
        self._pair_btn.setEnabled(False)
        failed = tr("PIN submitted but no pairing completed. Restart the "
                    "pairing in Moonlight.")

        def _pair() -> str:
            if not play.pair(sandbox, pin, name=name, cfg=cfg):
                raise RuntimeError(failed)
            if moonshine:
                return tr("Paired. Moonlight can stream now.")
            return tr("Client '{name}' paired. Moonlight can stream now.", name=name)

        start_action(self._pool, _pair, "Pairing", self._on_pair_done)

    def _on_pair_done(self, ok: bool, msg: str) -> None:
        self._last_error = msg if ok else tr("Pairing failed: {msg}", msg=msg)
        self._pair_btn.setEnabled(True)

    # -- quality ---------------------------------------------------------
    def _on_apply_quality(self) -> None:
        sc = self._profile()
        if sc is None:
            return
        spec = backends.get_or_default(sc.backend)
        if not spec.live_config:
            self._quality_hint.setText(tr(
                "{backend} has no live settings.", backend=spec.label))
            return
        # The pad is absent from `changes`; play.apply_quality never pushes
        # it live either.
        changes = self._quality_changes()
        sandbox, cfg = sc.name, self._ctx.config
        if self._running:
            self._quality_hint.setText(tr("Applying live … (stream briefly interrupts)"))

        def _apply() -> str:
            out = play.apply_quality(sandbox, changes, cfg)
            if out["applied"]:
                return tr("Applied live. The stream is reconnecting.")
            if out["error"]:
                return tr("Saved. Live apply failed: {msg}", msg=out["error"])
            return tr("Saved. No session running.")

        start_action(self._pool, _apply, "Quality", self._on_quality_done)

    def _on_quality_done(self, ok: bool, msg: str) -> None:
        self._ctx.reload_if_changed()
        self._quality_hint.setText(msg if ok else tr("Not saved: {msg}", msg=msg))

    def _open_web_ui(self) -> None:
        sc = self._profile()
        port = (sc.sunshine_port_base if sc else 47989) + 1
        user, password = config.sunshine_web_credentials()
        WebUiDialog(self, f"https://localhost:{port}", user, password).exec()
