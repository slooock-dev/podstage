"""The podstage client, a Linux app made for the Steam Deck: finds a
podstage host, pairs with it and starts its sandboxes over the host's
``/api/v1``.

Outside ``client/ui/`` nothing imports PyQt6, and no module imports from
``podstage.core`` or ``podstage.config`` except ``podstage.core.binvdf``:
the client runs on the Deck or another PC, where neither the host's core nor its config
exists. ``tests/test_client_imports.py`` holds both rules.
"""
