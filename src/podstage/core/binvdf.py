"""Steam's binary KeyValues format, as used by ``shortcuts.vdf``.

A map is a sequence of ``<type byte><key>\\0<value>`` records closed by
0x08. Values keep their wire type on the round trip: a plain ``int`` is a
32-bit field (0x02), :class:`Float32` and :class:`UInt64` carry the rarer
types. Steam reads an int32 field written as uint64 as garbage without an
error, so foreign entries must come back byte-identical.
"""

from __future__ import annotations

import struct
import zlib
from dataclasses import dataclass
from types import MappingProxyType

_MAP, _STR, _INT32, _FLOAT32, _UINT64, _END, _INT64 = (
    0x00, 0x01, 0x02, 0x03, 0x07, 0x08, 0x0A)


# Fields Steam writes into every shortcut; a writer sets them where an entry
# lacks them. Shared by the host's game shortcuts and the Deck client's.
SHORTCUT_DEFAULTS = MappingProxyType({
    "ShortcutPath": "", "IsHidden": 0, "AllowDesktopConfig": 1, "AllowOverlay": 1,
    "openvr": 0, "Devkit": 0, "DevkitGameID": "", "DevkitOverrideAppID": 0,
    "LastPlayTime": 0, "FlatpakAppID": "", "sortas": "",
})


def shortcut_id(exe: str, name: str) -> int:
    """Steam's app id for a shortcut: crc32 over the quoted ``Exe`` and the
    name, top bit set. Grid art, play time and Steam Input layout hang off
    it, so a changed formula orphans them silently."""
    return zlib.crc32((exe + name).encode()) | 0x80000000


# Deepest map nesting loads() accepts. Steam's shortcuts.vdf nests three
# deep; without a bound a crafted file exhausts Python's recursion limit,
# a RecursionError no caller catches.
MAX_DEPTH = 32


@dataclass(frozen=True)
class Float32:
    value: float


@dataclass(frozen=True)
class UInt64:
    value: int


@dataclass(frozen=True)
class Int64:
    value: int


def loads(data: bytes) -> dict:
    """Parse binary KeyValues. Raises ``ValueError`` on a malformed file,
    maps nested deeper than :data:`MAX_DEPTH` included."""
    try:
        out, pos = _read_map(data, 0, 0)
    except struct.error as e:
        # A file cut inside a numeric field; callers catch ValueError only.
        raise ValueError(f"truncated field: {e}") from e
    if pos != len(data):
        raise ValueError(f"trailing data at offset {pos}")
    return out


def _cstr(data: bytes, pos: int) -> tuple[str, int]:
    end = data.find(b"\x00", pos)
    if end < 0:
        raise ValueError(f"unterminated string at offset {pos}")
    return data[pos:end].decode("utf-8", errors="surrogateescape"), end + 1


def _read_map(data: bytes, pos: int, depth: int) -> tuple[dict, int]:
    if depth > MAX_DEPTH:
        raise ValueError(f"maps nested deeper than {MAX_DEPTH} at offset {pos}")
    out: dict = {}
    while True:
        if pos >= len(data):
            raise ValueError("unexpected end of file")
        kind = data[pos]
        pos += 1
        if kind == _END:
            return out, pos
        key, pos = _cstr(data, pos)
        if kind == _MAP:
            out[key], pos = _read_map(data, pos, depth + 1)
        elif kind == _STR:
            out[key], pos = _cstr(data, pos)
        elif kind == _INT32:
            out[key] = struct.unpack_from("<I", data, pos)[0]
            pos += 4
        elif kind == _FLOAT32:
            out[key] = Float32(struct.unpack_from("<f", data, pos)[0])
            pos += 4
        elif kind == _UINT64:
            out[key] = UInt64(struct.unpack_from("<Q", data, pos)[0])
            pos += 8
        elif kind == _INT64:
            out[key] = Int64(struct.unpack_from("<q", data, pos)[0])
            pos += 8
        else:
            raise ValueError(f"unknown type 0x{kind:02x} at offset {pos - 1}")


def dumps(root: dict) -> bytes:
    """Serialise ``root`` the way Steam writes ``shortcuts.vdf``."""
    return _write_map(root)


def _key(kind: int, key: str) -> bytes:
    return bytes([kind]) + key.encode("utf-8", errors="surrogateescape") + b"\x00"


def _write_map(m: dict) -> bytes:
    parts: list[bytes] = []
    for key, value in m.items():
        if isinstance(value, dict):
            parts.append(_key(_MAP, key) + _write_map(value))
        elif isinstance(value, str):
            parts.append(_key(_STR, key)
                         + value.encode("utf-8", errors="surrogateescape") + b"\x00")
        elif isinstance(value, bool):
            parts.append(_key(_INT32, key) + struct.pack("<I", int(value)))
        elif isinstance(value, int):
            parts.append(_key(_INT32, key) + struct.pack("<I", value & 0xFFFFFFFF))
        elif isinstance(value, Float32):
            parts.append(_key(_FLOAT32, key) + struct.pack("<f", value.value))
        elif isinstance(value, UInt64):
            parts.append(_key(_UINT64, key) + struct.pack("<Q", value.value))
        elif isinstance(value, Int64):
            parts.append(_key(_INT64, key) + struct.pack("<q", value.value))
        else:
            raise TypeError(f"cannot encode {key!r}: {type(value).__name__}")
    return b"".join(parts) + bytes([_END])
