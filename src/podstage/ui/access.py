"""Devices and access-request answers for the desktop: the Devices page,
the Setup page's answer dialog and the tray share them. No PyQt6, so
pytest covers it.

Every write goes through ``web.auth``, the functions the web routes and
the CLI call; nothing here keeps its own state.
"""

import time

from .. import config
from ..web import auth
from .i18n import tr


def answer(req_id: str, allow: bool) -> str:
    """Write the answer to request ``req_id``: ``"allowed"``, ``"denied"``,
    ``"off"`` (an allow while ``[web] access_requests`` is off, written as a
    deny) or ``"gone"`` (no longer pending). The switch is read from the
    file, not a page's copy: another window, the web or the CLI may have
    turned it off since the question was shown, and off is final. An
    unreadable config counts as off. Raises ``LockBusy``, ``OSError`` and
    ``AuthError`` from the store."""
    try:
        on = config.AppConfig.load(config.CONFIG_FILE).web.access_requests
    except config.ConfigInvalid:
        on = False
    done = (auth.allow_request if allow and on else auth.deny_request)(req_id)
    if allow and not on:
        return "off"
    if not done:
        return "gone"
    return "allowed" if allow else "denied"


def outcome_text(outcome: str, name: str) -> str:
    """The line for an :func:`answer` outcome."""
    if outcome == "allowed":
        return tr("'{name}' allowed.", name=name)
    if outcome == "denied":
        return tr("'{name}' denied.", name=name)
    if outcome == "off":
        return tr("Access requests are switched off. The request was denied.")
    return tr("The request expired or was answered elsewhere.")


def listing() -> tuple[list[dict], str]:
    """The signed-in devices and an error line; an unreadable store reads
    as no devices with its detail."""
    try:
        return auth.devices(), ""
    except auth.AuthError as e:
        return [], e.detail or e.code


def signed_in_text(created: int) -> str:
    return tr("Signed in {time}",
              time=time.strftime("%Y-%m-%d %H:%M", time.localtime(created)))


def revoke_question(name: str) -> tuple[str, str]:
    """Title and text of the question before a revoke."""
    return (tr("Revoke '{name}'?", name=name),
            tr("'{name}' has to sign in again with a new code.", name=name))


def web_note(enabled: bool | None) -> str:
    """The line while the web service is not on (``[web] enabled``); ``""``
    when it is."""
    if enabled is True:
        return ""
    return tr("Devices sign in through the web service. Turn it on in Setup.")


def requests_note(on: bool) -> str:
    """The line in place of the requests while they are switched off."""
    return "" if on else tr("Access requests are switched off: devices sign in with a code.")
