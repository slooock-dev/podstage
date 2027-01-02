# First stream on a Steam Deck

One pass from an empty host to a game running on a Steam Deck, in order, with
what you see and do at each step. The example host is `podstage` at
`192.168.1.50`, the Deck is named `steamdeck`; each step links to the page with
the details.

## On the host

### 1. Get the AppImage and start it

Download `podstage-<version>-x86_64.AppImage` from the
[latest release](https://github.com/slooock-dev/podstage/releases/latest).

```bash
chmod +x podstage-*-x86_64.AppImage
./podstage-*-x86_64.AppImage
```

A tray icon appears and the browser opens the web UI at
`http://127.0.0.1:47800`, on the Setup page, without a sign-in. Requirements:
[install.md](install.md#check-the-requirements); checking the download:
[install.md](install.md#install-the-appimage).

### 2. Allow access from the network

In the card *Access from the network*, Setup asks *Allow devices in your
network to reach podstage?* Answer *Yes*. The service now starts at login and
listens at `http://192.168.1.50:47800` for signed-in devices; with firewalld
or ufw the port opens in step 3. Before the answer the web UI answers on the
host only.

### 3. Pass the setup checks

*Preflight checks* lists what needs attention first and folds the passed checks
into one line. Press *Fix all*: the root fixes (the udev rules for gamepads,
the firewall ports) run behind one password prompt, the rest without one.

<p align="center">
  <img src="images/web-manage-setup-fix.png" width="70%" alt="Setup page: failed checks, warnings and Fix all">
</p>

A row that stays red or amber has its own fix button or names what to install.
Details: [install.md](install.md#pass-the-setup-checks).

### 4. Build the session image

Press *Build image*. It downloads the packages of the image and takes some
minutes, once per version. Then the `image` check is green, the line above the
list reads *All set* (*Ready, n warning(s).* while a warning is left) and a
notification says *Ready to stream*.

### 5. Look at the standard sandbox

Manage → Sandboxes shows `sandbox-steam`, your first virtual gaming PC, without
a Steam login yet. It is enough for one person; more sandboxes come later
([sandboxes.md](sandboxes.md#create-a-sandbox)). The Steam login happens on the
Deck in step 9.

### 6. Add games

Installed Steam games of the host are in every sandbox by themselves. For games
outside Steam: Manage → Games → *Add games …*, tick what the desktop Steam,
Heroic, Lutris or a folder scan offer, and add them. Details:
[games.md](games.md#add-from-a-source).
This step can wait until after the first stream.

### 7. Create the invite

Manage → Devices → *Add device* → *Create code*. *Play* and the only sandbox are
selected, which is all the Deck needs. The page shows a 6-character code and
`http://192.168.1.50:47800/i/<code>`, valid 15 minutes, for one device.

## On the Steam Deck

### 8. Install the client in Desktop Mode

Switch to Desktop Mode (Steam button → Power → *Switch to Desktop*) and open
the invite address in the browser. Press *Install client*, make the downloaded
file executable (Dolphin: Properties → Permissions) and start it.

<p align="center">
  <img src="images/web-invite.png" width="60%" alt="Invite page on the Deck: Install client">
</p>

The assistant takes four steps: it places the client, signs in (host and code
come from the file name, the device name is `steamdeck`: press *Sign in*),
closes Steam for a moment and adds the *podstage* shortcut with artwork and
its own Steam Input layout, then offers *Open the sandboxes*. Details:
[devices.md](devices.md#finish-the-first-run-assistant).

Without a code: download the client from `http://192.168.1.50:47800/client`,
type the host's address and press *Request access*. The Deck and the host's
Devices page show the same two-digit number; press *Allow* there.

**Moonlight instead of the client**: add `192.168.1.50` in Moonlight and type
the four-digit PIN it shows into Manage → Devices → *Pair Moonlight device*,
after choosing the request with the Deck's address.
For the Steam login, open the invite address of step 7 in a browser and choose
*Use this browser instead*. In its Play view pick `sandbox-steam`, *Sign in
over the stream*, open the app `sandbox-steam` in Moonlight, sign in to Steam,
and press *Finish sign-in* in the Play view. From then on opening the app
starts the session. Moonlight has its own stream settings and its own way to
leave a stream ([devices.md](devices.md#pair-moonlight)).

### 9. Sign in to Steam through the stream

Return to Gaming Mode and start *podstage* from the library (Non-Steam). The
client shows a tile per sandbox.

<p align="center">
  <img src="images/deck-tiles.png" width="60%" alt="podstage client in Gaming Mode: a tile per sandbox">
</p>

Open `sandbox-steam` and press *Steam login*. A start that needs a decision
asks first, for example when its Steam is open on the host's screen
([play.md](play.md#answer-the-questions-before-a-start)). The stream shows Big
Picture's sign-in: scan the QR code with the Steam Mobile App or type the
account. Steam updates itself first in a new sandbox, which takes minutes. Once
you are signed in, the client ends that stream by itself and connects to the
regular session with your library.

### 10. Play

Big Picture starts with the first connection, in the Deck's display mode. Pick
a game as on any Steam machine. Hold Select for two seconds to press the Steam
(Guide) button of the session, or choose
[another button](play.md#choose-the-steam-button) for it.

On later visits open the tile: the session screen shows *Start*, or *Connect*
while the session still runs. Details: [play.md](play.md#start-a-session).

### 11. Adjust the stream

Menu (≡) → *Stream* on the tile screen: resolution, frame rate, bitrate and
whether it drops on a bad network, codec, audio and V-Sync, kept per host and
applied from the next connection. All *Automatic* is the Deck's own mode at
22 Mbit/s (27 at 90 Hz). Details:
[play.md](play.md#change-the-stream-settings).

### 12. Leave the stream and stop

Hold Select+Start+L1+R1 for one second for the overlay.

<p align="center">
  <img src="images/deck-overlay.png" width="60%" alt="Overlay in the stream: Disconnect, Hide stats, End session">
</p>

- *Disconnect* returns to the client; the session and the game keep running,
  and *Continue playing* goes back in.
- *End session* (hold Y), here or on the session screen, stops the session
  with its game.
- From the host: Manage → Sessions → *Stop*, or *Stop* in the tray.

A disconnected session stays for 10 minutes without a device, then Big Picture
and the game end ([play.md](play.md#disconnect-resume-end)).

## See also

- [troubleshooting.md](troubleshooting.md): no input, no picture, a stuttering stream
- [sandboxes.md](sandboxes.md#run-several-sessions): a second person at the same time
- [maintain.md](maintain.md): start at login, updates
