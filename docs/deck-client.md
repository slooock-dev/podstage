# Deck client

The podstage client puts your sandboxes on a Steam Deck as tiles in Gaming
Mode: one press starts the session on the host and connects Moonlight. This
page covers installing it, what it changes on the Deck, updates and removal.

## Install

On the host, create an invite: `podstage web invite`, *Add device* on the
desktop app's Setup page, or Manage → Devices. On the Deck, switch to Desktop
Mode and open the invite URL in a browser. The page offers two ways:

- **Install client** downloads `podstage.AppImage`. Make it executable
  (Dolphin: Properties → Permissions) and start it.
- **In a console**: `curl -fsSL http://<host>:47800/i/<code>/install.sh | sh`
  places the client and starts it with host and code filled in.

The host serves the client of its own version. Without a client package (a
pipx or source install without a build) the page says so; `podstage web
fetch-client` downloads the release AppImage and its `.sha256` from GitHub
and verifies it.

## The first-run assistant

<p align="center">
  <img src="images/deck-assistant.png" width="70%" alt="First-run assistant">
</p>

1. **Place the client** in `~/.local/share/podstage-client/`.
2. **Moonlight**: found, or installed as the Flathub flatpak
   `com.moonlight_stream.Moonlight` for this user.
3. **Host**: pick a host found over mDNS or type its address, enter the code
   and a device name, *Sign in*.
4. **Steam shortcut**: closes Steam for a moment (it rewrites its files on
   exit) and adds a *podstage* shortcut with artwork, plus its Steam Input
   layout. If Steam does not close within a minute, `steamos-add-to-steam`
   adds it through the running Steam, without artwork and layout.
5. **Done**: switch to Gaming Mode and start *podstage* from the library.

Text input comes from on-screen pads in the assistant; Steam's keyboard is
gone while Steam is closed.

## What it changes on the Deck

| Path | What |
|---|---|
| `~/.local/share/podstage-client/` | `podstage.AppImage`, `podstage.AppImage.prev` (the previous version), `launch.sh` (the shortcut's target) |
| `~/.config/podstage-client/client.json` | host, device token (mode 0600), per-sandbox choices |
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
Y stops the session. The client asks the same questions as the web Play
view, including *Start without the taken-over games* for a sandbox with
taken-over games.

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
*Sign out* (the host keeps the device until it is revoked) and *Quit*.

## Updates and rollback

<p align="center">
  <img src="images/deck-update.png" width="49%" alt="Update offer">
  <img src="images/deck-unreachable.png" width="49%" alt="Host unreachable">
</p>

When the host runs another version, the client offers its package: *Update
now* or *Later*. A version you postponed is not offered again; a host with
another API level requires the update. The download must match the host's
size and sha256 and report the expected version before it replaces the
client. The previous one stays as `podstage.AppImage.prev`; if the new
client does not come up, the next start through the shortcut rolls back to
it.

## Removal

1. In Steam, remove the *podstage* shortcut (or put
   `shortcuts.vdf.podstage-backup` back while Steam is closed).
2. Delete `~/.local/share/podstage-client/` and
   `~/.config/podstage-client/`.
3. Optional: `controller_base/templates/controller_neptune_podstage.vdf`,
   and Moonlight (`flatpak uninstall com.moonlight_stream.Moonlight`).
4. On the host: `podstage web revoke <device>`.

## See also

- [web.md](web.md)
- [games.md](games.md#touch-and-trackpad-on-a-deck)
- [troubleshooting.md](troubleshooting.md#deck-client)
