# Security

podstage is made for a gaming PC in your own home. Keep it in your network, sign
in only devices you trust, and there is little else to think about. This page
says what podstage takes care of and what it leaves to you.

## Keep it at home

Never forward podstage's ports to the internet, and don't run it in a network
you share with strangers. The web UI speaks plain http, so anyone who can listen
in on your network can read what a device sends, its sign-in included.

At first the web UI answers only on the PC itself. Other devices reach it once
you allow [access from the network](install.md#allow-access-from-the-network).
Moonlight's pairing is the exception: it answers as soon as podstage runs, but
without a PIN that you enter, nobody gets further there.

## Who gets in

| Device | Gets in with | Can then |
|---|---|---|
| podstage client, browser | a code that you create, or a request that you allow | play; manage podstage too, if you let it |
| Moonlight | a PIN that you enter | play |
| any other device in your network | nothing | see the sign-in page and ask for access |

A new device only plays, in the sandboxes you tick when you let it in. It sees
no others. To let it manage podstage as well, pick *Play and manage* there, or
later under Manage → Devices, at your PC. A device can't do that, not even one
that manages.

What somebody plays runs in the Steam account signed in to that sandbox. So give
a guest or a flatmate [a sandbox of their
own](devices.md#give-a-flatmate-their-own-sandbox).

podstage sends a stream only to the address that started or resumed it and takes
input only from there. Your microphone stays off: podstage's client and pages
never record, and Moonlight's microphone finds no open port.

## Access requests

A device without a code can ask to be let in. Your PC and the device then show
the same two-digit number. Compare the numbers, not the names: a device can call
itself anything.

A request you did not expect is best denied, or left to expire after five
minutes. If you never use requests, switch *Allow access requests* off in Setup;
codes keep working.

## What a signed-in device can do

**A device that plays** starts and stops the sandboxes you open to it, streams
them and signs in to Steam there. It changes no settings, games or sandboxes and
lets nobody else in. It cannot close the Steam on your desktop either: when that
is in the way of a session, somebody at the PC has to close it. Setup → *Also for
remote starts, without asking* lets a start from any device close it.

**A device that manages** can do nearly everything you can. It can edit a game,
and with it choose which program runs as your user and which folders that
program may write to. Think of it as somebody with a login to your PC, and keep
it to the one or two devices you really manage podstage from.

- **Lost or sold a device?** Remove it under Manage → Devices, or with `podstage
  web revoke <device>`. Its next request is refused, and a stream it plays ends
  within seconds. If it could manage, a code still open and requests just
  allowed end with it, also your own. Then look through the list for devices you
  don't know, Moonlights included: it may have let some in, and those stay until
  you remove them.
- **Devices from before this version** can still manage. Set those that only
  play to *Play* and check their sandboxes: *All* is still every sandbox.

Some things only work at the PC itself: steps that need your password, the
folders and the write access you give a sandbox, access from the network, the
start at login and quitting podstage.

## The certificate warning

*Play here* needs an encrypted page, because browsers play the stream only
there. Nobody official can vouch for a PC in your living room, so podstage signs
the certificate itself, and your browser asks whether you trust it.

Go on if you are at home and the address in the bar is your PC's. Chrome and
Edge remember that for a week and for every port of the address, Firefox for
good and for this port only.

If the warning comes back sooner for the same address, stop. Another device may be answering at that
address, and it could take over the stream and the Steam that is signed in
there. The one harmless reason is a new certificate: you get one by deleting
`~/.local/share/podstage/host/stream-page.json` and restarting podstage.

## What a game can reach

| A game gets | It does not get |
|---|---|
| the home folder of its sandbox | your own home folder |
| your game library, read-only | write access to it: changes stay in the sandbox |
| the GPU and the session's gamepads | your keyboard, mouse, controllers, cameras, disks and USB devices |
| sound of its own | your PC's sound |
| the internet and your network, as any program on your PC | |

This keeps games out of each other's way and off your desktop. It is not a cage
for malware: a game still runs as your user, so play here what you would also
play on the desktop.

It holds the other way round too: a session's gamepads belong to the session. The
programs on your desktop don't get them, not even a Steam that is running there.

- **You can open more.** Folders you add with `:rw`, game updates written to the
  host library and a Proton prefix shared with the desktop let a game change
  your own files there.
- **Several sandboxes share a small LAN**, so that LAN games find each other. A
  session reaches what the others open on it, as between PCs in one home. Turn
  it off with `podstage config session-lan off`; running sessions leave it at
  their next start.
- **A sandbox holds a Steam login.** Treat its folder like a password: don't
  pass it on, and mind where its backups go.

After the setup nothing in podstage needs root.

## Where the software comes from

Your PC builds the session image itself. Every part is pinned and checked: the
base image, the signed Arch packages of one particular day, and umu-launcher.
The stream server comes ready-made in the AppImage and is built from the sources
in this repository; from a checkout your PC compiles it.

- Security fixes in Arch packages reach you with the next podstage release.
- The checksum beside a release shows that your download is complete. It does
  not prove who made it.

How all of this works in detail: [access](architecture.md#access),
[devices in a session](architecture.md#input-isolation) and
[the image](architecture.md#parts).
