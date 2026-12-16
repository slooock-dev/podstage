#!/usr/bin/env bash
# Build dist/podstage-<version>-x86_64.AppImage from this checkout.
#
# The AppImage is a relocatable CPython (niess/python-appimage) with the
# podstage wheel and PyQt6 installed into it. The wheel carries the image
# sources, the udev rule and the icon (pyproject force-include), so the
# AppImage builds the same images with the same source hash as a checkout.
# podman, pkexec and the udev install still come from the host.
#
# Downloads are pinned by sha256; a mismatch stops the build. Needs curl,
# sha256sum, ar, xz, zstd and network access. Runs without FUSE (both
# AppImages it uses are extracted, not mounted), so it works in CI containers.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

PY_TAG=python3.13
PY_FILE=python3.13.17-cp313-cp313-manylinux_2_28_x86_64.AppImage
PY_SHA256=b2225dd089c12f82a95ed12357a281e0b2420627733861f05c70cebeb6116e56
TOOL_VERSION=1.9.1
TOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
# Same pin as CI's types job: PyQt6's API moves between minors.
PYQT6=PyQt6==6.11.0

VERSION=$(sed -n 's/^__version__ = "\(.*\)"/\1/p' src/podstage/__init__.py)
BUILD=build/appimage
CACHE=build/appimage-cache
OUT=dist/podstage-$VERSION-x86_64.AppImage

fetch() {  # url file sha256
    if [ -f "$CACHE/$2" ] && echo "$3  $CACHE/$2" | sha256sum -c --status -; then
        return
    fi
    curl -fL --retry 3 -o "$CACHE/$2" "$1"
    echo "$3  $CACHE/$2" | sha256sum -c -
    chmod +x "$CACHE/$2"
}

mkdir -p "$CACHE" dist
rm -rf "$BUILD"
mkdir -p "$BUILD"

fetch "https://github.com/niess/python-appimage/releases/download/$PY_TAG/$PY_FILE" \
    python.AppImage "$PY_SHA256"
fetch "https://github.com/AppImage/appimagetool/releases/download/$TOOL_VERSION/appimagetool-x86_64.AppImage" \
    appimagetool.AppImage "$TOOL_SHA256"

(cd "$BUILD" && "$ROOT/$CACHE/python.AppImage" --appimage-extract >/dev/null)
APPDIR=$BUILD/squashfs-root
PY="$APPDIR/opt/$PY_TAG/bin/$PY_TAG"

"$PY" -I -m pip wheel --quiet --no-deps -w "$BUILD/wheel" .
"$PY" -I -m pip install --quiet --no-cache-dir --no-warn-script-location \
    "$BUILD"/wheel/podstage-*.whl "$PYQT6"

# X11 client libraries Qt's xcb platform plugin links and a minimal system
# (Ubuntu 22.04 with Xvfb, glib, dbus, EGL, fontconfig and libxkbcommon)
# lacks. If one is missing, the plugin fails to load and the GUI exits
# without a window; the user sees no error. They come from Ubuntu 22.04
# packages, which keeps the glibc floor at 2.34, and go into PyQt6/Qt6/lib,
# where the Qt libraries' RUNPATH ($ORIGIN) finds them without
# LD_LIBRARY_PATH, ahead of the host's copies. libc, libX11, libxcb, GL/EGL,
# glib, fontconfig, freetype and dbus stay host libraries (AppImage
# excludelist), and so does libxkbcommon: it reads the host's
# xkeyboard-config and Compose data, and an older copy misparses newer data
# (log floods with "unrecognized keysym"). Each package's copyright file
# ships under usr/share/doc.
QTLIB=$APPDIR/opt/$PY_TAG/lib/$PY_TAG/site-packages/PyQt6/Qt6/lib
while read -r path sha; do
    deb=${path##*/}
    fetch "https://archive.ubuntu.com/ubuntu/pool/$path" "$deb" "$sha"
    rm -rf "$BUILD/deb" && mkdir "$BUILD/deb"
    (cd "$BUILD/deb" && ar x "$ROOT/$CACHE/$deb" && tar -xf data.tar.*)
    cp -P "$BUILD"/deb/usr/lib/x86_64-linux-gnu/lib*.so.* "$QTLIB/"
    install -Dm644 "$BUILD/deb/usr/share/doc/${deb%%_*}/copyright" \
        "$APPDIR/usr/share/doc/${deb%%_*}/copyright"
done <<'EOF'
main/libx/libxcb/libxcb-render0_1.14-3ubuntu3_amd64.deb 26d331ed6e1219485dbd6a35b7c9cf552e1470f41bf2158b44a1331405f05250
main/libx/libxcb/libxcb-shape0_1.14-3ubuntu3_amd64.deb 71666977d7aa11877d7af663231cabf4bde60b033947b83358522c6f43873b3d
main/libx/libxcb/libxcb-xkb1_1.14-3ubuntu3_amd64.deb 4cf69af3ff6a60b63f9f6ea6e7d27471114c6bcbcf3f981f7b88f361029e5eb8
main/libx/libxkbcommon/libxkbcommon-x11-0_1.4.0-1_amd64.deb e29c40fab6e0f055218aee4c7e60cd61ea82283229d7ac7ac02e226e92a5b0d5
main/x/xcb-util/libxcb-util1_0.4.0-1build2_amd64.deb 237d51a378b93c1669ff193084ebeb6422fe1e2ea96c2e9a0099eac40992a345
main/x/xcb-util-image/libxcb-image0_0.4.0-2_amd64.deb b52babc3b4f2aa5241cac3a7888ce3b37d25a7f18867cae180e8cd11ec945cb9
main/x/xcb-util-keysyms/libxcb-keysyms1_0.4.0-1build3_amd64.deb 1d62f96a793cc1aa0df860de3f7d83edea2fa461d97e2b3d4d7f7e7a10e55f42
main/x/xcb-util-renderutil/libxcb-render-util0_0.3.9-1build3_amd64.deb f87659a2369430ed2acb1cdae54a06fa9d60727a6545594e213173ddb4377727
main/x/xcb-util-wm/libxcb-icccm4_0.4.1-1.1build2_amd64.deb 4dfe14a0ce681b823b740dabb3de84b3ce0958c9a404af61823b11f64047b0ef
universe/x/xcb-util-cursor/libxcb-cursor0_0.1.1-4ubuntu1_amd64.deb c9b5d1ad4af57397b1bd77e0a92750e34419def134c0282a0836ae9efc07cf64
EOF
rm -rf "$BUILD/deb"

# Replace python-appimage's entry and metadata with podstage's.
rm -f "$APPDIR"/AppRun "$APPDIR"/*.desktop "$APPDIR"/*.png "$APPDIR"/.DirIcon
cat > "$APPDIR/AppRun" <<EOF
#!/bin/sh
# No argument starts the client when the file name contains "client" (the
# host serves it as podstage-client.AppImage) or on SteamOS, else the GUI;
# "client" starts the client, any other argument the CLI ("<AppImage> doctor").
# Nothing is exported: podman, pkexec and xdg-open are host programs and must
# see the host environment. -I keeps the user's site-packages and PYTHON*
# variables out, which would otherwise shadow the bundled PyQt6 or podstage.
# "--tray" starts the GUI: an older AppImage given a tray autostart entry would
# hand it to the CLI and fail silently (only downgrades hit this).
here=\$(dirname "\$(readlink -f "\$0")")
py="\$here/opt/$PY_TAG/bin/$PY_TAG"
if [ \$# -eq 0 ]; then
    name=\${APPIMAGE:-\${ARGV0:-}}
    case \${name##*/} in *client*) exec "\$py" -I -m podstage.client ;; esac
    grep -Eqx 'ID="?steamos"?' /etc/os-release 2>/dev/null && exec "\$py" -I -m podstage.client
    exec "\$py" -I -m podstage.ui.app
fi
[ "\$1" = --tray ] && exec "\$py" -I -m podstage.ui.app "\$@"
[ "\$1" = client ] && { shift; exec "\$py" -I -m podstage.client "\$@"; }
exec "\$py" -I -m podstage.cli "\$@"
EOF
chmod +x "$APPDIR/AppRun"
cp assets/podstage.svg "$APPDIR/podstage.svg"
ln -s podstage.svg "$APPDIR/.DirIcon"
cat > "$APPDIR/podstage.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=podstage
Comment=Headless Steam streaming sandbox manager
Exec=podstage
Icon=podstage
Terminal=false
Categories=Game;Utility;
EOF

# AppStream metadata: podstage's component only, python-appimage ships its
# own (appimagetool reads usr/share/metainfo/*.appdata.xml) and Python's
# desktop entries, which a catalog would list beside podstage. Validated
# here without network, so appimagetool runs with --no-appstream.
METAINFO=io.github.slooock_dev.podstage
rm -f "$APPDIR"/usr/share/metainfo/*.appdata.xml "$APPDIR"/usr/share/metainfo/*.metainfo.xml
rm -f "$APPDIR"/usr/share/metainfo/*.desktop "$APPDIR"/usr/share/applications/*.desktop
mkdir -p "$APPDIR/usr/share/metainfo"
cp "host/$METAINFO.metainfo.xml" "$APPDIR/usr/share/metainfo/$METAINFO.appdata.xml"
if command -v appstreamcli >/dev/null; then
    appstreamcli validate --no-net "$APPDIR/usr/share/metainfo/$METAINFO.appdata.xml" >&2
else
    echo "appstreamcli not found: metainfo not validated" >&2
fi

# --appimage-extract leaves directories 0700. A FUSE mount by the owner
# ignores modes, any mount that enforces them (firejail, loop mount)
# fails with "AppRun: Permission denied".
chmod -R u+rwX,go+rX,go-w "$APPDIR"

rm -f "$OUT"
ARCH=x86_64 "$CACHE/appimagetool.AppImage" --appimage-extract-and-run \
    --no-appstream "$APPDIR" "$OUT" >/dev/null
echo "$OUT"
