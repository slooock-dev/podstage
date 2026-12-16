"""Overlays: a layer over the current screen that takes every key until it
closes. Host unreachable, update, a question, a choice and the menu.

The window opens and closes them (``MainWindow.open_overlay``); an overlay
closes itself through ``dismiss``, which the window sets. The window calls
``cancel`` on every overlay it closes: a question that closes unanswered
(the window left for the host step, say) answers no, or the flow worker
blocked on it would wait forever.
"""

from collections.abc import Callable

from PyQt6.QtCore import Qt, QTimer
from PyQt6.QtWidgets import QBoxLayout, QHBoxLayout, QPushButton, QVBoxLayout, QWidget

from ...ui.i18n import tr
from .. import flow
from . import Layer, button, deliberate, label

# Seconds before each automatic retry; the last one repeats.
RETRY_S = (2, 4, 8, 8)


class Overlay(Layer):
    def __init__(self, title: str, text: str = "") -> None:
        super().__init__()
        self.dismiss: Callable[[], None] = lambda: None
        self.before: QWidget | None = None       # focus to return to on close
        self.setObjectName("scrim")
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        outer = QVBoxLayout(self)
        outer.setAlignment(Qt.AlignmentFlag.AlignCenter)
        box = QWidget()
        box.setObjectName("box")
        box.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        box.setFixedWidth(880)
        outer.addWidget(box, 0, Qt.AlignmentFlag.AlignCenter)
        self.body = QVBoxLayout(box)
        self.body.setContentsMargins(40, 32, 40, 32)
        self.body.setSpacing(20)
        self.title = label(title, "title", wrap=True)
        self.text = label(text, "", wrap=True)
        self.text.setVisible(bool(text))
        self.body.addWidget(self.title)
        self.body.addWidget(self.text)
        self.extra = QVBoxLayout()
        self.extra.setSpacing(12)
        self.body.addLayout(self.extra)
        self.buttons = QHBoxLayout()
        self.buttons.setSpacing(16)
        self.body.addLayout(self.buttons)

    def cancel(self) -> None:
        """Closed by the window; an unanswered overlay gives its no-answer."""

    def set_text(self, text: str) -> None:
        self.text.setText(text)
        self.text.setVisible(bool(text))

    def add_button(self, text: str, on_click: Callable[[], None], main: bool = False):
        b = button(text, on_click, main)
        self.buttons.addWidget(b)
        return b

    def default_focus(self) -> QWidget | None:
        found = [b for b in self.findChildren(QPushButton) if b.property("main") and b.isEnabled()]
        return found[0] if found else super().default_focus()


class Unreachable(Overlay):
    """The host does not answer. Retries after 2, 4, 8, 8 … s; "Try now"
    retries at once, "Other host" leaves for the host step."""

    def __init__(self, host: str, on_retry: Callable[[], None],
                 on_other_host: Callable[[], None]) -> None:
        super().__init__(tr("Host unreachable"))
        self.host = host
        self._on_retry = on_retry
        self._trying = False
        self._attempt = 0
        self._left = 0
        self._tick = QTimer(self)
        self._tick.setInterval(1000)
        self._tick.timeout.connect(self._count)
        self.try_now = self.add_button(tr("Try now"), self.retry, main=True)
        self.add_button(tr("Other host"), on_other_host)
        self.failed()

    def failed(self) -> None:
        """The last try got no answer: count down to the next."""
        self._left = RETRY_S[min(self._attempt, len(RETRY_S) - 1)]
        self._attempt += 1
        self._trying = False
        self._show()
        self._tick.start()

    def retry(self) -> None:
        # "Try now" stays enabled while a try runs: a disabled focused button
        # hands the focus to "Other host", and the next A would leave the host.
        if self._trying:
            return
        self._trying = True
        self._tick.stop()
        self.set_text(tr("Trying …"))
        self._on_retry()

    def _count(self) -> None:
        self._left -= 1
        if self._left <= 0:
            self.retry()
        else:
            self._show()

    def _show(self) -> None:
        self.set_text(tr("{host}, next try in {s} s", host=self.host, s=self._left))

    def hideEvent(self, e) -> None:
        self._tick.stop()
        super().hideEvent(e)


class UpdatePrompt(Overlay):
    """The host runs another version. ``required`` (another API level):
    no "Later", the client cannot work with this host as it is."""

    def __init__(self, host_version: str, own_version: str, required: bool,
                 on_update: Callable[[], None], on_later: Callable[[], None]) -> None:
        super().__init__(tr("Update"), tr("Host has {host}, this client {own}.",
                                          host=host_version, own=own_version))
        self.required = required
        self._on_update, self._on_later = on_update, on_later
        self._working = False
        self.note = label("", "", wrap=True)
        self.note.hide()
        self.extra.addWidget(self.note)
        self.update_now = self.add_button(tr("Update now"), self._update, main=True)
        self.later = None
        if not required:
            self.later = self.add_button(tr("Later"), self._later)

    # The buttons stay enabled while the update runs and ignore presses: a
    # disabled focused button would hand the focus to a widget under the scrim.
    def _update(self) -> None:
        if not self._working:
            self._on_update()

    def _later(self) -> None:
        if not self._working:
            self._on_later()

    def working(self, text: str) -> None:
        self.note.setProperty("role", "muted")
        self.note.setText(text)
        self.note.show()
        self._working = True

    def failed(self, text: str) -> None:
        """The update did not install; the button stays for another try."""
        self.note.setProperty("role", "error")
        self.note.setText(text)
        self.note.show()
        self._working = False

    def back(self) -> None:
        if self.later is not None:
            self._later()


class Question(Overlay):
    """Yes or no; B answers no. Every yes closes a Steam or forces a start,
    so it is :func:`deliberate` and the focus starts on no. ``always`` adds
    a third answer, passed on as that text."""

    def __init__(self, title: str, text: str, yes: str, no: str,
                 on_answer: Callable[[bool | str], None], always: str = "") -> None:
        super().__init__(title, text)
        self._on_answer = on_answer
        self._answered = False
        if always:
            # Three answers side by side do not fit 1280 px with every font;
            # stacked, each button gets the full width.
            self.buttons.setDirection(QBoxLayout.Direction.TopToBottom)
        deliberate(self.add_button(yes, lambda: self._answer(True), main=True))
        if always:
            deliberate(self.add_button(always, lambda: self._answer(flow.ALWAYS)))
        self.no_button = self.add_button(no, lambda: self._answer(False))

    def default_focus(self) -> QWidget | None:
        return self.no_button

    def _answer(self, value: bool | str) -> None:
        if self._answered:
            return
        self._answered = True              # before dismiss: it calls cancel
        self.dismiss()
        self._on_answer(value)

    def cancel(self) -> None:
        if not self._answered:
            self._answered = True
            self._on_answer(False)

    def back(self) -> None:
        self._answer(False)


class Choice(Overlay):
    """One of ``options``; B picks none."""

    def __init__(self, title: str, options: list[tuple[str, str]],
                 on_pick: Callable[[str | None], None]) -> None:
        super().__init__(title)
        self._on_pick = on_pick
        self._answered = False
        for value, text in options:
            b = button(text, lambda v=value: self._pick(v))
            self.extra.addWidget(b)
        self.add_button(tr("Cancel"), lambda: self._pick(None))

    def _pick(self, value: str | None) -> None:
        if self._answered:
            return
        self._answered = True              # before dismiss: it calls cancel
        self.dismiss()
        self._on_pick(value)

    def cancel(self) -> None:
        if not self._answered:
            self._answered = True
            self._on_pick(None)

    def back(self) -> None:
        self._pick(None)


class Menu(Overlay):
    """Start: host, device name, version; update (when ``update_version``
    names one), other host, sign out, quit."""

    def __init__(self, lines: list[str], on_other_host: Callable[[], None],
                 on_sign_out: Callable[[], None], on_quit: Callable[[], None],
                 update_version: str = "", on_update: Callable[[], None] | None = None) -> None:
        super().__init__(tr("Menu"))
        self._on_update = on_update
        for line in lines:
            self.extra.addWidget(label(line, "muted", wrap=True))
        self.extra.addSpacing(8)
        # One column: four buttons in a row do not fit the box in German.
        self.close_button = button(tr("Close"), self.dismiss_now, main=True)
        self.extra.addWidget(self.close_button)
        self.update_button = None
        if update_version and on_update is not None:
            self.update_button = button(tr("Update to {version}", version=update_version),
                                        self._update)
            self.extra.addWidget(self.update_button)
        for text, fn in ((tr("Other host"), on_other_host), (tr("Sign out"), on_sign_out),
                         (tr("Quit"), on_quit)):
            self.extra.addWidget(button(text, fn))

    def dismiss_now(self) -> None:
        self.dismiss()

    def _update(self) -> None:
        self.dismiss()
        if self._on_update is not None:
            self._on_update()

    def back(self) -> None:
        self.dismiss()

    def menu(self) -> None:
        self.dismiss()
