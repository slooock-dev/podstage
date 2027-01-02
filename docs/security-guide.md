# Security

podstage is made for a gaming PC in your own home. Keep it in your network, sign
in only devices you trust, and there is little else to think about. This page
says what podstage takes care of and what it leaves to you.

## Keep it at home

Never forward podstage's ports to the internet, and don't run it in a network
you share with strangers. Not everything podstage sends is encrypted:

| Who talks to your PC | Encrypted |
|---|---|
| the podstage client: sign-in, sandboxes, starts, previews, its updates | yes, from version 0.14 on both sides |
| a browser with the web UI, the Android app | no: anyone who can listen in on your network can read what the device sends, its sign-in included |
| a stream to the podstage client | picture, sound and input: yes, from version 0.14 on both sides; before that, and while a session runs on the [session image](maintain.md#update-the-host) of an older version, somebody who listens in can watch the picture |
| the stream of *Play here* in a browser | yes |
| a stream to Moonlight | input: yes; picture and sound where that Moonlight asks for it |

The podstage client remembers your PC at its first contact and accepts only that
one from then on. What it cannot protect you from:

- **The first contact is a matter of trust.** Somebody who already sits between
  the two at that moment could pass for your PC. Signing out, removing the PC and
  signing in at another address of it begin with a first contact again.
- **An invite link is not encrypted.** Its code crosses the network readable,
  with the page and with the installer it leads to. *Request access* in the
  client, or typing the code there, keeps it hidden.
- **Something in between can block the encryption** before the client knows your
  PC. It then works unencrypted, as before version 0.14, and tries again at its
  next start. The client's menu shows `http://` before the address of such a PC.
  A stream counts as unencrypted then as well: its key crosses the network
  readable.
- **A stream is arranged in the open.** Before the picture comes, the two agree
  on its size, codec and ports unencrypted. That names no sign-in and no key, but
  somebody who listens in sees that you play, and how much data flows.
- **Something in between can remove the request for encryption** from that
  exchange. With version 0.14 on both sides and in the session image such a
  stream does not start: no picture, sound or button goes out. When the client
  names this as the reason, find out what sits in your network. Moonlight and
  older clients don't notice it.
- **Somebody in between can make the picture worse**, by holding its packets
  back. While *Lower the picture on a bad network* is on, the client tells your PC
  which packets came, encrypted like a button press: nobody can forge that, but
  fewer packets then also mean a lower bitrate until they come again.
- **The sound is encrypted, but not protected against changes.** Somebody in
  between cannot listen to it, but could garble it. A changed picture or input is
  thrown away.
- **A device signed in before version 0.14** sent its sign-in unencrypted until
  then. If that worries you, remove the device and sign it in again.

At first the web UI answers only on the PC itself. Other devices reach it once
you allow [access from the network](install.md#allow-access-from-the-network).
Moonlight's pairing answers from then on too, but without a PIN that you enter,
nobody gets further there. While a Moonlight device is paired it keeps
answering, also after you switch the access off: remove the device to end that.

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

## When one PC takes over the devices of another

A new PC can [take over the devices](devices.md#take-the-devices-of-another-pc-over)
signed in at your first one. Somebody at the first PC has to allow it there; a
device that manages it can only deny it. The new PC then learns the names of the
devices and what each may do, never their sign-ins. It makes an invite for each,
and the first PC hands every device its own over the encrypted connection.

- **The search shows whatever announces itself.** Any device in your network can
  appear there as a podstage of any name, allow its own request and send a list
  it made up; taken over, a device of that list may play on your new PC, and
  manage it where you tick that. Compare the address with that of your first PC,
  and go on only if you have just allowed the request there yourself.
- **The first PC could use the invites itself** until the devices have picked
  them up, and so could whoever reads its files as your user. An invite with
  *May manage this PC too* lets in one that manages, so tick it only where you
  need it. Take devices over only from a PC you trust as much as the new one.
- **The two PCs meet for the first time.** Their connection is encrypted, but
  neither knows the other yet. The number tells your request from another one
  that waits; it does not show that nobody sits in between, who could pass the
  number on, get the list of devices and use the invites. Compare the address in
  the question with that of the new PC, and do this in your own network only.
- **Each invite works once, for 30 days.** Afterwards the list under Manage →
  Devices on the new PC shows who came. Look for a device you don't know, and
  press *Withdraw* when no other one is to come. Browsers are in the list and
  never use theirs, so the invite of a browser stays good for all 30 days: take
  browsers out of the list or press *Withdraw*.
- **Each PC keeps its own list afterwards.** Removing a device at one PC, or
  letting it only play there, changes nothing at the other. An invite it has read
  before still works at the new PC. For a lost device remove it at both and press
  *Withdraw* at the new one.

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
  web revoke <device>`, at every PC it is signed in at. Its next request is
  refused, and a stream it plays ends within seconds. If it could manage, a code
  still open and requests just allowed end with it, also your own. Then look
  through the list for devices you don't know, Moonlights included: it may have
  let some in, and those stay until you remove them.
- **Devices signed in before version 0.12** can still manage. Set those that only
  play to *Play* and check their sandboxes: *All* is still every sandbox.

**Every device signed in with the podstage client**, one that only plays too,
learns the hardware (MAC) address of the PC's network card when that card may
wake the PC, and can wake it. Any device in your network can find that address
out and do the same, and *Wake up* sends it into every network the device is in,
a VPN or somebody else's Wi-Fi included.

Some things only work at the PC itself: steps that need your password, the
folders and the write access you give a sandbox, access from the network, the
start at login and quitting podstage.

### A second device in a session

A device you let open a sandbox can ask to join while another one plays there.
It gets in only if the person who plays says yes in the picture. podstage asks
for every device, also for your own second one.

- **A watcher sees and hears everything in the session**, not only the game:
  Steam's chat and friends, the library, a store page with your account name,
  and what you type there. Nobody can join during *Steam login*.
- **Playing along reaches whatever a gamepad reaches**: the game, and while Big
  Picture is on the screen also its menus, the store and the settings of the
  signed-in account. The Steam button, the quick access button and the Select
  hold of that device open nothing, so Steam does not come up over your game from
  there. Say yes only to somebody you would hand your controller.
- **You see it the whole time**: the name stands in the picture, and *Disconnect
  the second device* in the overlay ends it at once. The name is the one in your
  device list, not one that device sends.
- **Its stream is encrypted too**: picture, sound and input, with keys of its
  own and the limits named above. A device that does not ask for that gets no
  stream.
- **It ends with its right**: a device you remove, or limit to other sandboxes,
  is out within seconds.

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
`~/.local/share/podstage/host/stream-page.json` and restarting podstage. The
podstage clients then ask, too.

## This PC identifies itself differently

The podstage client asks this when another certificate answers at the address of
a PC it knows. It has sent nothing there yet. *Trust it* is right if you set up
podstage anew on that PC or deleted the file named above. podstage also makes a
new certificate when a restored backup left that file readable for other users,
and when the PC's clock ran years ahead. Its log then says
`made the stream page's certificate`. If none of this is the case, choose
*Cancel*: another device answers at that address, and it would get this device's
sign-in.

*This PC no longer answers over the encrypted connection* is as serious. Sign in
again only if you put an older podstage there yourself: the new sign-in goes out
unencrypted. Otherwise another device may be answering, or something in between
lets only http through. The client does not go back to http by itself.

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

One part can come from elsewhere: on a server whose NVIDIA driver has no graphics
libraries, podstage downloads NVIDIA's installer from `download.nvidia.com`, once
you agreed, and again after a driver update. It is checked against the checksum
NVIDIA puts beside it, which comes from the same server. The installer never runs
on your PC itself: it unpacks in a container that has no network and sees one
folder.

- Security fixes in Arch packages reach you with the next podstage release.
- **Who made a release** is not proven. podstage trusts GitHub, the encrypted
  connection to it and the maintainer's account there. Whoever takes that account
  over can hand out a false update, and everybody who presses the button gets it,
  as does everybody who downloads it by hand or with `podstage web fetch-client`.
  It runs as your user and reaches your files.
- **The checksum** beside the AppImage lies on the same page. It shows that your
  download is complete and undamaged, not who made it.
- **An update by button** needs your press, or that of a device that manages this
  PC. podstage asks its own release page only; no setting and no variable names
  another. It takes only a release that is higher than itself and the one you
  were shown, starts nothing of it before the checksum fits, and puts it in place
  only if it says that it is that version. That stops a damaged file and an old
  one under a new number, not a forged one. A device that only plays can neither
  look for an update nor start it.
- **The podstage client** takes its updates from your own PC, not from the
  internet: over the encrypted connection, from the certificate it remembered,
  and with the checksum your PC names. It trusts the PC it streams from.

How all of this works in detail: [access](architecture.md#access),
[gamepads and device nodes in a session](architecture.md#input-isolation),
[a second device](architecture.md#a-session) and
[the image](architecture.md#parts).
