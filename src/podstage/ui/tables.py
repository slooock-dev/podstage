"""Column sorting for the GUI's QTableWidgets.

A sorted table reorders its rows, so a view row is not a list index: every
row carries its index in :data:`IDX_ROLE` of column 0 and callers map through
:func:`index_at` / :func:`row_of`, never through ``row()``. Writing cells
while sorting is on moves rows mid-loop; fills and cell updates go through
:func:`refilling`.
"""
from __future__ import annotations

from collections.abc import Iterator
from contextlib import contextmanager

from PyQt6.QtCore import Qt
from PyQt6.QtWidgets import QComboBox, QTableWidget, QTableWidgetItem

IDX_ROLE = Qt.ItemDataRole.UserRole + 20
SORT_ROLE = Qt.ItemDataRole.UserRole + 21


class SortItem(QTableWidgetItem):
    """Cell ordered by its :data:`SORT_ROLE` value (a number, so sizes and
    counts do not sort as text); without one, by case-folded text."""

    def __init__(self, text: str = "", key: float | str | None = None) -> None:
        super().__init__(text)
        if key is not None:
            self.setData(SORT_ROLE, key)

    def set_key(self, key: float | str) -> None:
        self.setData(SORT_ROLE, key)

    def __lt__(self, other: QTableWidgetItem) -> bool:
        a, b = self.data(SORT_ROLE), other.data(SORT_ROLE)
        if a is not None and b is not None:
            return a < b
        return self.text().casefold() < other.text().casefold()


class CheckItem(SortItem):
    """Checkbox cell ordered by its current state (checked rows last)."""

    def __lt__(self, other: QTableWidgetItem) -> bool:
        return self.checkState().value < other.checkState().value


def bind_combo(item: SortItem, combo: QComboBox) -> None:
    """Order the cell under a combo box cell widget by the combo's text, now
    and after each change."""
    item.set_key(combo.currentText().casefold())
    combo.currentIndexChanged.connect(
        lambda _i, it=item, c=combo: it.set_key(c.currentText().casefold()))


def setup(table: QTableWidget) -> None:
    """Header clicks sort; the rows keep the filled order until the first one."""
    table.horizontalHeader().setSortIndicator(-1, Qt.SortOrder.AscendingOrder)
    table.setSortingEnabled(True)


@contextmanager
def refilling(table: QTableWidget) -> Iterator[None]:
    """Sorting off while cells are written; the sort the user chose is
    applied again afterwards."""
    hdr = table.horizontalHeader()
    section, order = hdr.sortIndicatorSection(), hdr.sortIndicatorOrder()
    table.setSortingEnabled(False)
    try:
        yield
    finally:
        hdr.setSortIndicator(section, order)
        table.setSortingEnabled(True)


def tag(table: QTableWidget, row: int, idx: int) -> None:
    """Store list index ``idx`` on ``row`` (its column 0 item must exist)."""
    table.item(row, 0).setData(IDX_ROLE, idx)


def index_at(table: QTableWidget, row: int) -> int | None:
    item = table.item(row, 0) if 0 <= row < table.rowCount() else None
    idx = item.data(IDX_ROLE) if item is not None else None
    return idx if isinstance(idx, int) else None


def order_at(table: QTableWidget, row: int) -> int:
    """Sort key for the build order: the list index, -1 for an untagged row."""
    idx = index_at(table, row)
    return -1 if idx is None else idx


def row_of(table: QTableWidget, idx: int) -> int:
    """View row of list index ``idx``, -1 when not shown."""
    for r in range(table.rowCount()):
        if index_at(table, r) == idx:
            return r
    return -1


def selected_index(table: QTableWidget) -> int | None:
    rows = table.selectionModel().selectedRows()
    return index_at(table, rows[0].row()) if rows else None
