"""Colour and size tokens shared by the desktop window, the web UI and the
Deck client.

No PyQt6 and no ``podstage.core``/``podstage.config`` import: the web
service and the Deck client import this module, and either import would
pull a GUI toolkit or the core into them. ``theme.py`` re-exports the
palette; the web UI reads it as CSS custom properties from
:func:`css_vars`, so a colour changed here changes both front ends.
"""

# -- palette ----------------------------------------------------------------
BG = "#141619"        # window
SURFACE = "#1a1d21"   # cards
SUNKEN = "#101214"    # log wells
BORDER = "#282c32"
FG = "#e8eaed"
SECONDARY = "#aab0ba"
MUTED = "#7f858f"
FAINT = "#565c66"
ACCENT = "#3d7eff"
OK = "#3fb968"
WARN = "#d9a53f"
ERR = "#e05263"

MONO = "'JetBrains Mono', 'Fira Code', monospace"

# -- sizes (px) ---------------------------------------------------------------
RADIUS = (6, 8)       # controls, cards
GRID = 4              # spacing unit
# Sofa distance (TV, Deck at 1280x800): smallest text and smallest target.
SOFA_TEXT_PX = 24
SOFA_TARGET_PX = 64


def css_vars() -> dict[str, str]:
    """CSS custom property name -> value, palette and sizes."""
    palette = {"bg": BG, "surface": SURFACE, "sunken": SUNKEN, "border": BORDER,
               "fg": FG, "secondary": SECONDARY, "muted": MUTED, "faint": FAINT,
               "accent": ACCENT, "ok": OK, "warn": WARN, "err": ERR}
    out = {f"--{k}": v for k, v in palette.items()}
    out.update({
        "--mono": MONO,
        "--radius-s": f"{RADIUS[0]}px",
        "--radius-l": f"{RADIUS[1]}px",
        "--grid": f"{GRID}px",
        "--sofa-text": f"{SOFA_TEXT_PX}px",
        "--sofa-target": f"{SOFA_TARGET_PX}px",
    })
    return out
