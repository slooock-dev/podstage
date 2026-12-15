"""UI sentences for the codes the core actions return.

Keys are literals, not imports: the Deck client imports this module, and an
import of ``podstage.core`` here would pull the core into it. The key set is
held equal to ``core.actions.types.BLOCKER_CODES`` by a test. No PyQt6.
The game texts are keyed by ``core.games.entry_status`` and
``config.GAME_KINDS``.
"""

from .i18n import tr

BLOCKER_TEXT: dict[str, str] = {
    "seat_rule": "The installed udev rules do not keep the client's input "
                 "off the desktop. Install the current rules on the Setup "
                 "page.",
    "not_set_up": "This sandbox is not set up. Start the Steam login on the "
                  "'Sandboxes' page.",
    "no_login": "This sandbox has no Steam login yet. Log in via the "
                "'Sandboxes' page first.",
    "sandbox_steam_open": "The sandbox Steam is open on the desktop. It has to "
                          "close before the stream starts.",
    "resolution_needed": "This sandbox picks its resolution at startup. "
                         "Choose one.",
    "host_lock": "A game of this sandbox runs on the desktop. Its prefix or "
                 "saves are shared with the sandbox; quit it or start anyway.",
    "desktop_steam": "Steam is running on the host. It will be closed for "
                     "the session.",
    "desktop_steam_account": "Desktop Steam is running with the same "
                             "account. Taken-over games fail on both sides "
                             "while both run.",
    "other_session": "A session is already running. Stop it first.",
    "image_missing": "The streaming image is not built. Build it on the "
                     "Setup page.",
    "busy": "Another podstage process is starting or stopping the session. "
            "Try again in a moment.",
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
