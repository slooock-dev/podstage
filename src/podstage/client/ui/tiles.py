"""The sandbox tiles, the start screen of the client, and the text entry:
a character picker driven by arrows and A, used for the name of "New
sandbox" and the assistant's address, code and device name."""

import re
from collections.abc import Callable

from PyQt6.QtCore import Qt
from PyQt6.QtGui import QFont, QFontMetrics, QKeySequence
from PyQt6.QtWidgets import (
    QApplication,
    QGridLayout,
    QHBoxLayout,
    QMenu,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ...ui.i18n import tr
from ..setup import clean_paste
from . import TEXT_PX, TILE_H, TILE_W, Layer, button, label, legend, set_role
from .session import resolution_label, tile_status

COLUMNS = 4

# config.validate_client_name: the name becomes a unit instance and a directory.
NAME_RE = re.compile(r"[a-z0-9][a-z0-9_-]*")
NAME_MAX = 32
KEY_ROWS = ("abcdefghijklm", "nopqrstuvwxyz", "0123456789-_")

TILE_MARGIN = 20
NAME_W = TILE_W - 2 * TILE_MARGIN
# (font px, lines) tried in turn for a tile's name: smaller first, then two
# lines. The last step (0) takes as many lines as the name needs.
_NAME_FITS = ((36, 1), (32, 1), (28, 1), (28, 2), (TEXT_PX, 2), (TEXT_PX, 0))


def _wrap(name: str, fm: QFontMetrics, width: int, at_separator: bool) -> list[str]:
    lines, rest = [], name
    while rest and fm.horizontalAdvance(rest) > width:
        fits = 1
        while fits < len(rest) and fm.horizontalAdvance(rest[:fits + 1]) <= width:
            fits += 1
        cut = max((i + 1 for i, c in enumerate(rest[:fits]) if c in "-_"), default=0)
        if not at_separator or cut < fits // 2:
            cut = fits
        lines.append(rest[:cut])
        rest = rest[cut:]
    if rest:
        lines.append(rest)
    return lines


def wrap_name(name: str, fm: QFontMetrics, width: int) -> list[str]:
    """``name`` in lines of at most ``width`` px: broken after a '-' or '_'
    in the second half of what fits, unless that takes more lines than
    breaking where the width ends."""
    hard = _wrap(name, fm, width, False)
    soft = _wrap(name, fm, width, True)
    return soft if len(soft) <= len(hard) else hard


def fit_name(name: str, font: QFont, width: int = NAME_W) -> tuple[int, str]:
    """``(px, text)``: the first step of :data:`_NAME_FITS` at which
    ``name`` fits ``width`` in its line count, the text with its line
    breaks; breaks after '-' or '_' are tried at every step before breaks
    inside a word. Names are never cut: a tile is the only place that shows
    them whole."""
    font = QFont(font)
    font.setWeight(QFont.Weight.DemiBold)
    for at_separator in (True, False):
        for px, most in _NAME_FITS[:-1]:
            font.setPixelSize(px)
            lines = _wrap(name, QFontMetrics(font), width, at_separator)
            if len(lines) <= most:
                return px, "\n".join(lines)
    font.setPixelSize(TEXT_PX)
    return TEXT_PX, "\n".join(wrap_name(name, QFontMetrics(font), width))


class Tile(QPushButton):
    def __init__(self, name: str) -> None:
        super().__init__()
        self.name = name
        self.setObjectName("tile")
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        lay = QVBoxLayout(self)
        lay.setContentsMargins(TILE_MARGIN, 16, TILE_MARGIN, 16)
        lay.setSpacing(4)
        px, text = fit_name(name, self.font())
        self.title = label(text, "title")
        # Own style: the window's sheet sets the title size for every label.
        self.title.setStyleSheet(f"font-size: {px}px;")
        extra = text.count("\n") - 1
        if extra > 0:
            # Past two lines (a long name without '-' or '_') the tile grows:
            # its height is fixed by the window's sheet.
            font = QFont(self.font())
            font.setPixelSize(px)
            inner = TILE_H - 38 + extra * QFontMetrics(font).lineSpacing()
            self.setStyleSheet(f"QPushButton#tile {{ min-height: {inner}px; max-height: {inner}px; }}")
        self.status = label("", "muted")
        self.backend = label("", "muted")
        self.resolution = label("", "mono")
        for w in (self.title, self.status, self.backend, self.resolution):
            w.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents)
            lay.addWidget(w)
        lay.addStretch(1)

    def fill(self, text: str, role: str, sandbox: dict) -> None:
        self.status.setText(text)
        set_role(self.status, role)
        self.backend.setText(str(sandbox.get("backend") or ""))
        resolution, value = resolution_label(sandbox)
        # A value in mono, a word in the text font: German does not fit in mono.
        self.resolution.setText(resolution)
        set_role(self.resolution, "mono" if value else "muted")


class TilesScreen(Layer):
    def __init__(self, on_open: Callable[[str], None], on_new: Callable[[], None],
                 on_menu: Callable[[], None]) -> None:
        super().__init__()
        self._on_open, self._on_new, self._on_menu = on_open, on_new, on_menu
        self._tiles: dict[str, Tile] = {}
        outer = QVBoxLayout(self)
        outer.setContentsMargins(32, 24, 32, 20)
        outer.setSpacing(16)

        head = QHBoxLayout()
        head.addWidget(label("podstage", "title"))
        head.addStretch(1)
        self.host = label("", "muted")
        self.dot = label("●", "muted")
        head.addWidget(self.host)
        head.addWidget(self.dot)
        head.addSpacing(16)
        self.menu_button = button(tr("Menu"), on_menu)
        head.addWidget(self.menu_button)
        outer.addLayout(head)

        self.note = label("", "error", wrap=True)
        self.note.hide()
        outer.addWidget(self.note)

        self.scroll_area = QScrollArea()
        self.scroll_area.setFocusPolicy(Qt.FocusPolicy.NoFocus)
        self.scroll_area.setWidgetResizable(True)
        self.scroll_area.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        inner = QWidget()
        self.grid = QGridLayout(inner)
        self.grid.setContentsMargins(4, 4, 4, 4)
        self.grid.setHorizontalSpacing(24)
        self.grid.setVerticalSpacing(24)
        self.grid.setAlignment(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignTop)
        self.scroll_area.setWidget(inner)
        outer.addWidget(self.scroll_area, 1)

        self.new_tile = QPushButton(tr("New sandbox"))
        self.new_tile.setObjectName("tile")
        self.new_tile.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.new_tile.clicked.connect(lambda: self._on_new())

        outer.addWidget(legend([("A", tr("Open")), ("≡", tr("Menu"))]))
        self._place([])

    def set_host(self, name: str, ok: bool) -> None:
        self.host.setText(name)
        set_role(self.dot, "ok" if ok else "error")

    def set_note(self, text: str) -> None:
        self.note.setText(text)
        self.note.setVisible(bool(text))

    def update_state(self, state: dict, local: dict[str, dict]) -> None:
        sandboxes = [s for s in state.get("sandboxes") or [] if isinstance(s, dict) and s.get("name")]
        names = [str(s["name"]) for s in sandboxes]
        if names != list(self._tiles):
            self._place(names)
        for s in sandboxes:
            text, role = tile_status(state, s, local.get(str(s["name"])) or {})
            self._tiles[str(s["name"])].fill(text, role, s)

    def _place(self, names: list[str]) -> None:
        # The window's focus widget, not hasFocus(): before the window is
        # active (the first state can arrive then) nothing has focus.
        holder = self.window().focusWidget()
        focused = next((n for n, t in self._tiles.items() if t is holder), None)
        first = not self._tiles
        for tile in self._tiles.values():
            self.grid.removeWidget(tile)
            tile.hide()              # deleteLater alone leaves it drawn until then
            tile.deleteLater()
        self.grid.removeWidget(self.new_tile)
        self._tiles = {}
        for i, name in enumerate(names):
            tile = Tile(name)
            tile.clicked.connect(lambda _=False, n=name: self._on_open(n))
            self._tiles[name] = tile
            self.grid.addWidget(tile, i // COLUMNS, i % COLUMNS, Qt.AlignmentFlag.AlignTop)
            tile.show()              # now, not queued: setFocus skips a hidden widget
        n = len(names)
        self.grid.addWidget(self.new_tile, n // COLUMNS, n % COLUMNS, Qt.AlignmentFlag.AlignTop)
        if focused in self._tiles:
            self._tiles[focused].setFocus()
        elif first and names and (holder is None or self.isAncestorOf(holder)):
            self._tiles[names[0]].setFocus()   # the first state arrived after the screen showed

    def tile(self, name: str) -> Tile | None:
        return self._tiles.get(name)

    def default_focus(self) -> QWidget | None:
        return next(iter(self._tiles.values()), self.new_tile)

    def menu(self) -> None:
        self._on_menu()


class TextEntry(Layer):
    """One line of text: arrows pick a key of ``rows``, A types it; a
    keyboard types directly (keys outside ``rows`` are dropped) and its
    Enter confirms once it typed (:attr:`typed`, the window's event
    filter). Ctrl+V and the context menu paste the clipboard, through
    ``prepare`` first, then cleaned like typed keys. Gaming Mode offers
    no keyboard to a non-Steam program reliably, and Desktop Mode loses
    Steam's on-screen keyboard while Steam is closed. ``check(value)``
    returns an error text or ``""``; ``on_done`` gets the value once it
    passes."""

    def __init__(self, title: str, rows: tuple[str, ...], on_done: Callable[[str], None],
                 on_cancel: Callable[[], None], *, max_len: int, done_text: str,
                 check: Callable[[str], str] | None = None, upper: bool = False,
                 prepare: Callable[[str], str] | None = None) -> None:
        super().__init__()
        self._on_done, self._on_cancel, self._check = on_done, on_cancel, check
        self._prepare = prepare
        # Keyboard text went in since the entry opened or the last arrow
        # move. Steam's desktop layout on the Deck sends pad A as an
        # unmarked Return: only after keyboard typing does Return mean
        # "confirm", else it types the focused key like pad A.
        self.typed = False
        self._max, self._upper = max_len, upper
        self._keys = "".join(rows)
        self.value = ""
        outer = QVBoxLayout(self)
        outer.setContentsMargins(32, 24, 32, 20)
        outer.setSpacing(16)
        outer.addWidget(label(title, "title"))
        self.field = label("", "pin")
        outer.addWidget(self.field)
        self.error = label("", "error", wrap=True)
        self.error.hide()
        outer.addWidget(self.error)
        keys = QGridLayout()
        keys.setHorizontalSpacing(8)
        keys.setVerticalSpacing(8)
        self.first_key: QPushButton | None = None
        for r, row in enumerate(rows):
            for c, ch in enumerate(row):
                b = button(ch, lambda ch=ch: self.type(ch))
                b.setObjectName("key")
                keys.addWidget(b, r, c)
                self.first_key = self.first_key or b
        outer.addLayout(keys)
        actions = QHBoxLayout()
        actions.setSpacing(16)
        actions.addWidget(button(tr("Delete"), self.erase))
        self.done_button = button(done_text, self.done, main=True)
        actions.addWidget(self.done_button)
        actions.addWidget(button(tr("Cancel"), on_cancel))
        actions.addStretch(1)
        outer.addLayout(actions)
        outer.addStretch(1)
        outer.addWidget(legend([("A", tr("Select")), ("B", tr("Cancel"))]))
        self._show()

    def reset(self, value: str = "") -> None:
        self.value = value[:self._max]
        self.typed = False
        self.set_error("")
        self._show()

    def type(self, ch: str) -> None:
        if len(self.value) < self._max:
            self.value += ch
        self.set_error("")
        self._show()

    def erase(self) -> None:
        self.value = self.value[:-1]
        self._show()

    def paste(self, text: str | None = None) -> None:
        """Append ``text`` (default: the clipboard) as far as it fits."""
        if text is None:
            board = QApplication.clipboard()
            text = board.text() if board is not None else ""
        if self._prepare is not None:
            text = self._prepare(text)
        self.value += clean_paste(text, self._keys, self._max - len(self.value), self._upper)
        self.set_error("")
        self._show()

    def paste_menu(self) -> QMenu:
        menu = QMenu(self)
        menu.addAction(tr("Paste"), lambda: self.paste())
        return menu

    def contextMenuEvent(self, e) -> None:
        if e is not None:
            menu = self.paste_menu()
            menu.exec(e.globalPos())
            menu.deleteLater()

    def done(self) -> None:
        problem = self._check(self.value) if self._check is not None else ""
        if problem:
            self.set_error(problem)
            return
        self._on_done(self.value)

    def set_error(self, text: str) -> None:
        self.error.setText(text)
        self.error.setVisible(bool(text))

    def _show(self) -> None:
        self.field.setText(self.value + "|")

    def back(self) -> None:
        self._on_cancel()

    def default_focus(self) -> QWidget | None:
        return self.first_key

    def keyPressEvent(self, e) -> None:
        if e is None:
            return
        text = e.text().upper() if self._upper else e.text().lower()
        if e.matches(QKeySequence.StandardKey.Paste):
            self.paste()
            self.typed = True
        elif e.key() == Qt.Key.Key_Backspace:
            self.erase()
        elif len(text) == 1 and text in self._keys:
            self.type(text)
            self.typed = True
        else:
            super().keyPressEvent(e)


def _name_problem(name: str) -> str:
    if NAME_RE.fullmatch(name):
        return ""
    # The keys offer only allowed characters: the first one is all that fails.
    return tr("Start with a letter or digit.")


class NameEntry(TextEntry):
    """Name of a new sandbox: lower case letters, digits, '-' and '_'."""

    def __init__(self, on_create: Callable[[str], None], on_cancel: Callable[[], None]) -> None:
        super().__init__(tr("New sandbox"), KEY_ROWS, on_create, on_cancel, max_len=NAME_MAX,
                         done_text=tr("Create"), check=_name_problem)

    @property
    def name(self) -> str:
        return self.value

    def create(self) -> None:
        self.done()
