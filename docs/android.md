# Android app (experimental)

`clients/android/` is a small Android app: the host's web UI
([play.md](play.md)) in a WebView, plus two things: *Play here* streams inside
the app, without the certificate warning a browser shows, and *Open in
Moonlight* starts the stream in Moonlight for Android. It is a build for
experienced users: not in CI, not in the release, no store, no self-update.
Without it, Play and Manage work the same in the phone's browser. It runs on
Android 8.0 (API 26) or newer.

- [Build](#build)
- [Install](#install)
- [Use](#use)
- [Limits](#limits)

## Build

Needs a JDK 17 or newer and the Android SDK command-line tools with
`platform-tools`, `platforms;android-37.0` and `build-tools;37.0.0` (licenses
accepted with `sdkmanager --licenses`). The SDK is looked up in
`$ANDROID_HOME`, default `~/Android/Sdk`. Gradle comes through the wrapper in
`clients/android/`.

```bash
tools/build_apk.sh
```

Output: `dist/podstage-android.apk`. On an immutable host, keep the JDK in a
container such as a toolbox or distrobox and run the script there;
`PS_DISTROBOX=<name> tools/build_apk.sh` enters that distrobox by itself.

The first run creates the signing key `~/.config/podstage/android-keystore.jks`
and its password file `android-keystore.pass` next to it, both 0600 and outside
the repo. Keep both: Android installs an update only over an APK signed with
the same key; a new key needs an uninstall first, which drops the app's sign-in.

## Install

```bash
adb install -r dist/podstage-android.apk
```

For *Open in Moonlight* also install Moonlight for Android (`com.limelight`).
Google's developer verification (as of 2026-12) leaves an ADB install of a
self-built APK exempt.

## Use

1. The first start asks for the host: `http://<host>:47800`, or an invite link
   (*Add device* on the host), which opens the sign-in directly. Android 17 then
   asks for access to devices on the local network; without it the host stays
   unreachable.
2. Sign in with the invite code as in a browser
   ([devices.md](devices.md#sign-in-a-browser)). The cookie keeps the app signed
   in.
3. For Moonlight, pair once: add the host in Moonlight, which shows a PIN, and
   type the PIN into Play (*Pair Moonlight device*) for the request with the
   device's address.
4. With the session running, Play shows *Open in Moonlight*: Moonlight starts
   the app named after the sandbox on that host.

*Play here* starts the session if it does not run and streams it in the app,
without Moonlight and without pairing, at the screen's size and the refresh rate
of its display mode. It needs a recent Android System WebView
(WebTransport and a video decoder) and UDP from the device to the host. A tap on
the top edge, or system back, shows the stream's bar (touch mode, on-screen
controller, statistics, disconnect); a second back leaves. Leaving keeps the
session running; stop it from Play. Stereo sound, no microphone, no HDR.

System back acts like B on a gamepad: it leaves a field, closes a dialog,
returns from a session to the tiles; on the tiles and in Manage it closes the
app. *Change host* sits on the app icon's long-press menu and in the *Host not
reachable* dialog.

## Limits

- No automatic pairing with Moonlight: the PIN is typed by hand.
- Moonlight finds the host by the name it learned when the host was added and
  the app in its cached app list. A host Moonlight does not know, or renamed
  since, ends in "PC not found"; a host not paired in "PC not paired"; a host
  Moonlight cannot reach in "Computer is offline"; an app list Moonlight never
  loaded (it loads it after a pairing) in "Provided App is not valid".
- Only `com.limelight`: forks under another package name are not started.
- Plain http on the LAN, as in the browser. The WebView loads only the host it
  was given; links to other origins open in the browser, and only pages of the
  host see the bridge to Moonlight.

## See also

- [devices.md](devices.md)
- [play.md](play.md)
- [security-guide.md](security-guide.md)
