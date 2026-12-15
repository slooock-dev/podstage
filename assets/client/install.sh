#!/bin/sh
# Installs the podstage client from the host that served this script and
# starts its first-run assistant with the host and invite code filled in.
# The host fills in both values for one live invite.
set -eu
host='{{host}}'
code='{{code}}'
# The client's data dir: XDG_DATA_HOME only when absolute, as the client reads it.
case ${XDG_DATA_HOME:-} in
    /*) dir=$XDG_DATA_HOME/podstage-client ;;
    *) dir=$HOME/.local/share/podstage-client ;;
esac
mkdir -p "$dir"
curl -fL -o "$dir/podstage.AppImage.part" "http://$host/client/podstage.AppImage"
# A rename, never a copy: a running client keeps its file, the next start gets this one.
mv -f "$dir/podstage.AppImage.part" "$dir/podstage.AppImage"
chmod +x "$dir/podstage.AppImage"
exec "$dir/podstage.AppImage" client --host "$host" --code "$code" </dev/null
