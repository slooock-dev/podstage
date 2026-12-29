#!/bin/sh
# Shortcut target of the podstage client. Steam focuses the window of the
# process it started, so the stream client is started from below this script.
# Rolls back to the previous AppImage when an update did not come up:
# the new client deletes update-pending once its hello call ended; finding it
# with a used attempt means it never did.
d=$(dirname "$(readlink -f "$0")")
m=$d/update-pending
if [ -f "$m" ]; then
    n=$(cat "$m" 2>/dev/null)
    if [ "${n:-0}" -ge 1 ] 2>/dev/null && [ -f "$d/podstage.AppImage.prev" ]; then
        # A failed mv keeps the marker: the next start tries again.
        mv -f "$d/podstage.AppImage.prev" "$d/podstage.AppImage" && rm -f "$m"
    else
        echo 1 > "$m"
    fi
fi
export PODSTAGE_LAUNCHER=1
exec "$d/podstage.AppImage" client "$@"
