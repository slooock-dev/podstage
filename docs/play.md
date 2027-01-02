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
  <img src="images/deck-session.png" width="49%" alt="podstage client: a running session with Connect and Surface">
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

## Choose a game

*Games* on the podstage client's start page, or X there, opens one list of the
games of every PC the client is signed in at. With a single PC it is there once
one of its sandboxes is signed in to Steam.

<p align="center">
  <img src="images/deck-games.png" width="49%" alt="Games in the client: each with its source and size, one with an update waiting">
  <img src="images/deck-install.png" width="49%" alt="Install a game in the client: one being installed">
</p>

- *Installed*: each game with where it comes from: *Steam*, *Heroic*, *Lutris*,
  or *Own* for one added by hand, from a folder or from a shortcut of the
  desktop's Steam. A starts the stream in a sandbox that shows the game and asks
  where several do. When the stream ends, the list shows again. *Update
  waiting* is [as fresh as Steam's last start](games.md#install-steam-games-without-a-session)
  there.
- *Waiting* or *Running now*: what Steam installs, updates or removes while
  nobody plays. A cancels an order after a question, or tries a failed one again.

*Install a game*, or Y, opens a page with what the signed-in accounts own
besides, and with the free space. A says what the game takes and installs it
after a question. The page stays open, and the game's row says whether it waits,
how far it is or why it failed; A there cancels it or tries it again.

X on an installed Steam game opens its page: update or remove it, choose the
sandboxes that show it, and start it with a session. A game of the desktop's
Steam is never removed there, and updated only by
[a sandbox that may](games.md#update-games-of-the-desktops-steam-without-a-session). Left and Right go by a
page; L1 and R1 jump from section to section and, in a long one, from letter to
letter. Orders and both pages are for a device that manages the PC; one that
only plays sees the installed games it may open.

## Go straight into a game

A game chosen in the podstage client's list starts with the session, on Big
Picture as soon as Steam is up. A session that already runs on Big Picture gets
the game as well, unless one runs in it: then the client says which, and the
stream opens as it is.

A session on Big Picture that a device started for a game ends with it, and the
client shows its list again. That is a few seconds after the game, or once Steam
says that the upload of its saves ended, two minutes after the game at the
latest. The session stays when another game runs or starts by then, when a
device brought another game into it, and when it was started without a game.

A sandbox can also start with a game of its own, see
[sandboxes.md](sandboxes.md#change-a-sandbox). One that is not installed or not
shown there is left out, with a line in the start's progress.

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
   [security-guide.md](security-guide.md#the-certificate-warning).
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

The desktop Steam stays open unless Setup → *Close the desktop Steam when a
session starts* is on; it is off in a new install. With it on, a start on the
host closes the desktop Steam without asking, and only a device gets the first
question, only when the session runs Steam. *Always close* answers it for every
later start from a device (Setup: *Also for remote starts, without asking*). A
device that only plays is offered neither: somebody at the PC closes the desktop
Steam, or that setting does.

Moonlight cannot show these questions: a launch that needs an answer fails there.
Start the session in the web UI first. For the desktop Steam, turn on *Also for
remote starts, without asking*, or leave it open.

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
The first seconds of every stream show the combination for your input. If the
stream was bad for some seconds, a line in the overlay says whether the network,
this device or the PC holds it up, and what helps
([details](troubleshooting.md#stream-quality)).

<p align="center">
  <img src="images/deck-overlay.png" width="60%" alt="Overlay in the stream: Disconnect, stats, End session">
</p>

With a keyboard, Ctrl+Alt+Shift+V types the text of your clipboard into the
session: a password, a code, a chat line. It presses no Enter at the end and
leaves a text above 4096 bytes alone. Only what you paste leaves the device, and
nothing is copied back. Moonlight on a PC has the same shortcut.

Hold Select/Back for two seconds to open the Steam menu: Steam gets one short
press of Guide, however long you go on holding. The podstage client sets this
[on the device](#choose-the-steam-button), for Moonlight and the browser it is
`host.guide_hold_ms` on the PC (0 disables). Moonlight has its own quit
combination; the Android app's bar is in [android.md](android.md#use).

## Watch or play along

While somebody plays a sandbox from the podstage client, the session page of it
on a second device offers *Watch* and *Play along* below *Connect*. Both need
the podstage client on both devices and the right to open that sandbox.

1. Press *Watch* for picture and sound, or *Play along* to send your gamepads
   too.
2. The person who plays sees who asks in the picture and answers in the overlay:
   *Let it in* or *Refuse*. The menu opens on *Disconnect* as always, so no
   button meant for the game answers. Without an answer the question ends after
   45 seconds.

| | Watch | Play along |
|---|---|---|
| picture and sound | yes | yes |
| gamepads | no | up to three, as further pads |
| mouse, keyboard, touch | no | no |
| Steam button, quick access, *End session* | no | no |

Your own second device asks as well. A yes holds until another device plays, a
*Refuse* until you connect again. A yes to *Play along* covers *Watch*, a yes to
*Watch* does not cover the gamepads. One second device fits in at a time. Its picture has at most the size,
the frame rate and the bitrate of the one who plays.

While it is there, its name stands in the corner of the picture and the overlay
of the one who plays has *Disconnect the second device*. After that it has to ask
again. It also ends when another device or a browser takes the session over,
when the session ends, when the device loses the right to the sandbox, and 30
seconds after the one who plays left. The client says which it was. The Play
view, the Sessions page and `podstage session status` name the second device
while it is there.

What the other person gets to see and reach:
[security-guide.md](security-guide.md#a-second-device-in-a-session).

## Set the pointer mode

Client menu (≡) → *Pointer*, kept on the device for every session:

- *Automatic*: from the first movement of a mouse on, the client shows the
  session's cursor itself. While the cursor shows, it is where your mouse is;
  once a game hides it, the mouse is captured for mouse-look. Without a mouse,
  or with a host older than the client, it is *Games*.
- *Games*: a relative mouse, what games expect.
- *Desktop*: an absolute mouse; taps and trackpad clicks hit windows, mouse-look
  breaks. For a game that starts with a launcher window.

With Moonlight on a Deck: *Optimize mouse for remote desktop instead of games*
on, and the right trackpad of the Moonlight shortcut *As mouse*.

## Choose the controller

Client menu (≡) → *Controller* → *Sent as*, kept on the device for every pad and
session, from the next connection on, in a running session too:

- *Automatic*: each pad is what it is, a Steam Deck's as
  [below](#use-the-controls-of-a-steam-deck).
- *Xbox*: an Xbox pad, for a game that knows no other. It has no gyro, touchpad
  or back buttons.
- *PlayStation*: a DualSense, with the gyro of a pad that has one.

Sent as *Xbox* or *PlayStation*, a Deck with Steam Input off moves the mouse with
its right trackpad, on Steam Big Picture too. The left one has no effect. A session that an older
podstage started keeps its pad until its next start.

## Choose the Steam button

Client menu (≡) → *Controller*, kept on the device for every pad and session.
*Set the Steam button* takes one button or up to four held together, once you
let go. *Opens Steam* says when: *At a press*, *After a hold* (0.5 to 5 seconds),
*When pressed twice* or *Never*. *Default* goes back to Select held for two
seconds. The first seconds of a stream name your button.

- *At a press* and *When pressed twice*: Steam gets the button for as long as you
  hold yours, so your button plus A is the Steam button plus A, and a long press
  opens the power menu.
- *After a hold*: once the time is over, Steam gets one short press and opens its
  menu, however long you go on holding.
- A press that was not meant reaches the game once that is sure, so it comes
  late: after your release, or 0.4 seconds with *When pressed twice*. A single
  button with *At a press* never reaches the game.
- With another button, or none, Select held stays Select in your stream. An older
  host keeps its own rule beside yours, and the page says so; a session that
  runs since before the host's update keeps it until its next start.
- Select+Start+L1+R1, a Deck's Steam and Quick Access buttons and a pad's Guide
  button cannot be taken. A Deck's back buttons reach the client with Steam
  Input off ([below](#use-the-controls-of-a-steam-deck)).

With `host.mouse_keyboard` off, a session started afterwards drops every
client's mouse and keyboard, and the client's session screen says so.
`podstage-play` then leaves the pointer free in every mode; the overlay
shortcuts still work. A running session keeps its value; the client and the Sessions page
say when it differs from the setting.

## Use the controls of a Steam Deck

In Gaming Mode, *Steam Input* of the *podstage* shortcut decides what of the
Deck's controller reaches a session (the shortcut's gear → *Properties* →
*Controller*). On, as Steam sets it, the client gets Steam's virtual Xbox pad
and the mouse of the shortcut's layout. *Disable Steam Input* there hands the
client the controller itself from its next start, and your layout of the
shortcut no longer applies. With *Sent as: Automatic*
([above](#choose-the-controller)) a session then has:

| Control | Session on Steam Big Picture | Session on podstage's launcher |
|---|---|---|
| Pad | a Steam Controller | an Xbox pad |
| Right trackpad | the session's Steam has it, with *Pointer: Desktop* it is the mouse | the mouse |
| Left trackpad, gyro | the session's Steam has them | no effect |
| Back buttons | the session's Steam has them | no effect: an Xbox pad has none |

As the mouse, a press on the trackpad is a left click. What the session's Steam
has follows the controller layout of the game in the session. For a left click in
a game's launcher window set *Pointer* to *Desktop*.

The Steam and Quick Access buttons always belong to the Deck; hold Select, or
press [your own button](#choose-the-steam-button), for the session's Steam menu.
While the Deck's Steam menu, Quick Access or keyboard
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
| Bitrate | *Automatic* (22 Mbit/s at 1280x800, 40 at 1080p, 60 at 1440p, 80 at 4K, each at 60 fps) or 1 to 150 Mbit/s |
| Lower the picture on a bad network | on by default: the host lowers the bitrate while packets get lost or pile up on the way, and raises it again up to *Bitrate*. Off, the bitrate holds. Needs version 0.14 on the host; an older one keeps the bitrate |
| Codec | *Automatic* (AV1 where both graphics cards have it, else HEVC, else H.264), H.264, HEVC, AV1: only codecs the device decodes and the host encoded in its last stream. A stored codec outside that set is kept, and the screen shows the one used instead |
| HDR | only where the PC offers it and this screen has HDR on: *Off* by default, or *Automatic*, see [below](#stream-hdr) |
| Audio | Stereo, 5.1, 7.1 |
| V-Sync | off or on: no tearing, up to one refresh more latency |

A session that already runs keeps its mode. A sandbox with a fixed resolution
(`dynamic_resolution = false`) ignores the client's.

A stream still running (or waiting in its grace) keeps its mode, *Bitrate* and
codec: the client connects in that codec and says so. It also keeps its sound,
and its HDR from the first stream of the session to its end: without HDR, the
client connects without and says so. A device that cannot decode the codec, does
not show the HDR of an HDR session or asks for another sound cannot take the
stream over. The client then offers *Restart the session*: after a question that
names the running game, it ends the session and starts it again with what this
device needs. The game ends, and progress it has not saved is lost. A device
that may not open the sandbox only gets the reason. Moonlight reports all of
this only as a failed connection. Its own automatic codec is HEVC where the
device decodes it, the podstage client's is AV1: to go on in Moonlight, set AV1
there, or HEVC in the client before the session starts.

### Stream HDR

Experimental. The picture then goes out in 10 bit with HDR10 (PQ, BT.2020), and
a 64-bit game can turn its HDR option on.

1. On the PC: Setup → Experimental features → *HDR stream*, or
   `podstage experimental enable hdr`. It counts for sessions started from then
   on.
2. On this device: turn HDR on in the desktop's display settings.
3. Client menu (≡) → *Stream* → *HDR*: *Automatic*. The row shows only once 1
   and 2 hold.
4. Start a session.

The stats line of the overlay ends with *HDR* while the picture is HDR, and with
*10 bit* while the session shows SDR in the HDR stream, as Steam's own screens
are. Without either the stream is plain SDR.

| Screen, graphics card | State |
|---|---|
| Wayland desktop with NVIDIA | tested with KDE Plasma |
| Wayland desktop with AMD or Intel | not tested; the client tries it before it asks for HDR |
| Steam Deck OLED in Gaming Mode, any X11 desktop | no HDR: the row does not show |

The client asks for HDR only in AV1 or HEVC, and only after the graphics card
has decoded a 10-bit test picture and the screen has taken an HDR output; else
the stream is SDR as without the setting. With *Codec: H.264* it is always SDR.

A session is HDR or not from its first stream to its end. Every device can take
over, *Watch* or *Play along* in one without HDR, and sees it without: end it and
start it from the device with HDR to have HDR. One with HDR is for devices with
HDR: any other gets the question *Restart the session*, or cannot join a player
there. Moonlight needs the HDR setting of the running session either way. A
change of the device's screen does not change a running stream.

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
- Over a running game, the Steam button (hold Select, unless you chose
  [another](#choose-the-steam-button)) shows *Back to the game*, *Menu* and
  *End game* on a hold.
- In a sandbox without Steam, a game set to Valve's own Proton (the default
  included) is marked *needs Big Picture* and does not start.

## Disconnect, resume, end

- **Disconnect** (overlay, or quitting Moonlight's stream) keeps the session.
  Any permitted device resumes it within `disconnect_grace_min` minutes (10,
  *Keep without client* on the Sessions page). A browser is the exception: it
  joins only a stream a browser started and that neither Moonlight nor the
  podstage client has resumed since. One device plays a session at a time: a
  second one is refused while the first is connected, or joins it
  [beside that one](#watch-or-play-along).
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
