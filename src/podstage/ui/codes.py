"""UI sentences for the codes the core actions return.

Keys are literals, not imports: the Deck client imports this module, and an
import of ``podstage.core`` here would pull the core into it. The key set is
held equal to ``core.actions.types.BLOCKER_CODES`` by a test. No PyQt6.
The game texts are keyed by ``core.games.entry_status`` and
``config.GAME_KINDS``.
"""

from .i18n import tr

BLOCKER_TEXT: dict[str, str] = {
    "seat_rule": "udev rules outdated: client input can reach the desktop. "
                 "Fix on Setup.",
    "not_set_up": "Not set up: needs a Steam login.",
    "no_login": "No Steam login yet.",
    "sandbox_steam_open": "The sandbox Steam is open on the desktop; "
                          "starting closes it.",
    "resolution_needed": "This sandbox picks its resolution at startup. "
                         "Choose one.",
    "host_lock": "A game of this sandbox runs on the desktop. Quit it or "
                 "start anyway.",
    "desktop_steam": "Desktop Steam closes for the session.",
    "desktop_steam_account": "Desktop Steam uses the same account: "
                             "taken-over games fail while both run.",
    "other_session": "A session is already running. Stop it first.",
    "image_missing": "The streaming image is not built. Build it on Setup.",
    "busy": "Another start or stop is running. Try again shortly.",
}


GAME_STATUS_TEXT: dict[str, str] = {
    "ready": "Ready",
    "autostart": "Autostart",
    "path_missing": "Path missing",
    "needs_login": "Needs login",
}

GAME_KIND_TEXT: dict[str, str] = {
    "proton": "Windows | Proton",
    "umu": "Windows | umu-run",
    "native": "Linux",
}


def game_status_text(code: str) -> str:
    text = GAME_STATUS_TEXT.get(code)
    return tr(text) if text is not None else code


def game_kind_text(code: str) -> str:
    text = GAME_KIND_TEXT.get(code)
    return tr(text) if text is not None else code


def blocker_text(code: str, detail: str = "") -> str:
    """The UI sentence for ``code`` in the active language; ``detail`` (the
    English diagnostic) for a code this version does not know."""
    text = BLOCKER_TEXT.get(code)
    return tr(text) if text is not None else detail
