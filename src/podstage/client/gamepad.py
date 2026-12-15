"""Pad input for the Deck client: ``/dev/input/js*`` events to key names.

Qt reads no gamepads, and in Gaming Mode Steam Input hands a non-Steam
program one virtual pad, ``/dev/input/js0`` "Microsoft X-Box 360 pad 0"
(measured). Its layout: buttons A 0, B 1, X 2, Y 3, LB 4, RB 5, Select 6,
Start 7, L3 9, R3 10 (Guide 8 never arrives, Steam keeps it); axes left
stick 0/1, right stick 3/4, triggers 2/5 resting at -32767, D-pad as hat
axes 6/7. The triggers rest past any threshold, so mapping them would
press a key forever.

:class:`Mapper` turns events into key names, the UI posts them as Qt key
events, and the widgets know keys only. No PyQt6 here.
"""

import glob
import os
import struct
from typing import Protocol

# struct js_event: __u32 time (ms), __s16 value, __u8 type, __u8 number.
EVENT = struct.Struct("<IhBB")
_BUTTON, _AXIS, _INIT = 0x01, 0x02, 0x80

PATTERN = "/dev/input/js*"

_read = os.read          # module-local, so a test can fail reads of this module only

_BUTTONS = {0: "Return", 1: "Escape", 7: "Menu"}
_HOLD_BUTTON = 3
# axis -> (key below -threshold, key above +threshold)
_AXES = {0: ("Left", "Right"), 1: ("Up", "Down"), 6: ("Left", "Right"), 7: ("Up", "Down")}


def decode(buf: bytes) -> list[tuple[str, int, int]]:
    """``(kind, number, value)`` per whole event in ``buf``; ``kind`` is
    ``"button"`` or ``"axis"``. Init events (the state the driver reports
    on open, bit 0x80) are dropped: a button held while the client starts
    must not act."""
    out = []
    for offset in range(0, len(buf) - EVENT.size + 1, EVENT.size):
        _, value, type_, number = EVENT.unpack_from(buf, offset)
        if type_ & _INIT:
            continue
        if type_ == _BUTTON:
            out.append(("button", number, value))
        elif type_ == _AXIS:
            out.append(("axis", number, value))
    return out


class Mapper:
    """Pad events to key names: ``Up``, ``Down``, ``Left``, ``Right``,
    ``Return``, ``Escape``, ``Menu``, ``HoldDown``, ``HoldUp``.

    An axis past ``threshold`` presses its key once; it releases below half
    the threshold, so a stick resting near the threshold does not press
    again and again. The driver sends nothing while an axis stays put, so
    the repeat of a held axis comes from :meth:`tick`, which the UI calls on
    a timer while :attr:`held` is true: one more press every ``repeat_ms``.
    """

    def __init__(self, threshold: int = 16000, repeat_ms: int = 250) -> None:
        self.threshold = threshold
        self.repeat_ms = repeat_ms
        self._dir: dict[int, int] = {}       # axis -> -1 or 1 while active
        self._next: dict[int, int] = {}      # axis -> time of the next repeat

    @property
    def held(self) -> bool:
        return bool(self._dir)

    def feed(self, kind: str, number: int, value: int, now_ms: int) -> list[str]:
        if kind == "button":
            if number == _HOLD_BUTTON:
                return ["HoldDown" if value else "HoldUp"]
            key = _BUTTONS.get(number)
            return [key] if key and value else []
        if kind != "axis" or number not in _AXES:
            return []
        old = self._dir.get(number, 0)
        limit = self.threshold // 2 if old else self.threshold
        new = -1 if value < -limit else 1 if value > limit else 0
        if new == old:
            return []
        if not new:
            del self._dir[number]
            del self._next[number]
            return []
        self._dir[number] = new
        self._next[number] = now_ms + self.repeat_ms
        return [self._key(number, new)]

    def tick(self, now_ms: int) -> list[str]:
        """The repeats due at ``now_ms`` for every held axis."""
        out = []
        for axis, due in self._next.items():
            if now_ms >= due:
                out.append(self._key(axis, self._dir[axis]))
                self._next[axis] = now_ms + self.repeat_ms
        return out

    @staticmethod
    def _key(axis: int, direction: int) -> str:
        low, high = _AXES[axis]
        return low if direction < 0 else high


class PadSource(Protocol):
    opens: int           # successful opens so far; a reopen may reuse the fd number

    def open(self) -> bool: ...
    def fileno(self) -> int: ...
    def read(self) -> list[tuple[str, int, int]]: ...
    def close(self) -> None: ...


class JsPadSource:
    """The first ``js`` node that opens, read non-blocking. A pad that goes
    away (``ENODEV``, or any other read error) is closed and the nodes are
    tried again at once; the caller watches :meth:`fileno` for the change
    (``-1`` without a pad) and calls :meth:`open` again later, as Steam
    creates its virtual pad only once a controller is active."""

    def __init__(self, pattern: str = PATTERN) -> None:
        self.pattern = pattern
        self.path = ""
        self.opens = 0
        self._fd = -1

    def open(self) -> bool:
        self.close()
        for path in sorted(glob.glob(self.pattern)):
            try:
                self._fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
            except OSError:
                continue                     # another seat's node, or gone
            self.path = path
            self.opens += 1
            return True
        return False

    def fileno(self) -> int:
        return self._fd

    def read(self) -> list[tuple[str, int, int]]:
        """Every event waiting now; ``[]`` without a pad."""
        buf = b""
        while self._fd >= 0:
            try:
                chunk = _read(self._fd, EVENT.size * 64)
            except BlockingIOError:
                break
            except OSError:
                self.open()                  # ENODEV: the pad went away
                break
            if not chunk:
                break                        # a FIFO without writer; a js node never ends
            buf += chunk
        return decode(buf)

    def close(self) -> None:
        if self._fd >= 0:
            os.close(self._fd)
        self._fd = -1
        self.path = ""
