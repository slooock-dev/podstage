# Client

The podstage client is a Linux app with Steam integration, made for the
Steam Deck: your sandboxes as tiles in Gaming Mode, one press starts the
session on the host and connects Moonlight. This page covers installing it,
what it changes on the device, updates, other Linux PCs and removal.

## Install

On the host, create an invite: *Add device* on the desktop app's Setup page
or in the tray, Manage → Devices in the browser, or `podstage web invite`.
On the Deck, switch to Desktop Mode and open the invite URL in a browser. On
Linux the page offers the client first:

- **Install client** downloads
  `podstage-client_<host>_<port>_<CODE>.AppImage`. Make it executable
  (Dolphin: Properties → Permissions) and start it. The client reads host
  and code from its file name; a renamed file loses them and asks.
- **In a console**: `curl -fSsL http://<host>:47800/i/<code>/install.sh | sh`
  places the client and starts it with host and code filled in. For a code
  that expired or was used the script prints that and exits with 1.

The code works once: signed in with *Use this browser instead*, it is spent
for the client. Once the client is signed in to that host, later starts of
the downloaded file skip the prefill.

A browser already signed in to the host downloads the client from Manage →
Devices (*Download client*), named the same way; its code signs the client
in as that browser's device instead of adding one.

**Without a code**: download the client from `http://<host>:47800/client`
(*Add device* names the address), enter the host's address in the
assistant and press *Request access*. Client and host show a two-digit
number; allow the request on the host only when both match (desktop app
dialog, tray message or Devices page, Manage → Devices, `podstage web
allow <id>`). See [security.md](security.md#access-requests).

The host serves the client of its own version. Without a client package (a
pipx or source install without a build) the page says so; `podstage web
fetch-client` downloads the release AppImage and its `.sha256` from GitHub
and verifies it.

## The first-run assistant

<p align="center">
  <img src="images/deck-assistant.png" width="70%" alt="First-run assistant">
</p>

1. **Place the client** in `~/.local/share/podstage-client/`; off SteamOS
   also a menu entry ([Other Linux PCs](#other-linux-pcs)).
2. **Host**: pick a host found over mDNS or type its address, enter the code
   and a device name, *Sign in*; or *Request access* where the host takes
   requests. It comes before Moonlight: the code lasts 15 minutes, a
   Moonlight download can take longer.
3. **Moonlight**: found, or installed as the Flathub flatpak
   `com.moonlight_stream.Moonlight` for this user. A failed install shows
   flatpak's last line.
4. **Steam shortcut**: closes Steam for a moment (it rewrites its files on
   exit) and adds a *podstage* shortcut with artwork, plus its Steam Input
   layout. If Steam does not close within a minute, `steamos-add-to-steam`
   adds it through the running Steam, without artwork and layout.
5. **Done**: switch to Gaming Mode and start *podstage* from the library.
   Leave a stream with L1+R1+Select+Start.

Text input comes from on-screen pads in the assistant; Steam's keyboard is
gone while Steam is closed. Pad A types the focused key, *OK* confirms; on a
keyboard, Return confirms once something was typed. Ctrl+V and the context
menu paste; a pasted URL leaves its host and port in the address field.

## What it changes on the device

| Path | What |
|---|---|
| `~/.local/share/podstage-client/` | `podstage.AppImage`, `podstage.AppImage.prev` (the previous version), `launch.sh` (the shortcut's target) |
| `~/.config/podstage-client/client.json` | host, device token (mode 0600), per-sandbox choices |
| `~/.local/share/applications/podstage-client.desktop` | the menu entry, off SteamOS only (its icon is `icon.png` in the client's dir) |
| `~/.local/share/Steam/userdata/<id>/config/shortcuts.vdf` | the *podstage* entry, per Steam account; the first write keeps the original as `shortcuts.vdf.podstage-backup` |
| `…/userdata/<id>/config/grid/` | the shortcut's artwork |
| `~/.local/share/Steam/controller_base/templates/controller_neptune_podstage.vdf` | Valve's *Gamepad with Mouse Trackpad* with the right trackpad click as a left click |
| `…/steamapps/common/Steam Controller Configs/<account>/config/configset_controller_neptune.vdf` | the *podstage* entry naming that template; original kept as `.podstage-backup` |
| user flatpak | Moonlight, when it was missing |

Other shortcuts and layouts stay byte-identical. A layout you made for the
*podstage* shortcut in Steam is kept; the client then only notes that the
right trackpad should be *As mouse*.

## Playing

<p align="center">
  <img src="images/deck-tiles.png" width="49%" alt="A tile per sandbox">
  <img src="images/deck-session.png" width="49%" alt="A running session">
</p>

A tile per sandbox; A opens it, *Connect* starts the session if needed and
then the stream. The first connect pairs Moonlight: the client hands the PIN
to the host itself, you confirm Moonlight's success dialog with A. Holding
Y stops the session; L1+R1+Select+Start leaves the stream, the session
keeps running. The client asks the same questions as the web Play view, including
*Start without the taken-over games* for a sandbox with taken-over games.

- **Steam login**: a sandbox without a Steam login offers *Steam login*,
  Big Picture's sign-in over the stream. Once Steam reports the login, the
  client ends that stream, the host restarts the sandbox as a regular
  session with the library provisioned, and the client connects to it.
- **Desktop Steam**: when a start would close the desktop Steam, the client
  asks; *Always close* answers it for every later start or login from the
  client or the web (on the host's Setup page: *Also for remote starts,
  without asking*).
- **First start**: Steam updates itself in a new sandbox and draws nothing
  for minutes. The client shows *Steam is getting ready*, waits for the
  first frame and connects once more by itself.

**Pointer mode** is a per-sandbox choice on the session screen:

- *Games*: a relative mouse, what games expect.
- *Desktop*: Moonlight's absolute mouse; taps and trackpad clicks hit
  windows. Moonlight warns at every connect that games may misbehave, and
  mouse-look breaks. Suggested for a sandbox whose game starts the Mod
  Organizer 2 window.

**Backend** (sunshine or moonshine) switches on the session screen too and
applies at the next start; it is locked while the sandbox's session runs.
Pairings are per backend: the next connect pairs Moonlight again.

The menu (≡) shows host, device and version, and offers *Other host*,
*Sign out* (the host keeps the device until it is revoked) and *Quit*, plus
*Update to <version>* while the host offers another client version.

## Updates and rollback

<p align="center">
  <img src="images/deck-update.png" width="49%" alt="Update offer">
  <img src="images/deck-unreachable.png" width="49%" alt="Host unreachable">
</p>

When the host runs another version, the client offers its package: *Update
now* or *Later*. *Later* holds until the client restarts; meanwhile the menu
offers *Update to <version>*. A host with another API level requires the
update. Every version whose check failed or that was rolled back stays
blocked: neither the prompt nor the menu offers it again. The download must match the
host's size and sha256 and report the expected version before it replaces
the client. The previous one stays as `podstage.AppImage.prev`; if the new
client does not come up, the next start through the shortcut rolls back to
it.

## Other Linux PCs

The client is tested on the Steam Deck. On another Linux PC the same code
runs with these differences:

- **Start**: the downloaded `podstage-client_*.AppImage` starts the client:
  without arguments AppRun picks the client for a file name that contains
  `client`, on SteamOS for any name, else the desktop app. `<AppImage>
  client` starts the client under any name.
- **Menu entry**: the assistant's first step also writes *podstage client*
  to the application menu (`~/.local/share/applications/podstage-client.desktop`,
  icon in `~/.local/share/podstage-client/`). It starts `launch.sh`, so
  updates and rollback apply. Once set up, starting the downloaded file
  again shows the tiles and replaces the placed client with it.
- **Moonlight**: the flatpak or a `moonlight` on `PATH`; the assistant
  installs the flatpak only where `flatpak` exists.
- **Host search** needs `avahi-browse`; without it, type the address.
- **Steam shortcut**: only with Steam in `~/.local/share/Steam` or
  `~/.steam/steam`. With only the Steam flatpak the step is skipped: its
  sandbox cannot run `launch.sh`. Without any Steam the step reports no
  Steam account and the assistant stops there; host and token are saved by
  then, and the menu entry starts the client. The `steamos-add-to-steam`
  fallback works where it is installed.
- **Trackpad layout**: the shortcut step writes it too, but it is the Deck's
  controller layout (`neptune`); other controllers ignore it.

## Removal

1. In Steam, remove the *podstage* shortcut (or put
   `shortcuts.vdf.podstage-backup` back while Steam is closed).
2. Delete `~/.local/share/podstage-client/`,
   `~/.config/podstage-client/` and, off SteamOS, the menu entry
   `~/.local/share/applications/podstage-client.desktop`.
3. Optional: `controller_base/templates/controller_neptune_podstage.vdf`,
   and Moonlight (`flatpak uninstall com.moonlight_stream.Moonlight`).
4. On the host: `podstage web revoke <device>`.

## See also

- [web.md](web.md)
- [games.md](games.md#touch-and-trackpad-on-a-deck)
- [troubleshooting.md](troubleshooting.md#client)
