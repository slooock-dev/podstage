"""Setup page — doctor checks with one-click fixes.

Every root-gated fix runs through pkexec (graphical polkit password dialog) —
no copy/paste sudo. After each action the checks re-run automatically. The
goal: complete first-time setup by clicking top to bottom, then never see a
password again — the runtime container is rootless, so the udev rules install
here is the only root interaction podstage ever needs.

Doctor check names and details are shown verbatim: they are English technical
diagnostics shared with the CLI and are intentionally not translated.
"""

import time

from PyQt6.QtCore import Qt, QTimer, QUrl
from PyQt6.QtGui import QDesktopServices
from PyQt6.QtWidgets import (
    QCheckBox,
    QDialog,
    QDialogButtonBox,
    QFileDialog,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QProgressBar,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ... import __version__, config
from ...core import (
    backends,
    desktop,
    doctor,
    elevate,
    locks,
    runtime,
    teardown,
    update,
)
from ...core.actions import ActionError, setup
from ...web import auth, service
from ..i18n import tr
from ..widgets import ComboBox, ElideLabel, SpinBox, card
from ..workers import start_action

_GLYPH = {doctor.Status.OK: ("●", "ok"),
          doctor.Status.WARN: ("▲", "warn"),
          doctor.Status.FAIL: ("✖", "fail"),
          doctor.Status.INFO: ("○", "info")}

# Labels/tooltips for config.EXPERIMENTAL_FEATURES — one entry per key, the
# card build fails loudly on a missing one (gui-smoke catches it).
_EXPERIMENTAL_LABELS = {
    "hdr": lambda: tr("HDR stream"),
    "gamepad_ds5": lambda: tr("DualSense pad (gyro)"),
    "gamepad_reconnect": lambda: tr("Gamepad reconnect"),
}
# Optional visible line under a checkbox, for what the tooltip should not be
# the only place for. Unlike the two dicts above, a missing key is fine: no
# entry means the feature needs no qualifier beyond its label.
_EXPERIMENTAL_HINTS = {
    "gamepad_ds5": lambda: tr("sunshine only. For PlayStation controllers."),
    "gamepad_reconnect": lambda: tr("sunshine only."),
}
_EXPERIMENTAL_DETAILS = {
    "hdr": lambda: tr(
        "Enables HDR in the compositor. Whether the stream carries it is "
        "unverified."),
    "gamepad_ds5": lambda: tr(
        "Emulates a DualSense instead of the Xbox pad: gyro, matching glyphs. "
        "Needs /dev/uhid. Steam Deck: turn Steam Input off in moonlight."),
    "gamepad_reconnect": lambda: tr(
        "Lets the reconnect button fake an unplug/replug of the streamed pads. "
        "No effect on DualSense or moonshine pads."),
}


def _build_image(backend: str = backends.DEFAULT, emit=None) -> str:
    # In-process, not through the generic shell fix runner: `podstage` is not
    # on the GUI interpreter's PATH, and that runner's 10-minute cap is
    # shorter than a from-scratch moonshine build.
    setup.build_image(backend, emit)
    return tr("Image built.")


def _prune_stale_images() -> str:
    """In-process, see _build_image."""
    try:
        pruned = setup.prune_images()
    except ActionError as e:
        if e.code == "session_running":
            raise RuntimeError(tr("Stop the running session first.")) from None
        raise
    if not pruned["count"]:
        return tr("No superseded images.")
    return tr("Removed {n} superseded image(s), {gb} GB.",
              n=pruned["count"], gb=f"{pruned['freed'] / 1e9:.1f}")


def _group_label(group: str) -> str:
    if group == doctor.GROUP_HOST:
        return tr("Host")
    if group == doctor.GROUP_STREAMING:
        return tr("Streaming")
    if group == doctor.GROUP_WEB:
        return tr("Web service")
    return tr("{name} backend", name=backends.get_or_default(group).label)


def _install_udev_rules(check: str) -> str:
    """The fix of ``check`` is the udev rule install: staged, then one
    pkexec run."""
    setup.run_fix(check, root_runner=elevate.run_root)
    return tr("udev rules installed. Input isolation and device access "
              "are set up.")


def _move_home_root(new_root: str) -> str:
    old = config.SESSIONS_HOME_ROOT.resolve()
    try:
        new = setup.move_home_root(new_root)
    except ActionError as e:
        if e.code == "session_running":
            raise RuntimeError(tr("Stop the running session before moving sandboxes.")) from None
        raise
    if new == str(old):
        return tr("Sandbox location unchanged.")
    return tr("Sandboxes moved to {path}.", path=new)


def _pkexec(shell: str) -> tuple[int, str]:
    """``elevate.run_root``, refused without pkexec. The uninstall runs its
    root steps first through this, so a missing pkexec aborts it before
    anything is deleted."""
    if not elevate.available():
        return 127, tr("pkexec is missing. Finish with the CLI: podstage uninstall")
    return elevate.run_root(shell)


def _uninstall(delete_sandboxes: bool, include_shared: bool) -> str:
    out = setup.uninstall(delete_sandboxes, include_shared, root_runner=_pkexec)
    done = "; ".join(f"{r['label']}: {r['outcome']}" for r in out["results"])
    if out["leftovers"]:
        return tr("Removed ({done}). Still present: {names}", done=done,
                  names=", ".join(out["leftovers"]))
    return tr("podstage removed, no residues found. ({done})", done=done)


def _gamepad_reconnect() -> str:
    # Blocks for the ~3 s hold; runs on the worker pool like every action.
    runtime.gamepad_reconnect()
    return tr("Gamepads disconnected and reconnected.")


def _run_fix(check: str) -> str:
    # A ufw fix that ran is recorded by the action: ufw's rule file is
    # root-only, so the check cannot verify it afterwards.
    res = setup.run_fix(check, root_runner=elevate.run_root)
    # A mixed user/root pipeline is only shown, never run.
    if res.get("needs_root"):
        raise RuntimeError(tr("Run as root on the host:") + " " + "; ".join(res["commands"]))
    return tr("Done.")


def _enable_web_service() -> str:
    """In-process, see _build_image."""
    service.enable()
    return tr("Web service enabled.")


class WebDevicesDialog(QDialog):
    """A one-time code for a new device, and the devices signed in."""

    def __init__(self, parent, invite: dict, urls: list[str]) -> None:
        super().__init__(parent)
        self.setWindowTitle(tr("Add device"))
        self.setMinimumWidth(440)
        lay = QVBoxLayout(self)
        lay.setSpacing(8)
        code = QLabel(invite["code"])
        code.setProperty("mono", True)
        code.setStyleSheet("font-size: 28px; letter-spacing: 4px;")
        code.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        lay.addWidget(code)
        until = time.strftime("%H:%M", time.localtime(invite["expires"]))
        hint = QLabel(tr("Open this address on the new device. The code is "
                         "valid until {time} and works once.", time=until))
        hint.setProperty("muted", True)
        hint.setWordWrap(True)
        lay.addWidget(hint)
        for url in urls:
            field = QLineEdit(f"{url}/i/{invite['code']}")
            field.setReadOnly(True)
            field.setCursorPosition(0)
            lay.addWidget(field)
        title = QLabel(tr("Signed-in devices"))
        title.setProperty("groupTitle", True)
        title.setContentsMargins(0, 8, 0, 0)
        lay.addWidget(title)
        self._list = QVBoxLayout()
        self._list.setSpacing(4)
        lay.addLayout(self._list)
        self._note = QLabel("")
        self._note.setProperty("muted", True)
        self._note.setWordWrap(True)
        lay.addWidget(self._note)
        buttons = QDialogButtonBox()
        buttons.addButton(tr("Close"), QDialogButtonBox.ButtonRole.RejectRole)
        buttons.rejected.connect(self.reject)
        lay.addWidget(buttons)
        self._fill()

    def _fill(self) -> None:
        while self._list.count():
            item = self._list.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        try:
            devices = auth.devices()
        except auth.AuthError as e:
            self._note.setText(str(e))
            return
        if not devices:
            empty = QLabel(tr("No devices signed in."))
            empty.setProperty("muted", True)
            self._list.addWidget(empty)
        for d in devices:
            row = QWidget()
            h = QHBoxLayout(row)
            h.setContentsMargins(0, 0, 0, 0)
            name = QLabel(d["name"])
            name.setTextFormat(Qt.TextFormat.PlainText)  # typed on the device
            since = QLabel(time.strftime("%Y-%m-%d", time.localtime(d["created"])))
            since.setProperty("muted", True)
            revoke = QPushButton(tr("Revoke"))
            revoke.clicked.connect(lambda _=False, dev=d: self._revoke(dev))
            h.addWidget(name, 1)
            h.addWidget(since)
            h.addWidget(revoke)
            self._list.addWidget(row)

    def _revoke(self, device: dict) -> None:
        try:
            auth.revoke(device["id"])
        except (locks.LockBusy, auth.AuthError) as e:
            self._note.setText(str(e))
        self._fill()


class SetupPage(QWidget):
    def __init__(self, ctx) -> None:
        super().__init__()
        self._ctx = ctx
        self._pool: list = []
        self._busy = False
        self._results: list[doctor.CheckResult] = []
        self._update_info: update.UpdateInfo | None = None
        self._build()
        # Re-check when a profile changes, so editing a sandbox on the other
        # page (a different backend, a different port) is reflected here
        # instead of showing a stale verdict until the next Re-check.
        self._config_signature = doctor.config_signature(ctx.config)
        ctx.config_changed.connect(self._on_config_changed)
        self.run_checks()
        self.refresh_web_card()

    # -- layout ----------------------------------------------------------
    def _build(self) -> None:
        # The page grew past one window height — scroll instead of letting
        # the layout crush the check rows to zero.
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

        frame, lay = card(tr("Preflight checks"))
        header = QHBoxLayout()
        self._recheck_btn = QPushButton(tr("Re-check"))
        self._recheck_btn.clicked.connect(self.run_checks)
        self._headline = QLabel(tr("checking …"))
        self._headline.setProperty("secondary", True)
        header.addWidget(self._headline, 1)
        header.addWidget(self._recheck_btn)
        lay.addLayout(header)

        self._checks_host = QWidget()
        self._checks_box = QVBoxLayout(self._checks_host)
        self._checks_box.setContentsMargins(0, 0, 0, 0)
        self._checks_box.setSpacing(6)
        lay.addWidget(self._checks_host)

        self._action_status = QLabel("")
        self._action_status.setProperty("muted", True)
        self._action_status.setWordWrap(True)
        lay.addWidget(self._action_status)

        # Shown only while an action reports progress (the image build). The
        # elapsed clock ticks independently of the bar: a single step can run
        # for minutes and the window would otherwise look hung.
        #
        # Two widgets, not one string: the step text is a whole RUN command
        # and would otherwise wrap and push the clock out of sight. The text
        # elides into whatever width is left, the clock keeps its own.
        self._progress_row = QWidget()
        prow = QHBoxLayout(self._progress_row)
        prow.setContentsMargins(0, 0, 0, 0)
        self._progress_text = ElideLabel("")
        self._progress_text.setProperty("muted", True)
        self._progress_time = QLabel("")
        self._progress_time.setProperty("muted", True)
        self._progress_time.setAlignment(Qt.AlignmentFlag.AlignRight
                                         | Qt.AlignmentFlag.AlignVCenter)
        prow.addWidget(self._progress_text, 1)
        prow.addWidget(self._progress_time, 0)
        self._progress_row.hide()
        lay.addWidget(self._progress_row)

        self._progress = QProgressBar()
        self._progress.setRange(0, 100)
        self._progress.setTextVisible(True)
        self._progress.hide()
        lay.addWidget(self._progress)
        self._build_step = None
        self._build_started = 0.0
        self._tick = QTimer(self)
        self._tick.setInterval(1000)
        self._tick.timeout.connect(self._on_tick)
        root.addWidget(frame)

        hframe, hlay = card(tr("Sandbox location"))
        hexpl = QLabel(tr(
            "Where the sandboxes are stored. Changing this moves the existing "
            "sandboxes."))
        hexpl.setProperty("muted", True)
        hexpl.setWordWrap(True)
        hlay.addWidget(hexpl)
        hrow = QHBoxLayout()
        self._homeroot_label = ElideLabel(str(config.SESSIONS_HOME_ROOT))
        self._homeroot_label.setProperty("mono", True)
        self._homeroot_btn = QPushButton(tr("Change …"))
        self._homeroot_btn.clicked.connect(self._on_change_home_root)
        hrow.addWidget(self._homeroot_label, 1)
        hrow.addWidget(self._homeroot_btn)
        hlay.addLayout(hrow)
        root.addWidget(hframe)

        aframe, alay = card(tr("Desktop integration"))
        self._autostart = QCheckBox(tr("Start the server GUI at login (autostart)"))
        self._autostart.setChecked(desktop.autostart_is_enabled())
        self._autostart.toggled.connect(self._on_autostart_toggled)
        self._menu = QCheckBox(tr("Show in the distribution's application menu"))
        self._menu.setChecked(desktop.menu_is_installed())
        self._menu.toggled.connect(self._on_menu_toggled)
        alay.addWidget(self._autostart)
        alay.addWidget(self._menu)
        root.addWidget(aframe)

        root.addWidget(self._build_web_card())

        sframe, slay = card(tr("Streaming"))
        self._close_steam = QCheckBox(tr("Close the desktop Steam when a session starts"))
        self._close_steam.setChecked(self._ctx.config.close_desktop_steam)
        self._close_steam.toggled.connect(self._on_close_steam_toggled)
        cshint = QLabel(tr("Off: disable the desktop Steam's \"Guide Button "
                           "Focuses Steam\", or Guide presses open its Big Picture."))
        cshint.setProperty("muted", True)
        cshint.setWordWrap(True)
        slay.addWidget(self._close_steam)
        slay.addWidget(cshint)
        self._keep_preview = QCheckBox(
            tr("Keep the last preview frame during static scenes"))
        self._keep_preview.setToolTip(tr(
            "Off hides the preview 45 s after the last new frame."))
        self._keep_preview.setChecked(self._ctx.config.preview_keep_last)
        self._keep_preview.toggled.connect(self._on_keep_preview_toggled)
        slay.addWidget(self._keep_preview)
        self._mouse_kb = QCheckBox(tr("Mouse && keyboard input"))
        self._mouse_kb.setToolTip(tr(
            "Streams the client's mouse and keyboard into the session."))
        self._mouse_kb.setChecked(self._ctx.config.mouse_keyboard)
        self._mouse_kb.toggled.connect(self._on_mouse_kb_toggled)
        mkhint = QLabel(tr("Recommended off for controller-only clients. "
                           "Applies at the next session start."))
        mkhint.setProperty("muted", True)
        mkhint.setWordWrap(True)
        # sunshine-only: gates the virtual mouse/keyboard sunshine creates.
        # moonshine has no equivalent; the switch silently does nothing there.
        mkbackend = QLabel(tr("sunshine only."))
        mkbackend.setProperty("muted", True)
        mkbackend.setWordWrap(True)
        slay.addWidget(self._mouse_kb)
        slay.addWidget(mkhint)
        slay.addWidget(mkbackend)
        self._perf = QCheckBox(tr("Performance metrics (FPS)"))
        self._perf.setToolTip(tr(
            "Shows the running game's FPS on the Session page. Needs a gamescope "
            "with the perf query (3.16+)."))
        self._perf.setChecked(self._ctx.config.perf_metrics)
        self._perf.toggled.connect(self._on_perf_toggled)
        slay.addWidget(self._perf)
        self._guide_hold = QCheckBox(tr("Hold Select to press Guide"))
        self._guide_hold.setToolTip(tr(
            "Hold Select/Back to send Guide, which opens the Steam menu. For "
            "clients that cannot send it themselves. A Steam Deck's local "
            "Steam consumes the button."))
        self._guide_hold.setChecked(self._ctx.config.guide_hold_ms > 0)
        self._guide_hold.toggled.connect(self._on_guide_hold_toggled)
        # 0 in config means off; the spinbox never shows 0 so re-enabling
        # restores the last hold time instead of an invalid value.
        self._guide_hold_ms = SpinBox()
        self._guide_hold_ms.setRange(200, 10000)
        self._guide_hold_ms.setSingleStep(100)
        self._guide_hold_ms.setSuffix(" ms")
        self._guide_hold_ms.setValue(self._ctx.config.guide_hold_ms or 2000)
        self._guide_hold_ms.setEnabled(self._guide_hold.isChecked())
        self._guide_hold_ms.valueChanged.connect(self._on_guide_hold_ms_changed)
        ghrow = QHBoxLayout()
        ghrow.addWidget(self._guide_hold)
        ghrow.addWidget(self._guide_hold_ms)
        ghrow.addStretch(1)
        ghhint = QLabel(tr("Applies at the next session start."))
        ghhint.setProperty("muted", True)
        ghhint.setWordWrap(True)
        slay.addLayout(ghrow)
        slay.addWidget(ghhint)
        root.addWidget(sframe)

        eframe, elay = card(tr("Experimental features"))
        eexpl = QLabel(tr(
            "Applied at the next session start. Container-side features need a "
            "current runtime image."))
        eexpl.setProperty("muted", True)
        eexpl.setWordWrap(True)
        elay.addWidget(eexpl)
        for key in config.EXPERIMENTAL_FEATURES:
            box = QCheckBox(_EXPERIMENTAL_LABELS[key]())
            box.setToolTip(_EXPERIMENTAL_DETAILS[key]())
            box.setChecked(self._ctx.config.experimental.get(key, False))
            box.toggled.connect(
                lambda on, k=key: self._on_experimental_toggled(k, on))
            elay.addWidget(box)
            if key in _EXPERIMENTAL_HINTS:
                hint = QLabel(_EXPERIMENTAL_HINTS[key]())
                hint.setProperty("muted", True)
                hint.setWordWrap(True)
                hint.setContentsMargins(22, 0, 0, 6)  # under the box label
                elay.addWidget(hint)
            if key == "gamepad_reconnect":
                # The feature's action sits under its switch and follows it
                # live. The label next to the button carries the result; the
                # shared action status is scrolled out of view here.
                self._pad_reconnect_btn = QPushButton(tr("Reconnect gamepad"))
                self._pad_reconnect_btn.setToolTip(tr(
                    "Briefly disconnects and reconnects the streamed pads."))
                self._pad_reconnect_btn.clicked.connect(self._on_pad_reconnect)
                self._pad_reconnect_btn.setEnabled(self._pad_feature_on())
                self._pad_status = QLabel("")
                self._pad_status.setProperty("muted", True)
                self._pad_status.setWordWrap(True)
                prrow = QHBoxLayout()
                prrow.setContentsMargins(22, 0, 0, 6)  # under the box label
                prrow.addWidget(self._pad_reconnect_btn)
                prrow.addWidget(self._pad_status, 1)
                elay.addLayout(prrow)
        root.addWidget(eframe)

        lframe, llay = card(tr("Language"))
        lrow = QHBoxLayout()
        self._lang = ComboBox()
        for label, code in ((tr("Automatic (system)"), "auto"),
                            ("English", "en"), ("Deutsch", "de")):
            self._lang.addItem(label, code)
        idx = self._lang.findData(self._ctx.config.language)
        self._lang.setCurrentIndex(max(idx, 0))
        self._lang.currentIndexChanged.connect(self._on_language_changed)
        lhint = QLabel(tr("Applies after restarting the GUI."))
        lhint.setProperty("muted", True)
        lrow.addWidget(self._lang)
        lrow.addWidget(lhint, 1)
        llay.addLayout(lrow)
        root.addWidget(lframe)

        upframe, uplay = card(tr("Updates"))
        upexpl = QLabel(tr(
            "Checks the GitHub releases for a newer version."))
        upexpl.setProperty("muted", True)
        upexpl.setWordWrap(True)
        uplay.addWidget(upexpl)
        uprow = QHBoxLayout()
        self._update_status = QLabel(tr("Installed: {current}", current=__version__))
        self._update_status.setProperty("muted", True)
        self._update_status.setWordWrap(True)
        self._update_btn = QPushButton(tr("Check for updates"))
        self._update_btn.clicked.connect(self._on_check_updates)
        self._release_btn = QPushButton(tr("Open release page"))
        self._release_btn.setVisible(False)
        self._release_btn.clicked.connect(self._on_open_release)
        uprow.addWidget(self._update_status, 1)
        uprow.addWidget(self._release_btn)
        uprow.addWidget(self._update_btn)
        uplay.addLayout(uprow)
        root.addWidget(upframe)

        uframe, ulay = card(tr("Remove podstage"))
        uexpl = QLabel(tr("Removes the udev rules, firewall ports, runtime "
                          "image, data and configuration."))
        uexpl.setProperty("muted", True)
        uexpl.setWordWrap(True)
        ulay.addWidget(uexpl)
        self._rm_sandboxes = QCheckBox(tr("Also delete sandboxes (Steam logins, saves)"))
        self._rm_sandboxes.setChecked(True)
        self._rm_shared = QCheckBox(tr("Also remove shared pieces (mDNS service, NVIDIA CDI spec)"))
        ulay.addWidget(self._rm_sandboxes)
        ulay.addWidget(self._rm_shared)
        urow = QHBoxLayout()
        self._uninstall_btn = QPushButton(tr("Uninstall …"))
        self._uninstall_btn.clicked.connect(self._on_uninstall_clicked)
        urow.addStretch(1)
        urow.addWidget(self._uninstall_btn)
        ulay.addLayout(urow)
        root.addWidget(uframe)

        if not elevate.available():
            warn = QLabel(tr("pkexec is missing: no graphical privilege "
                             "elevation. Run fixes via sudo (podstage setup)."))
            warn.setProperty("status", "warn")
            warn.setWordWrap(True)
            root.addWidget(warn)
        root.addStretch(1)

    def _build_web_card(self) -> QFrame:
        wframe, wlay = card(tr("Web service"))
        wframe.setObjectName("webServiceCard")
        wexpl = QLabel(tr("Devices on your network control podstage in the "
                          "browser after signing in with a one-time code."))
        wexpl.setProperty("muted", True)
        wexpl.setWordWrap(True)
        wlay.addWidget(wexpl)
        self._web_switch = QCheckBox(tr("Run the web service"))
        self._web_switch.setChecked(self._ctx.config.web.enabled is True)
        self._web_switch.toggled.connect(self._on_web_toggled)
        wlay.addWidget(self._web_switch)
        self._web_state = QLabel(tr("checking …"))
        self._web_state.setProperty("muted", True)
        self._web_state.setWordWrap(True)
        wlay.addWidget(self._web_state)
        wrow = QHBoxLayout()
        self._web_url = QLabel("")
        self._web_url.setProperty("mono", True)
        self._web_url.setTextInteractionFlags(
            Qt.TextInteractionFlag.TextSelectableByMouse)
        self._web_add = QPushButton(tr("Add device"))
        self._web_add.setEnabled(self._ctx.config.web.enabled is True)
        self._web_add.clicked.connect(self._on_add_device)
        wrow.addWidget(self._web_url, 1)
        wrow.addWidget(self._web_add)
        wlay.addLayout(wrow)
        self._web_status: dict | None = None
        return wframe

    # -- web service -----------------------------------------------------
    def refresh_web_card(self) -> None:
        """Re-read the unit state on a worker: systemctl and ip are
        subprocesses."""
        def _status() -> str:
            self._web_status = service.status()
            return "status"

        start_action(self._pool, _status, "Web status", self._on_web_status)

    def _on_web_status(self, ok: bool, msg: str) -> None:
        st = self._web_status
        if not ok or st is None:
            self._web_state.setText(tr("Web service: {e}", e=msg))
            return
        enabled = st["enabled"]
        self._reset_check(self._web_switch, enabled is True)
        self._web_add.setEnabled(enabled is True)
        if enabled is None:
            text = tr("Not decided.")
        elif not enabled:
            text = tr("Off.")
        elif st["active"]:
            text = tr("Running.")
        else:
            text = tr("On, but not running. The web checks above say why.")
        self._web_state.setText(text)
        self._web_url.setText(st["url"] or "")

    def _on_web_toggled(self, enabled: bool) -> None:
        self._web_switch.setEnabled(False)
        self._web_state.setText(tr("{label} running …", label=tr("Web service")))

        def _apply() -> str:
            if enabled:
                service.enable()
                return tr("Web service enabled.")
            service.disable()
            return tr("Web service disabled.")

        def _done(ok: bool, msg: str) -> None:
            self._web_switch.setEnabled(True)
            self._ctx.reload_if_changed()
            self.refresh_web_card()
            if not ok:
                QMessageBox.warning(self, tr("Web service"),
                                    tr("Web service: {e}", e=msg))

        start_action(self._pool, _apply, "Web service", _done)

    def _on_add_device(self) -> None:
        try:
            invite = auth.create_invite()
        except (locks.LockBusy, OSError) as e:
            QMessageBox.warning(self, tr("Add device"), str(e))
            return
        WebDevicesDialog(self, invite, service.base_urls(self._ctx.config.web)).exec()

    # -- checks ----------------------------------------------------------
    def _on_config_changed(self) -> None:
        """Re-check only when a config change can change a result, see
        doctor.config_signature."""
        signature = doctor.config_signature(self._ctx.config)
        if signature == self._config_signature:
            return
        self._config_signature = signature
        self.run_checks()
        self.refresh_web_card()

    def run_checks(self) -> None:
        if self._busy:
            return
        self._headline.setText(tr("checking …"))
        self._recheck_btn.setEnabled(False)

        def _collect() -> str:
            self._results = doctor.run_all()
            return "checked"

        start_action(self._pool, _collect, "Checks", self._on_checked)

    def _on_checked(self, ok: bool, msg: str) -> None:
        self._recheck_btn.setEnabled(True)
        if not ok:
            self._headline.setText(tr("Check failed: {msg}", msg=msg))
            return
        self._render_results()

    def _render_results(self) -> None:
        while self._checks_box.count():
            item = self._checks_box.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        fails = sum(r.status is doctor.Status.FAIL for r in self._results)
        warns = sum(r.status is doctor.Status.WARN for r in self._results)
        if fails:
            self._headline.setText(tr(
                "{fails} blocker(s), {warns} warning(s). Fix top to bottom.",
                fails=fails, warns=warns))
        elif warns:
            self._headline.setText(tr("Ready, {warns} warning(s).", warns=warns))
        else:
            self._headline.setText(tr("All set ✓"))
        # Grouped display, but still one flat list: the headline above counts
        # across every group.
        for group, rows in doctor.by_group(self._results):
            self._checks_box.addWidget(self._group_heading(_group_label(group)))
            for r in rows:
                self._checks_box.addWidget(self._check_row(r))

        self._homeroot_label.setText(str(config.SESSIONS_HOME_ROOT))

    def _group_heading(self, text: str) -> QWidget:
        label = QLabel(text)
        label.setProperty("groupTitle", True)
        label.setContentsMargins(0, 6, 0, 0)
        return label

    def _check_row(self, r: doctor.CheckResult) -> QWidget:
        row = QWidget()
        h = QHBoxLayout(row)
        # Indented under its group heading so the grouping reads as structure.
        h.setContentsMargins(10, 0, 0, 0)
        h.setSpacing(8)
        glyph_text, status = _GLYPH[r.status]
        glyph = QLabel(glyph_text)
        glyph.setProperty("status", status)
        glyph.setFixedWidth(14)
        name = QLabel(r.name)
        name.setFixedWidth(120)
        detail = ElideLabel(r.detail)
        detail.setProperty("muted", True)
        h.addWidget(glyph)
        h.addWidget(name)
        h.addWidget(detail, 1)
        button = self._fix_button(r)
        if button is not None:
            h.addWidget(button)
        return row

    def _fix_button(self, r: doctor.CheckResult) -> QPushButton | None:
        if r.status is doctor.Status.OK:
            return None
        if r.name in ("image", "moonshine image"):
            # Shown even at INFO: building an unused backend's image is preparation, not repair.
            backend = (backends.MOONSHINE.name if r.name.startswith("moonshine")
                       else backends.SUNSHINE.name)
            btn = QPushButton(tr("Build image"))
            btn.clicked.connect(
                lambda: self._start("Image-Build",
                                    lambda emit: _build_image(backend, emit),
                                    progress=True))
        elif r.name == "stale images":
            # In-process, like the build: the generic runner shells out to
            # `podstage`, which the GUI's interpreter cannot resolve.
            btn = QPushButton(tr("Clean up"))
            btn.clicked.connect(
                lambda: self._start("Images", _prune_stale_images))
        elif r.status is doctor.Status.INFO:
            return None  # a path this install does not take, nothing to press
        elif r.fix == doctor.WEB_ENABLE_FIX:
            # In-process: the fix names the CLI, see _build_image.
            btn = QPushButton(tr("Fix"))
            btn.clicked.connect(lambda: self._start("Web service", _enable_web_service))
        elif r.name == "udev rules" or r.fix == doctor.UDEV_FIX:
            # The generated per-user OWNER rule must be staged first — the
            # generic fix runner can't do that, so this button wraps
            # stage + pkexec install in one action. Other rows whose fix is
            # the rule install (uhid, moonshine cuse) get the same button:
            # their UDEV_FIX text is a CLI hint the GUI cannot run.
            btn = QPushButton(tr("Install (pkexec)"))
            check = r.name
            btn.clicked.connect(lambda: self._start("udev", lambda: _install_udev_rules(check)))
        elif r.fix:
            _, needs_root = elevate.fix_shell(r.fix)
            btn = QPushButton(tr("Fix (pkexec)") if needs_root else tr("Fix"))
            check = r.name
            btn.clicked.connect(lambda: self._start(check, lambda: _run_fix(check)))
        else:
            return None
        # The pkexec-availability gate keys off the literal "pkexec" tag, which
        # every translation of these labels keeps verbatim (it is a command).
        if "pkexec" in btn.text() and not elevate.available():
            btn.setEnabled(False)
        btn.setEnabled(btn.isEnabled() and not self._busy)
        return btn

    def _on_language_changed(self, _index: int) -> None:
        self._ctx.config.language = self._lang.currentData()
        self._ctx.save()
        self._action_status.setText(tr("Language saved. Restart the GUI to apply."))

    def _on_close_steam_toggled(self, enabled: bool) -> None:
        self._ctx.config.close_desktop_steam = enabled
        self._ctx.save()

    def _on_keep_preview_toggled(self, enabled: bool) -> None:
        self._ctx.config.preview_keep_last = enabled
        self._ctx.save()

    def _on_mouse_kb_toggled(self, enabled: bool) -> None:
        self._ctx.config.mouse_keyboard = enabled
        self._ctx.save()

    def _on_perf_toggled(self, enabled: bool) -> None:
        self._ctx.config.perf_metrics = enabled
        self._ctx.save()

    def _on_guide_hold_toggled(self, enabled: bool) -> None:
        self._guide_hold_ms.setEnabled(enabled)
        self._ctx.config.guide_hold_ms = (
            self._guide_hold_ms.value() if enabled else 0)
        self._ctx.save()

    def _on_guide_hold_ms_changed(self, value: int) -> None:
        # Only while enabled: the disabled spinbox keeps its value as the
        # restore point, config stays 0.
        if self._guide_hold.isChecked():
            self._ctx.config.guide_hold_ms = value
            self._ctx.save()

    def _on_experimental_toggled(self, key: str, enabled: bool) -> None:
        self._ctx.config.experimental[key] = enabled
        self._ctx.save()
        if key == "gamepad_reconnect":
            self._pad_reconnect_btn.setEnabled(enabled)
        self._action_status.setText(
            tr("Experimental features apply from the next session start."))

    def _pad_feature_on(self) -> bool:
        return bool(self._ctx.config.experimental.get("gamepad_reconnect"))

    def _on_pad_reconnect(self) -> None:
        self._pad_reconnect_btn.setEnabled(False)
        self._pad_status.setText(tr("reconnecting …"))

        def _done(ok: bool, msg: str) -> None:
            self._pad_reconnect_btn.setEnabled(self._pad_feature_on())
            self._pad_status.setText(msg)

        start_action(self._pool, _gamepad_reconnect, "Gamepad", _done)

    def _on_change_home_root(self) -> None:
        chosen = QFileDialog.getExistingDirectory(
            self, tr("Choose a folder for the sandbox homes"),
            str(config.SESSIONS_HOME_ROOT))
        if chosen:
            self._start("Sandbox", lambda: _move_home_root(chosen))

    def _on_uninstall_clicked(self) -> None:
        present = [a for a in teardown.inventory() if a.present]
        if not present:
            self._action_status.setText(tr("Nothing to remove."))
            return
        lines = "\n".join(
            f"• {a.label}" + (f": {a.detail}" if a.detail else "")
            + ("  " + tr("(shared, kept)")
               if a.shared and not self._rm_shared.isChecked() else "")
            for a in present)
        answer = QMessageBox.question(
            self, tr("Remove podstage?"),
            tr("This removes:") + f"\n\n{lines}",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
            QMessageBox.StandardButton.Cancel)
        if answer != QMessageBox.StandardButton.Yes:
            return
        delete_sandboxes = self._rm_sandboxes.isChecked()
        include_shared = self._rm_shared.isChecked()
        self._start("Uninstall",
                    lambda: _uninstall(delete_sandboxes, include_shared))

    def _on_autostart_toggled(self, enabled: bool) -> None:
        try:
            desktop.autostart_enable() if enabled else desktop.autostart_disable()
            self._action_status.setText(
                tr("Autostart enabled. The GUI starts at the next login.")
                if enabled else tr("Autostart disabled."))
        except (OSError, RuntimeError) as e:
            self._action_status.setText(tr("Autostart: {e}", e=e))
            self._reset_check(self._autostart, desktop.autostart_is_enabled())

    def _on_menu_toggled(self, enabled: bool) -> None:
        try:
            desktop.menu_install() if enabled else desktop.menu_remove()
            self._action_status.setText(
                tr("Added to the application menu.") if enabled
                else tr("Removed from the application menu."))
        except (OSError, RuntimeError) as e:
            self._action_status.setText(tr("Application menu: {e}", e=e))
            self._reset_check(self._menu, desktop.menu_is_installed())

    @staticmethod
    def _reset_check(box: QCheckBox, state: bool) -> None:
        box.blockSignals(True)
        box.setChecked(state)
        box.blockSignals(False)

    # -- update check ----------------------------------------------------
    def _on_check_updates(self) -> None:
        self._update_btn.setEnabled(False)
        self._release_btn.setVisible(False)
        self._update_status.setText(tr("checking …"))

        def _check() -> str:
            info = update.check_latest()
            self._update_info = info  # read back on the UI thread in _done
            if not info.is_newer:
                return tr("podstage {current} is up to date.", current=info.current)
            msg = tr("Version {latest} is available (installed: {current}).",
                     latest=info.latest, current=info.current)
            if info.mentions_image_rebuild:
                msg += " " + tr("The release notes mention an image rebuild.")
            return msg

        start_action(self._pool, _check, "Update check", self._on_update_checked)

    def _on_update_checked(self, ok: bool, msg: str) -> None:
        self._update_btn.setEnabled(True)
        self._update_status.setText(
            msg if ok else tr("Update check failed: {msg}", msg=msg))
        info = self._update_info
        self._release_btn.setVisible(ok and info is not None and info.is_newer)

    def _on_open_release(self) -> None:
        info = self._update_info
        QDesktopServices.openUrl(QUrl(info.url if info else update.RELEASES_URL))

    # -- actions ---------------------------------------------------------
    def _start(self, label: str, fn, progress: bool = False) -> None:
        if self._busy:
            return
        self._busy = True
        self._action_status.setText(tr("{label} running …", label=label))
        self._render_results()  # grey out buttons
        if progress:
            self._build_step = None
            self._build_started = time.monotonic()
            self._progress.setValue(0)
            self._progress_text.set_full_text("")
            self._progress_time.setText("0:00")
            self._progress_row.show()
            self._progress.show()
            self._tick.start()

        def _done(ok: bool, msg: str) -> None:
            self._busy = False
            self._tick.stop()
            self._progress.hide()
            self._progress_row.hide()
            self._build_step = None
            self._action_status.setText(msg if ok else f"{label}: {msg}")
            self.run_checks()

        start_action(self._pool, fn, label, _done,
                     on_progress=self._on_build_progress if progress else None)

    def _on_build_progress(self, step) -> None:
        """``step``: a build step as setup.build_image hands it on (a dict)."""
        self._build_step = step
        self._progress.setValue(int(step["fraction"] * 100))
        self._render_progress()

    def _on_tick(self) -> None:
        self._render_progress()

    def _render_progress(self) -> None:
        """Text beside the bar. Called from the step callback AND the timer,
        so the elapsed clock keeps moving through a long single step."""
        step = self._build_step
        if step is None:
            return
        secs = int(time.monotonic() - self._build_started)
        self._progress_text.set_full_text(tr(
            "Building {image} | step {n}/{total} | {what}",
            image=step["image"], n=step["index"], total=step["total"], what=step["text"]))
        self._progress_time.setText(f"{secs // 60}:{secs % 60:02d}")
