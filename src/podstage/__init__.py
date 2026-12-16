"""podstage — headless game-streaming sandbox manager.

Provisions and manages isolated Steam streaming sessions:
a virtual gamescope display (headless) running an isolated Steam instance with
its own settings/prefixes but shared game downloads, captured and streamed via
sunshine to moonlight clients (e.g. Steam Deck) — without disturbing the host
desktop (its real monitors, audio, and running apps).
"""

__version__ = "0.9.4"

# Version of the web API under /api/v1; clients compare it from /api/v1/hello.
API_LEVEL = 1
