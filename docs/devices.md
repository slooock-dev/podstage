# Connect a device

How a Steam Deck, another Linux PC, a browser, Moonlight or the Android app gets
access to the host, what it may do, and how to limit or remove it. Every way
needs [access from the network](install.md#allow-access-from-the-network) on the
host.

| Device | Way in | Streams with |
|---|---|---|
| Steam Deck, Linux PC | the podstage client, signed in with a code or an access request | its own player |
| Browser (phone, laptop, TV) | a code or an access request | *Play here* in Chrome, Edge or Firefox from 155 on a computer, else Moonlight |
| Moonlight | pairing with a PIN | Moonlight |
| Android | the Android app, signed in like a browser | *Play here* in the app, or Moonlight |

A new device may play, in the sandboxes you tick when you let it in. To manage
podstage from it too, choose *Play and manage* on the host:
[below](#let-a-device-manage).

## Add a device with a code

*Add device* on Manage → Devices asks what the device may open. *Create code*
then shows a one-time code and the host's addresses,
`http://<host>:47800/i/<code>`. Open the address on the new device.

```bash
podstage web invite --sandbox stream-a   # repeat for more; --all-sandboxes for every one
podstage web invite --manage             # the new device may manage podstage too
```

With one sandbox `podstage web invite` takes it; with several it lists them.

A code has 6 characters, is valid 15 minutes and works once. One invite is live
at a time, and five wrong tries void it.

<p align="center">
  <img src="images/web-invite.png" width="49%" alt="Invite page on the new device: install the client or use the browser">
  <img src="images/web-manage-devices.png" width="49%" alt="Devices page: an access request, a web device and a Moonlight device">
</p>

## Install the client on a Steam Deck

Switch to Desktop Mode and open the invite address in a browser. On Linux the
page offers the client first.

- *Install client* downloads `podstage-client_<host>_<port>_<CODE>.AppImage`.
  Make it executable (Dolphin: Properties → Permissions) and start it. Host and
  code are in the file name; a renamed file loses them and asks.
- In a console: `curl -fsSL http://<host>:47800/i/<code>/install.sh | sh`
  places the client and starts it with host and code filled in.

The code is spent once a browser signed in with *Use this browser instead*.
The host serves the client of its own version; a host built from source gets
the package with `podstage web fetch-client` (the release AppImage, checked
against its `.sha256`; [what that proves](security-guide.md#where-the-software-comes-from)).

## Finish the first-run assistant

<p align="center">
  <img src="images/deck-assistant.png" width="60%" alt="First-run assistant: create the Steam shortcut">
</p>

1. **Place the client** in `~/.local/share/podstage-client/`.
2. **Find the host and sign in**: a host found over mDNS or a typed address,
   the code and a device name, *Sign in*; or *Request access*.
3. **Create the Steam shortcut**: Steam closes for a moment, then *podstage* is
   in the library with artwork and its own Steam Input layout. If Steam does
   not close within a minute, `steamos-add-to-steam` adds the shortcut through
   the running Steam, without artwork and layout.
4. *Open the sandboxes*, or switch to Gaming Mode and start *podstage*.

While Steam is closed its keyboard is gone: the assistant has on-screen pads.
Pad A types the focused key, *OK* confirms.

## Sign in without a code

Download the client from `http://<host>:47800/client`, enter the host's address
in the assistant and press *Request access*; a browser does the same on
`/login`. Both sides show a two-digit number.

```bash
podstage web requests     # who asks, with the number
podstage web allow <id> --sandbox stream-a   # or --all-sandboxes, --manage
podstage web deny <id>
```

*Allow …* on the Devices page asks what the device may open. The tray lets it in
directly while there is one sandbox, else it opens the page. Allow only when the
numbers match. One
request waits at a time, for 5 minutes. Setup → *Allow access requests* turns
them off. Details: [security-guide.md](security-guide.md#access-requests).

## Use the client on another Linux PC

The client is made for the Steam Deck; elsewhere the same file runs with these
differences.

- **Start**: without arguments the AppImage is the client under a file name
  that contains `client`; `<AppImage> client [--host HOST] [--code CODE]`
  starts it under any name.
- **Menu entry**: the assistant also writes *podstage client* to the
  application menu.
- **Steam shortcut**: only with Steam in `~/.local/share/Steam` or
  `~/.steam/steam`; skipped with only the Steam flatpak.
- **Trackpad layout**: written for the Deck's controller, ignored by others.

## Play from more than one PC

The podstage client remembers every PC it is signed in at.

1. In the client's menu choose *Other host* and sign in at the second PC, with a
   code or an access request.
2. The start page now lists the sandboxes under the name of their PC, the one
   used last first. A PC that does not answer keeps its name with a line, and
   the others stay usable.
3. The menu has *PCs* from then on: the remembered PCs, those found on the
   network and *Add a PC*. Select a remembered one to remove it from this
   device.

*Stream*, *Sign out of …* and, on a device that manages it, *Update …* in the menu
are for the PC of the selected tile. One stream plays at a time.

*Games* beside *Menu* lists every installed game once, with the PCs that hold
it, and what the Steam accounts there own besides, see
[play.md](play.md#choose-a-game). While the games of a PC are still being read,
the selected game waits for them. The game starts with the session, a Steam game
only on Big Picture; on a PC with an older podstage it is chosen in Steam once
the session is up. Saves stay on each PC; only Steam Cloud syncs them between
PCs.

## Wake a PC that sleeps

Where the podstage client says that a PC does not answer, *Wake up* wakes it:
on the page *Host unreachable*, with several PCs under the name of the PC. The
client waits up to a minute for it and goes on by itself; B ends the wait.

*Wake up* is there once the network card of the PC is armed for it and the client
has been connected to the PC since. To arm it, on the PC:

```bash
nmcli connection show                       # the name of the connection
nmcli connection modify "<name>" 802-3-ethernet.wake-on-lan magic     # cable
nmcli connection modify "<name>" 802-11-wireless.wake-on-wlan magic   # Wi-Fi
nmcli connection up "<name>"
cat /sys/class/net/<interface>/device/power/wakeup                    # enabled
```

- The firmware (BIOS) may have to allow it too: *Wake on LAN*, *Power on by PCI-E*
  or similar on, *ErP* or *Deep sleep* off. A PC that is switched off, not
  asleep, wakes only with that, and not every one does.
- Both have to be in the same network; the packet does not pass a router or a VPN.
- A USB network adapter, a bridge and a bond are not offered.

## Take the devices of another PC over

A new PC with podstage can take over the devices that are signed in at the first
one. Nobody has to sign in the podstage clients again; both PCs stay in their
list. Both PCs need version 0.14 and [access from the
network](install.md#allow-access-from-the-network), the first one also *Allow
access requests*.

1. On the new PC open Manage → Devices. It searches the network once for a few
   seconds; press *Take devices over from …* beside the address of the first PC.
2. Both PCs show the same two-digit number. On the first PC compare it and
   choose *Allow …*: at that PC itself, in the web UI opened there or in a
   terminal. A device that manages it can only deny this.
3. Back on the new PC the devices are listed, all ticked. Go on only if you have
   just allowed it on the PC with the address shown; any other list is not
   yours. Tick the sandboxes each device may open here; with none ticked it opens
   none. One that manages the first PC only plays here unless you tick *May
   manage this PC too*. *Take over*.
4. Each podstage client adds the new PC the next time it runs and reaches both
   PCs. It says once which PC was added and which one offered it.

```bash
podstage web take-over                     # on the new PC: searches, waits, lists, asks, takes all
podstage web take-over 192.168.1.50 --sandbox stream-a
podstage web take-over 192.168.1.50 --sandbox stream-a --manage   # who manages there manages here too
podstage web requests                      # on the first PC
podstage web allow <id>
```

- Behind a firewall the search may find nothing: use the command with the
  address. The page lists eight podstages at most.
- The command shows the address and the devices and asks whether you have just
  allowed this. A script says so with `--yes` and names the address.
- *May manage this PC too* is there at the new PC itself only. Pressed on a
  managing device, every device only plays afterwards. You can [let a device
  manage](#let-a-device-manage) later too.
- Browsers and Moonlight sign in at the new PC anew, with a code or a PIN.
- The invites are valid for 30 days. While some are open the page says how many
  devices have yet to sign in; *Withdraw* ends them. Browsers in the list never
  use theirs.
- *… does not answer* after *Take over*: the invites are taken back. Press it
  again; if the list is gone by then, start over.
- A client that knows the new PC already changes nothing. One that knows 16 PCs
  adds none.
- The devices get the address the new PC had when it asked. If that changes
  before they have signed in there, take them over once more.

What the first PC could do with the invites:
[security-guide.md](security-guide.md#when-one-pc-takes-over-the-devices-of-another).

## Sign in a browser

Open the invite address and choose *Use this browser instead*, or open
`http://<host>:47800/login` and type the code. The browser keeps a cookie for
one year. The browser starts and stops sessions, and plays them where
it can ([play.md](play.md#play-in-a-browser)). The Play view also names the host
and the app to open in Moonlight.

<p align="center">
  <img src="images/web-login.png" width="49%" alt="Sign-in page: code, device name, request access">
  <img src="images/web-play-phone.png" width="24%" alt="Play view on a phone: a tile per sandbox">
</p>

## Pair Moonlight

With access from the network on, add the host in Moonlight by its LAN address;
Moonlight shows a four-digit PIN.
Under Manage → Devices → *Pair Moonlight device* choose the waiting device, tick
its sandboxes and enter its PIN (the tray's entry for the waiting device opens
the page), or:

```bash
podstage device pair                   # who waits: address, name, request
podstage device pair 1234 --request <ID> --sandbox stream-a
```

Without `--request` a terminal asks to confirm the one waiting device.
Check that the address shown with the request is your device's: any device on
the network can ask to pair under the same name.

The host is one Moonlight entry named after `host.name`; its apps are the
sandboxes. The service must run: it answers pairing and launches. A launch that
needs a decision fails, with the sandbox's Steam open on the host for example:
[play.md](play.md#answer-the-questions-before-a-start). On the host itself use
the LAN address too: over `127.0.0.1` packets are lost. Renaming a sandbox gives
its app a new id in Moonlight.

## Use the Android app

A WebView app with *Play here* (the stream inside the app) and *Open in
Moonlight*. It is built from source, needs Android 8.0 or newer and signs in
like a browser: [android.md](android.md).

## Give a flatmate their own sandbox

Your own Deck keeps *Play and manage*. The flatmate's device gets one sandbox
and sees nothing else of the host.

1. Let the device in as above and leave *Play* selected.
2. Tick *New sandbox for this device* and name it; tick nothing else. The
   sandbox gets the defaults of *New sandbox*.
3. On their device the flatmate opens the sandbox and signs in to their own
   Steam account. Installed games come from your library without a download
   ([sandboxes.md](sandboxes.md)).

For their second device tick the same sandbox: the list shows who has it
already, for example *also: tablet*. Both share one session and take turns:
disconnect on one, continue on the other. Either of them can also stop it. While
one plays, the other can ask to [watch or play
along](play.md#watch-or-play-along).

## Let a device manage

| Right | The device can |
|---|---|
| Play | start, stop and stream the sandboxes it may open, and sign in to Steam there |
| Play and manage | also change settings, games, sandboxes and devices, and [update podstage](maintain.md#update-the-host) there |

The host offers both when you allow a request or create a code, and later under
Manage → Devices → *Rights …*, or:

```bash
podstage device right tablet manage
podstage device right tablet play
```

Letting a device manage works on the host only. A managing device allows,
invites and pairs others for playing, and can take the right away. A Moonlight
always plays only. A device you set to *Play* keeps its sandboxes, *All*
included, until you [limit it](#limit-a-device-to-sandboxes).

## Limit a device to sandboxes

Manage → Devices → *Sandboxes …* per device, or:

```bash
podstage device list
podstage device allow tablet --sandbox stream-a --sandbox stream-b
podstage device allow tablet --all
```

A device that plays sees and opens only these. A new sandbox opens for the
devices set to *All*, not for the others. One that manages can change its own
list, so there it only keeps the Play view short.

## Remove a device

Manage → Devices → *Remove*, or `podstage web revoke <id|name>` for a web
device and `podstage device remove <name>` for any. It applies to the next
request and ends a stream of the device; a Moonlight device has to pair again.
The Moonlights that a playing device paired are removed with it, those of a
managing one stay: remove them too if they were on the same device.

When a managing device goes, is set to *Play* or gets fewer sandboxes, a code
still open and allowed requests nobody picked up end too, also your own. Create
a new code then.

Removing the client's files from the device:
[maintain.md](maintain.md#remove-the-client).

## See what the client changes

| Path | What |
|---|---|
| `~/.local/share/podstage-client/` | `podstage.AppImage`, `podstage.AppImage.prev` (the previous version), `launch.sh` (the shortcut's target) |
| `~/.config/podstage-client/client.json` | hosts with their device tokens, certificate hashes and the address that wakes each (mode 0600), per-sandbox choices, stream settings per host |
| `~/.local/share/applications/podstage-client.desktop` | the menu entry, off SteamOS only |
| `~/.local/share/Steam/userdata/<id>/config/shortcuts.vdf` | the *podstage* entry, per Steam account; the first write keeps the original as `shortcuts.vdf.podstage-backup` |
| `…/userdata/<id>/config/grid/` | the shortcut's artwork |
| `~/.local/share/Steam/controller_base/templates/controller_neptune_podstage.vdf` | Valve's *Gamepad with Mouse Trackpad* with the right trackpad click as a left click |
| `…/steamapps/common/Steam Controller Configs/<account>/config/configset_controller_neptune.vdf` | the *podstage* entry naming that template; original kept as `.podstage-backup` |

Other shortcuts and layouts stay byte-identical. A layout you made for the
*podstage* shortcut is kept; the client then only notes that the right trackpad
should be *As mouse*.

## See also

- [play.md](play.md)
- [security-guide.md](security-guide.md#what-a-signed-in-device-can-do)
- [troubleshooting.md](troubleshooting.md#client)
