"""Texts and states of the tray icon, without PyQt6 so pytest reaches them.

The model is a list of sessions plus host-wide load; the tray controller
fills it from the poll snapshot and its own state (pairing waits, doctor
result, web service) and renders the strings from here.
"""

from dataclasses import dataclass

from .i18n import tr


@dataclass(frozen=True)
class TraySession:
    sandbox: str = ""
    backend: str = ""
    game: str = ""
    fps: float | None = None


@dataclass(frozen=True)
class TrayInput:
    sessions: tuple[TraySession, ...] = ()
    gpu_pct: int | None = None       # host-wide
    cpu_pct: float | None = None     # host-wide
    load: bool = True                # show fps/GPU/CPU
    pairings: tuple[str, ...] = ()   # names; the tray dedupes per id itself
    requests: tuple[str, ...] = ()
    fails: int = 0
    warns: int = 0
    web: str = "off"                 # "running" | "stopped" | "off"

    @property
    def running(self) -> bool:
        return bool(self.sessions)


def from_snapshot(snap, *, load: bool, **rest) -> TrayInput:
    """One session at most: the runtime runs one container at a time."""
    sessions: tuple[TraySession, ...] = ()
    if snap.running:
        sessions = (TraySession(
            sandbox=snap.client_profile or "",
            backend=snap.backend or "",
            game=snap.game.name if snap.game else "",
            fps=snap.perf.fps if snap.perf else None),)
    return TrayInput(
        sessions=sessions,
        gpu_pct=snap.gpu.util_pct if snap.gpu else None,
        cpu_pct=snap.host.cpu_pct if snap.host else None,
        load=load, **rest)


def status_lines(i: TrayInput) -> list[str]:
    """One line per session; the host-wide GPU/CPU figures sit on the first."""
    if not i.sessions:
        return [tr("○ stopped")]
    lines = []
    for n, s in enumerate(i.sessions):
        parts = [s.sandbox, s.backend, s.game]
        if i.load:
            if s.fps is not None:
                parts.append(f"{s.fps:.0f} fps")
            if n == 0:
                if i.gpu_pct is not None:
                    parts.append(f"GPU {i.gpu_pct} %")
                if i.cpu_pct is not None:
                    parts.append(f"CPU {i.cpu_pct:.0f} %")
        lines.append("● " + " · ".join(p for p in parts if p))
    return lines


def status_line(i: TrayInput) -> str:
    return "\n".join(status_lines(i))


def setup_entry(i: TrayInput) -> str:
    n = i.fails + i.warns
    return tr("Setup: {n} problem(s)", n=n) if n else ""


def attention_reason(i: TrayInput) -> str:
    """Why the icon asks for attention, "" when it does not. Order is the
    priority of the reason shown."""
    if i.requests:
        return tr("Device '{name}' asks for access.", name=i.requests[0])
    if i.pairings:
        return tr("Moonlight client '{name}' waits for pairing.",
                  name=i.pairings[0])
    if i.web == "stopped":
        return tr("Web service: stopped")
    if i.fails > 0:
        return setup_entry(i)
    return ""


def icon_state(i: TrayInput) -> str:
    """Attention wins over running."""
    if attention_reason(i):
        return "attention"
    return "running" if i.running else "idle"


def tooltip(i: TrayInput) -> str:
    out = "podstage\n" + status_line(i)
    reason = attention_reason(i)
    return f"{out}\n{reason}" if reason else out


class EndedNotice:
    """The "session ended" message, held for one poll.

    A login handover restarts the session of the same sandbox between two
    polls; the end is announced only if no running session of that sandbox
    shows up on the next snapshot. ``running`` is the sandbox name of the
    last running snapshot, None while nothing ran."""

    def __init__(self) -> None:
        self.running: str | None = None
        self._pending: str | None = None

    def update(self, running: bool, name: str, own_stop: bool = False) -> str | None:
        """Feed one snapshot; returns the sandbox name to announce now."""
        notify = None
        if self._pending is not None:
            if not (running and name == self._pending):
                notify = self._pending
            self._pending = None
        if self.running is not None and not running and not own_stop:
            self._pending = self.running
        self.running = name if running else None
        return notify
