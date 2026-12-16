"""Results and refusals shared by every action and front end.

Front ends map these onto their own surface (HTTP status, CLI exit code,
dialog) by ``code``; none of them tests a gate itself.
"""

from dataclasses import asdict, dataclass

# The start gates, in the order start_check reports them. Front ends key
# their texts on these codes (ui.codes.BLOCKER_TEXT, the web catalog).
BLOCKER_CODES = ("seat_rule", "not_set_up", "no_login", "sandbox_steam_open",
                 "resolution_needed", "host_lock", "desktop_steam",
                 "desktop_steam_account", "other_session", "image_missing",
                 "busy")


@dataclass(frozen=True)
class Blocker:
    """One gate that keeps a start from running. ``detail`` is the English
    CLI sentence; ``overridable`` means a field of the request answers it."""

    code: str
    detail: str = ""
    overridable: bool = False

    def to_dict(self) -> dict:
        return asdict(self)


class ActionError(RuntimeError):
    """An action refused or failed in a way the caller can name. ``status``
    is the HTTP answer; refusals because of the current state (session
    running, another session, confirmation needed) use 409."""

    def __init__(self, code: str, detail: str = "", status: int = 400,
                 extra: dict | None = None):
        super().__init__(detail or code)
        self.code = code
        self.detail = detail
        self.status = status
        self.extra = extra or {}


class Blocked(ActionError):
    """Start gates apply. The job runner reads ``blockers`` by attribute
    and serialises each with ``to_dict``."""

    def __init__(self, blockers: list[Blocker]):
        super().__init__("blocked", blockers[0].detail if blockers else "", 409)
        self.blockers = list(blockers)


class NotFound(ActionError):
    def __init__(self, code: str = "not_found", detail: str = "",
                 extra: dict | None = None):
        super().__init__(code, detail, 404, extra)


class FieldErrors(ActionError):
    """Invalid input, one message per field name."""

    def __init__(self, fields: dict[str, str]):
        super().__init__("invalid", "; ".join(f"{k}: {v}" for k, v in fields.items()),
                         422)
        self.fields = dict(fields)


@dataclass
class StartRequest:
    """A session start (or streamed login) and the answers to the
    overridable gates. ``remote``: the caller is not at the host, so
    closing the desktop Steam needs ``confirm_desktop_steam``.

    ``force`` answers ``host_lock`` only. ``desktop_steam_account`` takes
    ``confirm_desktop_steam`` (close the desktop Steam first, whatever the
    setting) or ``leave_out_taken_over`` (start without the taken-over
    games); the CLI's ``--force`` sets both ``force`` and the latter.
    ``always_close_desktop_steam`` answers ``desktop_steam`` only and is
    stored as ``close_desktop_steam_remote`` when the start proceeds."""

    sandbox: str
    resolution: str | None = None
    force: bool = False
    close_sandbox_steam: bool = False
    confirm_desktop_steam: bool = False
    always_close_desktop_steam: bool = False
    leave_out_taken_over: bool = False
    remote: bool = False
    app: str = ""
    attach: bool = False
    mode: str = "pipeline"
