"""Devices page: the devices signed in to the web service and the pending
access requests, as on the web's Manage -> Devices.

The window hands in the pending requests (``MainWindow.check_requests``,
on every write in ``auth.WEB_DIR``); the device list is read again then
and on show. Allow, Deny and Revoke write through ``ui.access`` and
``web.auth``; Add device is the Setup page's dialog. No client download:
on the web it links the client to the browser's own device, and the
desktop is none.

Device names are typed on the devices: plain text only.
"""

from collections.abc import Callable

from PyQt6.QtCore import Qt
from PyQt6.QtWidgets import (
    QFrame,
    QHBoxLayout,
    QLabel,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ...core import locks
from ...web import auth
from .. import access
from ..i18n import tr
from ..theme import repolish


def _label(text: str, prop: str = "", wrap: bool = True) -> QLabel:
    label = QLabel(text)
    label.setTextFormat(Qt.TextFormat.PlainText)
    label.setWordWrap(wrap)
    if prop:
        label.setProperty(prop, True)
    return label


class DevicesPage(QWidget):
    def __init__(self, ctx) -> None:
        super().__init__()
        self._ctx = ctx
        # Set by MainWindow: the Setup page's code dialog, and the jump there.
        self.add_device: Callable[[], None] = lambda: None
        self.open_setup: Callable[[], None] = lambda: None
        self._requests: list[dict] = []
        # The status line shows a store read error, which the next good
        # read clears; an answer's or a revoke's line stays.
        self._store_error = False
        self._devices: list[dict] = []
        self._shown_sig: object = None
        self.request_rows: dict[str, QWidget] = {}
        self.device_rows: dict[str, QWidget] = {}
        self._build()
        ctx.config_changed.connect(self.refresh)

    def _build(self) -> None:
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

        header = QHBoxLayout()
        title = QLabel(tr("Devices"))
        title.setObjectName("pageTitle")
        self.add = QPushButton(tr("Add device"))
        self.add.setProperty("primary", True)
        self.add.clicked.connect(lambda: self.add_device())
        header.addWidget(title, 1)
        header.addWidget(self.add)
        root.addLayout(header)

        web = QHBoxLayout()
        self.web_line = _label("", "muted")
        self.open_setup_button = QPushButton(tr("Open Setup"))
        self.open_setup_button.clicked.connect(lambda: self.open_setup())
        web.addWidget(self.web_line, 1)
        web.addWidget(self.open_setup_button)
        root.addLayout(web)

        self.status = _label("", "muted")
        self.status.hide()
        root.addWidget(self.status)
        self.requests_line = _label("", "muted")
        root.addWidget(self.requests_line)
        self._requests_box = QVBoxLayout()
        self._requests_box.setSpacing(8)
        root.addLayout(self._requests_box)
        self._empty = _label(tr("No devices signed in."), "muted")
        root.addWidget(self._empty)
        self._devices_box = QVBoxLayout()
        self._devices_box.setSpacing(8)
        root.addLayout(self._devices_box)
        root.addStretch(1)
        self._render_notes()

    # -- data ------------------------------------------------------------
    def show_requests(self, pending: list[dict]) -> None:
        """The pending requests (empty while switched off); the device list
        is read again with them, a revoke or a pickup writes the same dir."""
        self._requests = list(pending)
        self.refresh()

    def refresh(self) -> None:
        self._devices, error = access.listing()
        if error:
            self._say(error, error=True)
        elif self._store_error:
            self._say("")
        self._store_error = bool(error)
        self._render_notes()
        self._render_rows()

    def showEvent(self, event) -> None:
        super().showEvent(event)
        self.refresh()

    # -- render ----------------------------------------------------------
    def _render_notes(self) -> None:
        web = self._ctx.config.web
        note = access.web_note(web.enabled)
        self.web_line.setText(note)
        self.web_line.setVisible(bool(note))
        self.open_setup_button.setVisible(bool(note))
        self.add.setEnabled(not note)
        off = access.requests_note(web.access_requests is True)
        self.requests_line.setText(off)
        self.requests_line.setVisible(bool(off))

    def _render_rows(self) -> None:
        """Rebuilt only when a list changed, so a refresh keeps the focus."""
        sig = (repr(self._requests), repr(self._devices))
        if sig == self._shown_sig:
            return
        self._shown_sig = sig
        for box in (self._requests_box, self._devices_box):
            while box.count():
                item = box.takeAt(0)
                widget = item.widget() if item is not None else None
                if widget is not None:
                    widget.deleteLater()
        self.request_rows = {}
        for r in self._requests:
            row = self._request_row(r)
            self.request_rows[str(r.get("id"))] = row
            self._requests_box.addWidget(row)
        self.device_rows = {}
        for d in self._devices:
            row = self._device_row(d)
            self.device_rows[str(d.get("id"))] = row
            self._devices_box.addWidget(row)
        self._empty.setVisible(not self._devices)

    def _request_row(self, r: dict) -> QWidget:
        frame = QFrame()
        frame.setProperty("card", True)
        lay = QVBoxLayout(frame)
        lay.setContentsMargins(16, 12, 16, 12)
        lay.setSpacing(6)
        name = str(r.get("name", ""))
        lay.addWidget(_label(name, wrap=False))
        lay.addWidget(_label(tr("'{name}' at {address} asks for access. Allowed, it controls "
                                "podstage like any signed-in device.",
                                name=name, address=r.get("address", ""))))
        check = _label(tr("Allow only if the device shows {check}.", check=r.get("check", "")))
        check.setStyleSheet("font-size: 18px;")
        lay.addWidget(check)
        # Not direct children of the card: its "> QWidget" rule would clear
        # the primary button's background.
        holder = QWidget()
        buttons = QHBoxLayout(holder)
        buttons.setContentsMargins(0, 0, 0, 0)
        allow = QPushButton(tr("Allow"))
        allow.setProperty("primary", True)
        allow.clicked.connect(lambda _=False, req=r: self._answer(req, True))
        deny = QPushButton(tr("Deny"))
        deny.clicked.connect(lambda _=False, req=r: self._answer(req, False))
        buttons.addWidget(allow)
        buttons.addWidget(deny)
        buttons.addStretch(1)
        lay.addWidget(holder)
        return frame

    def _device_row(self, d: dict) -> QWidget:
        frame = QFrame()
        frame.setProperty("card", True)
        h = QHBoxLayout(frame)
        h.setContentsMargins(16, 12, 16, 12)
        text = QVBoxLayout()
        text.setSpacing(2)
        text.addWidget(_label(str(d.get("name", "")), wrap=False))
        text.addWidget(_label(access.signed_in_text(int(d.get("created") or 0)), "muted"))
        h.addLayout(text, 1)
        revoke = QPushButton(tr("Revoke"))
        revoke.setProperty("danger", True)
        revoke.clicked.connect(lambda _=False, dev=d: self._revoke(dev))
        h.addWidget(revoke, 0, Qt.AlignmentFlag.AlignVCenter)
        return frame

    # -- actions ---------------------------------------------------------
    def _say(self, text: str, error: bool = False) -> None:
        self._store_error = False
        self.status.setText(text)
        self.status.setVisible(bool(text))
        self.status.setProperty("status", "fail" if error else None)
        self.status.setProperty("muted", not error)
        repolish(self.status)

    def _answer(self, req: dict, allow: bool) -> None:
        name = str(req.get("name", ""))
        try:
            outcome = access.answer(str(req.get("id", "")), allow)
        except (locks.LockBusy, OSError, auth.AuthError) as e:
            self._say(str(e), error=True)
            return
        self._say(access.outcome_text(outcome, name), error=outcome in ("off", "gone"))
        self._requests = [r for r in self._requests if r.get("id") != req.get("id")]
        self.refresh()

    def confirm(self, title: str, text: str) -> bool:
        """Revoke or Cancel; Cancel is the default."""
        box = QMessageBox(QMessageBox.Icon.Question, title, text, parent=self)
        yes = box.addButton(tr("Revoke"), QMessageBox.ButtonRole.DestructiveRole)
        no = box.addButton(tr("Cancel"), QMessageBox.ButtonRole.RejectRole)
        box.setDefaultButton(no)
        box.setEscapeButton(no)
        box.exec()
        return box.clickedButton() is yes

    def _revoke(self, d: dict) -> None:
        name = str(d.get("name", ""))
        if not self.confirm(*access.revoke_question(name)):
            return
        try:
            found = auth.revoke(str(d.get("id", "")))
        except (locks.LockBusy, OSError, auth.AuthError) as e:
            self._say(str(e), error=True)
            return
        self._say(tr("'{name}' revoked.", name=name) if found
                  else tr("The device was revoked elsewhere."), error=not found)
        self.refresh()
