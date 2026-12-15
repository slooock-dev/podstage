"""The hold button: a destructive action (Stop) runs only after a hold of
``ms`` without a break, with the fill growing over the button.

It never takes the focus, so it is never the default focus and A on a
focused button cannot reach it. Its sources: a press on it (touch, mouse)
and the layer's ``hold`` hook, fed by Y on the pad or the keyboard. A
release, a hide or a disable resets the fill.
"""

import time

from PyQt6.QtCore import QRectF, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import QColor, QPainter
from PyQt6.QtWidgets import QPushButton

from ...ui import tokens as t

HOLD_MS = 1000
_FRAME_MS = 16


class HoldButton(QPushButton):
    held = pyqtSignal()

    def __init__(self, text: str, ms: int = HOLD_MS) -> None:
        super().__init__(text)
        self.ms = ms
        self.setFocusPolicy(Qt.FocusPolicy.NoFocus)
        self._started: float | None = None
        self._timer = QTimer(self)
        self._timer.setInterval(_FRAME_MS)
        self._timer.timeout.connect(self._step)

    @property
    def holding(self) -> bool:
        return self._started is not None

    def begin(self) -> None:
        if self._started is not None or not (self.isVisible() and self.isEnabled()):
            return
        self._started = time.monotonic()
        self._timer.start()
        self.update()

    def reset(self) -> None:
        self._started = None
        self._timer.stop()
        self.update()

    def progress(self) -> float:
        if self._started is None:
            return 0.0
        return min(1.0, (time.monotonic() - self._started) * 1000 / self.ms)

    def _step(self) -> None:
        if not (self.isVisible() and self.isEnabled()):
            self.reset()
            return
        if self.progress() >= 1.0:
            self.reset()
            self.held.emit()
            return
        self.update()

    # A click alone does nothing: only the timer ends a hold.
    def mousePressEvent(self, e) -> None:
        if e is not None and e.button() == Qt.MouseButton.LeftButton:
            self.setDown(True)
            self.begin()

    def mouseReleaseEvent(self, e) -> None:
        self.setDown(False)
        self.reset()

    def hideEvent(self, e) -> None:
        self.reset()
        super().hideEvent(e)

    def changeEvent(self, e) -> None:
        super().changeEvent(e)
        if not self.isEnabled():
            self.reset()

    def paintEvent(self, e) -> None:
        super().paintEvent(e)
        done = self.progress()
        if done <= 0:
            return
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        fill = QColor(t.ERR)
        fill.setAlpha(150)
        p.setBrush(fill)
        p.setPen(Qt.PenStyle.NoPen)
        p.drawRoundedRect(QRectF(0, 0, self.width() * done, self.height()), t.RADIUS[1], t.RADIUS[1])
        p.end()
