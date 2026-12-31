# Play

How to start a session from the podstage client, a browser or Moonlight, what
the stream offers while it runs, and how it ends. The device is connected as in
[devices.md](devices.md).

## Start a session

**podstage client**: a tile per sandbox. A opens it; *Start* starts the session
and its stream, *Connect* joins a running one, *Steam login* shows for a sandbox
without a Steam login.

<p align="center">
  <img src="images/deck-tiles.png" width="49%" alt="podstage client: a tile per sandbox with its state">
  <img src="images/deck-session.png" width="49%" alt="podstage client: a running session with Connect, Pointer and Surface">
</p>

**Browser**: the Play view has the same tiles for a gamepad, touch or mouse.
Opening one starts the session or shows the running one with its game, FPS,
load and preview, and names the host and app to open in Moonlight. The top bar
switches between Play and Manage.

<p align="center">
  <img src="images/web-play-tiles.png" width="49%" alt="Play view: sandbox tiles">
  <img src="images/web-play-session.png" width="49%" alt="Play view: a running session">
</p>

*Play here* on the session screen plays the stream in the browser itself, see
[below](#play-in-a-browser).

**Moonlight**: open the app named like the sandbox; the launch starts the
session. **CLI**: `podstage session start <sandbox>`. The tray has *Start* too.

Big Picture starts when the first client connects, in that client's display
mode. Steam's first start in a new sandbox takes minutes.

## Play in a browser

*Play here* opens the stream in a new tab of Chrome, Edge or Firefox (from
version 155) on a computer and starts the session if it does not run. In the
Android app it plays inside the app ([android.md](android.md#use)). Safari
cannot play it.

1. Press *Play here* with mouse, keyboard or touch: a browser opens no tab for a
   gamepad.
2. The first time the browser warns about the certificate, which the host signed
   itself. Go on: *Advanced*, then *Proceed* in Chrome and Firefox, *Continue*
   in Edge. Chrome and Edge ask again after a week. What you accept:
   [security.md](security.md#the-certificate-warning).
3. Click the picture for sound and the mouse.

| Keys | |
|---|---|
| Ctrl+Alt+Shift+X | fullscreen on or off |
| Ctrl+Alt+Shift+Z | frees the mouse |
| Ctrl+Alt+Shift+S | statistics |
| Ctrl+Alt+Shift+Q | leaves the stream, the session stays |

The top edge of the picture shows the bar with fullscreen, statistics, an
on-screen controller and *Disconnect*. In fullscreen Chrome and Edge give Esc,
Alt+Tab and Ctrl+W to the stream (hold Esc to leave); outside of it, and in
Firefox always, the browser and the desktop keep them. Gamepads work as in the
web UI: press a button once so that the browser shows the pad to the page.

The stream runs at the display's resolution and refresh rate, up to 240 Hz. A
browser that insists on https for every address turns the web UI's address into
the stream page's: allow http for the host there.

A session takes the page only at the addresses, the web port and the access
from the network the host had when it started: restart it after a change.

## Answer the questions before a start

A start that needs a decision asks on its own screen, in the client and in the
web UI alike; `podstage session start` takes the answer as a flag.

| Question | Answers | Flag |
|---|---|---|
| The desktop Steam would be closed | *Close desktop Steam and start*, *Always close* | `--close-desktop-steam`, `--always-close-desktop-steam` |
| A game of the sandbox runs on the desktop (host lock) | *Start anyway*: that game runs without save sync | `--force` |
| A game runs in the desktop's prefix and the desktop uses it, or its Steam has the same account | *Start without the taken-over games* | `--leave-out-taken-over` |
| The sandbox's Steam is open on the host's screen | *Close the sandbox Steam and start* | `--close-sandbox-steam` |
| The sandbox's resolution is `ask` | a mode | `--resolution WxH@R` |

Only a device gets the first question, and only when the session runs Steam: a
start on the host closes the desktop Steam without asking, unless Setup → *Close
the desktop Steam when a session starts* is off. *Always close* answers it for
every later start from a device (Setup: *Also for remote starts, without
asking*). A device that only plays is offered neither: somebody at the PC closes
the desktop Steam, or that setting does.

Moonlight cannot show these questions: a launch that needs an answer fails there.
Start the session in the web UI first, or for the desktop Steam turn on *Also
for remote starts, without asking*.

## Sign in to Steam over the stream

A sandbox without a Steam login offers *Steam login* (client) or *Sign in over
the stream* (Play view, shown in Moonlight): Big Picture's sign-in, by QR code
through the Steam Mobile App or the on-screen keyboard. Once you are signed in,
the client ends that stream, the host restarts the sandbox as a regular session
with the library provisioned, and the client connects to it. In the Play view
press *Finish sign-in* for that restart. From the CLI:
`podstage sandbox login <sandbox>`, then stop and start the session.

## Use the overlay in the stream

In the podstage client, hold Select+Start+L1+R1 for one second, or press
Ctrl+Alt+Shift+M: *Disconnect* (the session keeps running and you are back in
the client), *Show stats* / *Hide stats*, *End session* (hold Y).
The first seconds of every stream show the combination for your input.

<p align="center">
  <img src="images/deck-overlay.png" width="60%" alt="Overlay in the stream: Disconnect, stats, End session">
</p>

Hold Select/Back for two seconds to press Guide, which opens the Steam menu
(`host.guide_hold_ms`, 0 disables). Moonlight has its own quit combination;
the Android app's bar is in [android.md](android.md#use).

## Set the pointer mode

*Pointer* on the client's session screen, per sandbox:

- *Games*: a relative mouse, what games expect.
- *Desktop*: an absolute mouse; taps and trackpad clicks hit windows, mouse-look
  breaks. For a game that starts with a launcher window.

With Moonlight on a Deck: *Optimize mouse for remote desktop instead of games*
on, and the right trackpad of the Moonlight shortcut *As mouse*.

With `host.mouse_keyboard` off, a session started afterwards drops every
client's mouse and keyboard, and the client shows *Pointer* disabled with the
reason. `podstage-play` then leaves the pointer free; the overlay shortcuts
still work. A running session keeps its value; the client and the Sessions page
say when it differs from the setting.

## Use the controls of a Steam Deck

In Gaming Mode, *Steam Input* of the *podstage* shortcut decides what of the
Deck's controller reaches a session (the shortcut's gear → *Properties* →
*Controller*). On, as Steam sets it, the client gets Steam's virtual Xbox pad
and the mouse of the shortcut's layout. *Disable Steam Input* there hands the
client the controller itself from its next start, and your layout of the
shortcut no longer applies. A running session keeps the pad it has, so start the
session anew too:

| Control | Session on Steam Big Picture | Session on podstage's launcher |
|---|---|---|
| Pad | a Steam Controller | an Xbox pad |
| Right trackpad | with *Pointer: Games* the session's Steam has it, with *Desktop* it is the mouse | the mouse |
| Left trackpad, gyro | the session's Steam has them | no effect |
| Back buttons | the session's Steam has them | no effect: an Xbox pad has none |

As the mouse, a press on the trackpad is a left click. What the session's Steam
has follows the controller layout of the game in the session. For a left click in
a game's launcher window set *Pointer* to *Desktop*.

The Steam and Quick Access buttons always belong to the Deck; hold Select for
the session's Steam menu. While the Deck's Steam menu, Quick Access or keyboard
is open, the session gets nothing from the controller. In Desktop Mode the
trackpads stay the desktop's mouse.

PlayStation and Switch controllers send their gyro, and PlayStation ones their
touchpad, wherever the client reads them without Steam Input.

## Change the stream settings

Client menu (≡) → *Stream*, kept on the device per host, applied from the next
connection.

<p align="center">
  <img src="images/deck-stream-settings.png" width="60%" alt="Stream settings of the client">
</p>

| Setting | Values |
|---|---|
| Resolution | *Automatic (from the device)*, 720p, 800p, 1080p, 1440p, 4K |
| Frame rate | *Automatic (from the device)*, 30, 60, 90, 120 |
| Bitrate | *Automatic* (Moonlight's default for the mode) or 1 to 150 Mbit/s |
| Codec | *Automatic*, H.264, HEVC, AV1: only codecs the device decodes and the host encoded in its last stream. A stored codec outside that set is kept, and the screen shows the one used instead |
| Audio | Stereo, 5.1, 7.1 |
| V-Sync | off or on: no tearing, up to one refresh more latency |

A session that already runs keeps its mode. A sandbox with a fixed resolution
(`dynamic_resolution = false`) ignores the client's.

A stream still running (or waiting in its grace) keeps its mode and codec: the
client connects in that codec and says so, or, where the device cannot decode
it, asks for the session to be ended. Moonlight reports a resume in another
codec only as a failed connection.

## Pick Big Picture or the podstage surface

*Surface* on the session screen, in the Play view and on the Sessions page
(`podstage session start --surface bigpicture|podstage`); locked while the
session runs. The choice is stored for the sandbox, so a device needs the
[right to manage](devices.md#let-a-device-manage) for it. The podstage surface is a launcher with the sandbox's non-Steam
games; a sandbox without Steam always shows it.

<p align="center">
  <img src="images/launcher-home.png" width="60%" alt="podstage surface: recently played and all games">
</p>

- A starts a game, hold Y shows its details, Start opens the menu: *Resolve
  save conflicts*, volume in 5 % steps, *About*, *End session*.
- Over a running game, Guide (hold Select) shows *Back to the game*, *Menu* and
  *End game* on a hold.
- In a sandbox without Steam, a game set to Valve's own Proton (the default
  included) is marked *needs Big Picture* and does not start.

## Disconnect, resume, end

- **Disconnect** (overlay, or quitting Moonlight's stream) keeps the session.
  Any permitted device resumes it within `disconnect_grace_min` minutes (10,
  *Keep without client* on the Sessions page). A browser is the exception: it
  joins only a stream a browser started and that neither Moonlight nor the
  podstage client has resumed since. One device streams a session at a time: a
  second one is refused while the first is connected.
- **After the grace** Big Picture and the game end. A session that a Moonlight
  launch started stops; one started from the client, the web UI, the tray or
  the CLI stays and starts Big Picture again with the next connection.
- **End**: hold Y in the client or the Play view, *Stop* on the Sessions page
  or in the tray, `podstage session stop <sandbox>`. A stop ends an open game
  and syncs its saves.

While a device streams, podstage holds off automatic sleep. On KDE Plasma and
GNOME it asks the desktop: the screen may still turn off, and suspending by
hand, the power key and the lid still work. Without either desktop it takes a
logind `idle` lock, which logind's own `IdleAction` honours; whether another
desktop or idle daemon does is up to it.

The session screen shows fps, bitrate, round trip and loss, and names the part
that cannot keep up: see [troubleshooting.md](troubleshooting.md#stream-quality).

## See also

- [sandboxes.md](sandboxes.md): several sessions, the Sessions page
- [games.md](games.md)
- [first-stream-on-a-deck.md](first-stream-on-a-deck.md)
