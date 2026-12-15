"""The actions every front end calls: CLI, desktop app and web service.

An action takes plain values, returns plain data and raises the types in
:mod:`.types`. ``PUBLIC`` names the actions reachable over the web; the
parity test holds it equal to the routes, so register through
:func:`public` and nowhere else.
"""

from collections.abc import Callable
from typing import TypeVar

from ... import config
from .types import (
    BLOCKER_CODES,
    ActionError,
    Blocked,
    Blocker,
    FieldErrors,
    NotFound,
    StartRequest,
)

__all__ = ["BLOCKER_CODES", "PUBLIC", "ActionError", "Blocked", "Blocker",
           "FieldErrors", "NotFound", "StartRequest", "app_config", "public"]

PUBLIC: dict[str, Callable] = {}

_F = TypeVar("_F", bound=Callable)


def public(name: str) -> Callable[[_F], _F]:
    """Register the decorated action as ``PUBLIC[name]``."""
    def register(fn: _F) -> _F:
        if name in PUBLIC:
            raise ValueError(f"action {name!r} registered twice")
        PUBLIC[name] = fn
        return fn
    return register


def app_config(cfg: config.AppConfig | None = None) -> config.AppConfig:
    """``cfg``, else the config read from ``config.CONFIG_FILE`` now. A
    default bound at import would read the developer's real file under
    test. A loaded config also moves ``SESSIONS_HOME_ROOT`` along with it:
    a long-running process otherwise resolves sandboxes under a root
    another process has moved away from."""
    if cfg is not None:
        return cfg
    cfg = config.AppConfig.load(config.CONFIG_FILE)
    config.follow_home_root(cfg)
    return cfg


# Imported last: the modules register through public() above.
from . import games, play, sandboxes, setup, takeover  # noqa: F401
