#!/usr/bin/env bash
# Build the experimental Android client (clients/android) as a signed
# release APK in dist/. Not part of CI or the release.
#
# From the host it re-enters itself in the distrobox "fedora" (PS_DISTROBOX
# names another, PS_DISTROBOX= builds on the host); inside any container,
# or without distrobox installed, it builds in place. Needs a JDK 17 or newer and the Android SDK at $ANDROID_HOME
# (default ~/Android/Sdk) with the platform and build-tools the project
# names, see docs/android.md.
#
# The first run creates the signing key outside the repo, next to its
# password file (both 0600). Android installs an update only with the same
# key: a lost or new key needs an uninstall first, which drops the app's
# sign-in.
set -euo pipefail

BOX=${PS_DISTROBOX-fedora}
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

if [ -n "$BOX" ] && [ ! -e /run/.containerenv ] && [ ! -e /.dockerenv ]; then
    if command -v distrobox >/dev/null; then
        exec distrobox enter "$BOX" -- "$ROOT/tools/build_apk.sh" "$@"
    fi
    echo "build_apk: no distrobox, building on this host (PS_DISTROBOX= skips this note)"
fi

export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
if [ ! -d "$ANDROID_HOME/platforms" ]; then
    echo "build_apk: no Android SDK at $ANDROID_HOME (see docs/android.md)" >&2
    exit 1
fi
if ! command -v java >/dev/null || ! command -v keytool >/dev/null; then
    echo "build_apk: java and keytool not found, install a JDK 17 or newer" >&2
    exit 1
fi

KEYDIR=${XDG_CONFIG_HOME:-$HOME/.config}/podstage
KEYSTORE=$KEYDIR/android-keystore.jks
PASSFILE=$KEYDIR/android-keystore.pass
ALIAS=podstage

if [ ! -f "$KEYSTORE" ]; then
    mkdir -p "$KEYDIR"
    # Both files are created 0600: a keytool interrupted after writing
    # leaves no readable key behind.
    (
        umask 077
        head -c 24 /dev/urandom | base64 > "$PASSFILE"
        PS_STOREPASS=$(cat "$PASSFILE") keytool -genkeypair -keystore "$KEYSTORE" \
            -storetype PKCS12 -storepass:env PS_STOREPASS -alias "$ALIAS" \
            -keyalg RSA -keysize 3072 -validity 10000 -dname "CN=podstage local build"
    )
    echo "build_apk: new signing key $KEYSTORE"
fi
# Without it Gradle gets an empty password and reports a tampered keystore.
if [ ! -r "$PASSFILE" ]; then
    echo "build_apk: $KEYSTORE exists but $PASSFILE is missing" >&2
    exit 1
fi
STOREPASS=$(cat "$PASSFILE")

cd "$ROOT/clients/android"
# Through the environment, not -P: the password stays off the command line.
ORG_GRADLE_PROJECT_podstageKeystore=$KEYSTORE \
ORG_GRADLE_PROJECT_podstageKeyAlias=$ALIAS \
ORG_GRADLE_PROJECT_podstageStorePassword=$STOREPASS \
    ./gradlew --no-daemon --console=plain assembleRelease

mkdir -p "$ROOT/dist"
OUT=$ROOT/dist/podstage-android.apk
cp app/build/outputs/apk/release/app-release.apk "$OUT"
echo "APK: $OUT"
echo "install: adb install -r $OUT"
