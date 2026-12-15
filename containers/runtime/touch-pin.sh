#!/usr/bin/env bash
# podstage-touch-pin <command...>: pin the nested gamescope's
# touch_click_mode, then exec the command. Runs as gamescope's child (after
# `--` in runner.sh and the moonshine app.sh), which provides DISPLAY and
# GAMESCOPE_WAYLAND_DISPLAY.
#
# The nested gamescope routes the parent compositor's pointer motion through
# its touch path. Steam writes STEAM_TOUCH_CLICK_MODE=4 (passthrough) to the
# X root whenever its UI has focus after controller input, gamescope adopts
# it, and mode 4 silently drops that motion: clicks land at a stale cursor
# position. A watcher on the property re-sets the pin on every write that
# differs from it; re-setting on equal values would only add calls.
# `gamescopectl touch_click_mode` without a value sets 0, it never reads, so
# the current mode comes from the property only.
#
# Env: PS_TOUCH_CLICK_MODE  mode to pin (default 1: warp + click);
#                           "steam" leaves Steam's choice alone
#      PS_MODE=desktop      no gamescope in the chain, nothing to pin
set -uo pipefail

PIN=${PS_TOUCH_CLICK_MODE:-1}
if [ "$PIN" = steam ] || [ "${PS_MODE:-}" = desktop ]; then
    exec "$@"
fi

# Bounded: a hung gamescopectl must never delay Steam's start. A failed set
# is benign, the watcher re-pins on Steam's first write.
if timeout 5 gamescopectl touch_click_mode "$PIN" >/dev/null 2>&1; then
    echo "[podstage] touch click mode pinned to $PIN" >&2
else
    echo "[podstage] (warning) touch click mode pin: gamescopectl failed" >&2
fi

# The script is replaced by the command below, so the watcher reports its
# own end: with it gone, the next Steam write leaves pointer input dead.
# No TERM trap: at teardown gamescope's reaper SIGTERMs the whole child tree
# and waits for it, so a watcher that survives SIGTERM hangs gamescope's
# shutdown silently.
(
    xprop -spy -root STEAM_TOUCH_CLICK_MODE 2>/dev/null |
        while read -r line; do
            # "STEAM_TOUCH_CLICK_MODE(CARDINAL) = 4"; "not found" is skipped.
            mode=${line##*= }
            case $mode in "" | *[!0-9]*) continue ;; esac
            [ "$mode" = "$PIN" ] ||
                timeout 5 gamescopectl touch_click_mode "$PIN" >/dev/null 2>&1
        done
    echo "[podstage] touch click mode pin stopped," \
        "pointer input in Big Picture may be dead" >&2
) &

exec "$@"
