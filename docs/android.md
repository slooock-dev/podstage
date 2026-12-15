# Android client (experimental)

`clients/android/` is a small Android app: the host's [web UI](web.md) in a
WebView, plus the one thing a browser on Android cannot do, *Open in
Moonlight*, which starts the stream in Moonlight for Android. It is a build
for experienced users: not in CI, not in the release, no store, no
self-update. Without it, Play and Manage work the same in the phone's
browser, only without that button.

- [Build](#build)
- [Install](#install)
- [Use](#use)
- [Limits](#limits)

## Build

Needs a JDK 17 or newer and the Android SDK command-line tools with
`platform-tools`, `platforms;android-37.0` and `build-tools;37.0.0`
(licenses accepted with `sdkmanager --licenses`). The SDK is looked up in
`$ANDROID_HOME`, default `~/Android/Sdk`. Gradle comes through the wrapper
in `clients/android/`.

```bash
tools/build_apk.sh
```

Output: `dist/podstage-android.apk`. On an immutable host, keep the JDK in
a container such as a toolbox or distrobox and run the script there;
`PS_DISTROBOX=<name> tools/build_apk.sh` enters that distrobox by itself.

The first run creates the signing key `~/.config/podstage/android-keystore.jks`
and its password file `android-keystore.pass` next to it, both 0600 and
outside the repo. Keep both: Android installs an update only over an APK
signed with the same key; a new key needs an uninstall first, which drops
the app's sign-in.

## Install

```bash
adb install -r dist/podstage-android.apk
```

and Moonlight for Android (`com.limelight`) from the Play Store or its
GitHub releases. Google's developer verification (as of 2026-12) leaves an ADB install of a
self-built APK exempt; enforcement started on 2026-09-30 in four countries
and is planned globally for 2027, and installing without ADB then goes
through Android's "advanced flow" (developer options and a 24 h wait).

## Use

1. The first start asks for the host: `http://<host>:47800`, or an invite
   link from `podstage web invite`, which opens the sign-in directly.
   Android 17 then asks for access to devices on the local network; without
   it the host stays unreachable.
2. Sign in with the invite code as in a browser ([web.md](web.md#devices)).
   The cookie keeps the app signed in.
3. Pair Moonlight once: add the host in Moonlight, which shows a PIN, and
   type the PIN into Play (*Pair a device*).
4. With the session running, Play shows *Open in Moonlight*: Moonlight starts
   the stream of `Steam Big Picture` on that host.

System back acts like B on a gamepad: it leaves a field, closes a dialog,
returns from a session to the tiles; on the tiles and in Manage it closes
the app. *Change host* sits on
the app icon's long-press menu and in the *Host not reachable* dialog.

## Limits

- No automatic pairing: Moonlight for Android has no command line, the PIN
  is typed by hand.
- Moonlight finds the host by the name it learned when the host was added
  and the app in its cached app list. A host Moonlight does not know, or a
  stream name changed since, ends in Moonlight's "PC not found"; a host not
  paired in "PC not paired"; a host Moonlight cannot reach in "Computer is
  offline"; an app list Moonlight never loaded (it loads it after a pairing)
  in "Provided App is not valid".
- Only `com.limelight`: forks under another package name (Artemis) are not
  started.
- Plain http on the LAN, as in the browser. The WebView loads only the host
  it was given; links to other origins open in the browser, and only pages
  of the host see the bridge to Moonlight.
