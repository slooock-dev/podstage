"""Qt screens of the Deck client, and what they share: the look, the layer
base class, spatial focus moves and the hop from worker threads back to
the GUI thread.

Sofa density at 1280x800 (gamescope shows the window full screen): text
from 24 px, targets from 64 px. Widgets react to keys only; the pad reaches
them as key events (``app.py``), touch as mouse clicks, so every action is
a clickable widget. PyQt6 lives here and below only.
"""

import contextlib
import sys
import threading
import time
from collections.abc import Callable

from PyQt6.QtCore import QObject, QPoint, QRect, Qt, pyqtSignal
from PyQt6.QtWidgets import (
    QAbstractScrollArea,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QScrollArea,
    QWidget,
)

from ...ui import tokens as t

TEXT_PX = t.SOFA_TEXT_PX
TARGET_PX = t.SOFA_TARGET_PX
# Outer size of a sandbox tile; the style subtracts padding (16) and border (3).
# The height holds a name on two lines above the three info lines.
TILE_W, TILE_H = 280, 224

STYLE = f"""
QWidget {{ color: {t.FG}; font-size: {TEXT_PX}px; }}
#root {{ background: {t.BG}; }}
QLabel[role="title"] {{ font-size: 36px; font-weight: 600; }}
QLabel[role="muted"] {{ color: {t.SECONDARY}; }}
QLabel[role="mono"] {{ font-family: {t.MONO}; color: {t.SECONDARY}; }}
QLabel[role="pin"] {{ font-family: {t.MONO}; font-size: 56px; font-weight: 600; }}
QLabel[role="version"] {{ color: {t.MUTED}; font-size: 15px; }}
QLabel[role="error"] {{ color: {t.ERR}; }}
QLabel[role="ok"] {{ color: {t.OK}; }}
QLabel[role="warn"] {{ color: {t.WARN}; }}
QLabel[role="glyph"] {{ background: {t.BORDER}; color: {t.FG}; border-radius: 18px;
    min-width: 36px; max-height: 36px; padding: 0 6px; font-weight: 600; }}
QLabel[role="preview"] {{ background: {t.SUNKEN}; border: 1px solid {t.BORDER};
    border-radius: {t.RADIUS[1]}px; color: {t.MUTED}; }}
QPushButton {{ background: {t.SURFACE}; border: 3px solid {t.BORDER};
    border-radius: {t.RADIUS[1]}px; min-height: {TARGET_PX - 6}px; padding: 0 28px; }}
QPushButton:focus {{ border-color: {t.ACCENT}; background: {t.BORDER}; }}
QPushButton:pressed {{ background: {t.BORDER}; }}
QPushButton:disabled {{ color: {t.FAINT}; border-color: {t.SURFACE}; }}
QPushButton[main="true"] {{ background: {t.ACCENT}; border-color: {t.ACCENT};
    font-weight: 600; min-width: 320px; }}
QPushButton[main="true"]:focus {{ border-color: {t.FG}; }}
QPushButton#tile {{ padding: 16px; min-width: {TILE_W - 38}px; max-width: {TILE_W - 38}px;
    min-height: {TILE_H - 38}px; max-height: {TILE_H - 38}px; }}
QPushButton#key {{ padding: 0; min-width: 76px; font-family: {t.MONO}; }}
#box {{ background: {t.SURFACE}; border: 1px solid {t.BORDER};
    border-radius: {t.RADIUS[1]}px; }}
#scrim {{ background: rgba(0, 0, 0, 160); }}
QScrollArea, QScrollArea > QWidget > QWidget {{ background: transparent; border: none; }}
"""


def label(text: str = "", role: str = "", wrap: bool = False) -> QLabel:
    w = QLabel(text)
    if role:
        w.setProperty("role", role)
    w.setWordWrap(wrap)
    w.setTextFormat(Qt.TextFormat.PlainText)       # host names never render as markup
    return w


def set_role(w: QLabel, role: str) -> None:
    w.setProperty("role", role)
    style = w.style()
    if style is not None:
        style.unpolish(w)
        style.polish(w)


def button(text: str, on_click: Callable[[], None] | None = None, main: bool = False) -> QPushButton:
    b = QPushButton(text)
    b.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
    if main:
        b.setProperty("main", True)
    if on_click is not None:
        b.clicked.connect(lambda: on_click() if settled(b) else None)
    return b


# A press closer than this to a deliberate button's appearance is the rest
# of the gesture that made it appear (a second A, a double tap) and does
# not count.
SETTLE_S = 0.6


def deliberate(b: QPushButton, on: bool = True) -> None:
    """Make ``b`` an answer that closes a Steam or forces a start: its click
    counts only from a press at least :data:`SETTLE_S` after this call (the
    moment it appeared), and the window drops key repeats on it. Without
    this the press that opened a question answers it, silently."""
    b.setProperty("deliberate", on)
    b.setProperty("armed_at", time.monotonic())


def settled(b: QPushButton) -> bool:
    """True when a click of ``b`` counts (see :func:`deliberate`)."""
    if not b.property("deliberate"):
        return True
    return time.monotonic() - float(b.property("armed_at") or 0.0) >= SETTLE_S


def log_detail(line: str) -> None:
    """A failure's technical detail (paths, raw errors) for the journal; the
    screen shows a short translated sentence. A closed stderr is no error."""
    with contextlib.suppress(OSError, ValueError):
        print(line, file=sys.stderr, flush=True)


def legend(items: list[tuple[str, str]]) -> QWidget:
    """The footer: what each pad button does here."""
    row = QWidget()
    lay = QHBoxLayout(row)
    lay.setContentsMargins(0, 0, 0, 0)
    lay.setSpacing(12)
    for i, (glyph, text) in enumerate(items):
        if i:
            lay.addSpacing(24)
        g = label(glyph, "glyph")
        g.setAlignment(Qt.AlignmentFlag.AlignCenter)
        lay.addWidget(g)
        lay.addWidget(label(text, "muted"))
    lay.addStretch(1)
    return row


class Layer(QWidget):
    """A screen or an overlay: what the window's keys act on. Subclasses
    override the hooks they use."""

    def back(self) -> None:
        """B / Escape."""

    def menu(self) -> None:
        """Start / Menu."""

    def hold(self, down: bool) -> bool:
        """Y pressed or released; True when a hold button took it."""
        return False

    def default_focus(self) -> QWidget | None:
        found = focusables(self)
        return found[0] if found else None


def focusables(root: QWidget) -> list[QWidget]:
    return [w for w in root.findChildren(QWidget)
            if w.isVisible() and w.isEnabled()
            and w.focusPolicy() & Qt.FocusPolicy.TabFocus == Qt.FocusPolicy.TabFocus]


def _rect(w: QWidget, root: QWidget) -> QRect:
    return QRect(w.mapTo(root, QPoint(0, 0)), w.size())


_STEP = {Qt.Key.Key_Left: (-1, 0), Qt.Key.Key_Right: (1, 0),
         Qt.Key.Key_Up: (0, -1), Qt.Key.Key_Down: (0, 1)}


def move_focus(root: QWidget, current: QWidget | None, key: Qt.Key) -> QWidget | None:
    """The focusable widget of ``root`` nearest to ``current`` in the
    arrow's direction; None when there is none that way. Candidates lie
    past ``current``'s centre on the arrow's axis; distance across the
    axis weighs three times, so Down picks the widget below over one far to
    the side."""
    cands = focusables(root)
    if current is None or current not in cands:
        return cands[0] if cands else None
    dx, dy = _STEP[key]
    here = _rect(current, root).center()
    best, best_score = None, 0
    for w in cands:
        if w is current:
            continue
        there = _rect(w, root).center()
        along = (there.x() - here.x()) * dx + (there.y() - here.y()) * dy
        if along <= 0:
            continue
        across = abs(there.y() - here.y()) if dx else abs(there.x() - here.x())
        score = along + 3 * across
        if best is None or score < best_score:
            best, best_score = w, score
    return best


def reveal(w: QWidget) -> None:
    """Scroll every scroll area holding ``w`` so that it shows."""
    parent = w.parentWidget()
    while parent is not None:
        if isinstance(parent, QScrollArea):
            parent.ensureWidgetVisible(w, 24, 24)
        elif isinstance(parent, QAbstractScrollArea):
            break
        parent = parent.parentWidget()


class Bridge(QObject):
    """Runs callables on the GUI thread: a worker emits ``call`` with a
    closure, the queued connection runs it there. Qt widgets must never be
    touched from another thread."""

    call = pyqtSignal(object)

    def __init__(self) -> None:
        super().__init__()
        # PyQt6 6.11's stubs omit connect()'s type argument; the runtime takes it.
        self.call.connect(self._run,
                          Qt.ConnectionType.QueuedConnection)  # pyright: ignore[reportCallIssue]

    @staticmethod
    def _run(fn: Callable[[], None]) -> None:
        fn()


Done = Callable[[object, BaseException | None], None]


def in_thread(bridge: Bridge) -> Callable[[Callable[[], object], Done], None]:
    """``background(fn, done)``: ``fn`` on a daemon thread, then
    ``done(result, error)`` on the GUI thread. Blocking host calls go
    through it; the window never waits on the network."""
    def background(fn: Callable[[], object], done: Done) -> None:
        def work() -> None:
            try:
                result, error = fn(), None
            except Exception as exc:  # noqa: BLE001 - handed to done, shown there
                result, error = None, exc
            bridge.call.emit(lambda: done(result, error))
        threading.Thread(target=work, daemon=True).start()
    return background


def at_once(fn: Callable[[], object], done: Done) -> None:
    """A ``background`` that runs on the calling thread (offscreen smoke)."""
    try:
        result, error = fn(), None
    except Exception as exc:  # noqa: BLE001 - handed to done, shown there
        result, error = None, exc
    done(result, error)
