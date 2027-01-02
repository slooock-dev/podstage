# Maintain

Day-to-day upkeep of the host and the client: the tray and its notifications,
the start at login, updates with their rollback, and removal. The first setup
is in [install.md](install.md).

## Read the tray

The tray icon is the service's face on the host. Its mark has three states:

<p align="center">
  <img src="images/tray-states.png" width="60%" alt="Tray mark: plain while idle, a dot while a session runs, a ring when something waits">
</p>

- **Ring**: a device asks for access, a Moonlight pairing waits for its PIN,
  the session image is missing or could not be built, or a setup check fails.
- **Menu**, top to bottom: a line per session with device, game, fps and
  Mbit/s (a click opens its tab), the host's CPU, GPU and VRAM load, setup
  problems, *Allow device '…'* and, per Moonlight waiting for its PIN, its
  address and name with *enter pairing PIN …*,
  *Start* with the sandboxes that do not run, *Stop* per session, *Open
  podstage*, *Add device …*, *Start at login*, *Quit*.
- *Quit* while a session runs opens a dialog: *Stop the sessions and quit*.
- Setup → *Load in the tray* shows the load line *Always*, *While the window is
  open* or *Off*.

KDE Plasma may put the icon in the tray's overflow; pin it there. GNOME has no
tray without the AppIndicator extension. An entry that needs an answer opens
the web UI on its page; the menu itself never asks.

## Switch the notifications

Setup → *Notifications*, on by default (`app.notifications`). The tray tells
once per event: a device asking for access with its number, a pairing waiting,
a device starting to stream, a stream dropping while its session keeps
running, a session that ended on its own, a start that failed, a setup check
that newly fails, an image build that failed and the image being ready. A click
on a notice opens its page in the web UI, where the desktop passes clicks on.
Per sandbox, stream starts and drops are each told once a minute; a start after
a told drop is told anyway. A failed start from the tray is reported with notifications off
too.

## Start podstage at login

Setup → *At login* → *Start podstage in the tray*, the tray's *Start at login*,
or:

```bash
podstage desktop autostart tray     # off: do nothing at login
podstage desktop status             # menu entry and login start
```

It enables the user unit `podstage.service`, which is enabled as well while
access from the network is on. For a start before anyone logs in, also run
`loginctl enable-linger`.

## Keep the menu entry and the file in place

- Setup → *Show in the distribution's application menu*
  (`podstage desktop menu on|off`).
- Setup → *Keep the AppImage in ~/Applications* moves the file there; a running
  session keeps streaming.
- The menu entry and the unit name the AppImage file. After replacing the
  file, start the new one once: it moves both to itself. A file deleted before
  that leaves entries that start nothing; `podstage desktop refresh` (the fix
  of the `desktop entries` check) repairs them.

## Update the host

Setup → *Check for updates*. podstage looks for a release only at this press and
never installs one by itself.

**By button**: *Update to <version>* downloads the release from GitHub, compares
it with its checksum ([what that proves](security-guide.md#where-the-software-comes-from)),
asks it whether it is the version you saw and can read your settings and devices,
and restarts podstage as it, while no session runs. The new file lies beside the
old one as `podstage-<version>-x86_64.AppImage`; unit, menu entry and login start
move to it. On a device that manages the PC, the podstage client has the same in
its menu, *Update this PC*, once it is itself of the PC's version. Signed-in
devices stay signed in.

- **The new version does not start**: if it gives no answer within two minutes,
  the version before comes back by itself, with its settings and devices. Setup
  says so and offers that version no more; a later one it does.
- **The power goes out meanwhile**: the PC starts the version before, or the new
  one if that had answered already.
- **The disk is full**: the version before runs again. Until there is room, Setup
  says that the PC prepares the version, and settings the new one had changed
  come back only then.
- ***Back to <version>*** starts the version before again, with the settings and
  devices of now. It is there while that AppImage is: the next update deletes
  it, so one is kept at most. A second instance (`PODSTAGE_INSTANCE`) needs an
  AppImage of its own for that reason.

**By hand**: where there is no button, Setup says why: the release does not hold
all its files yet, podstage runs from a source tree or from another copy than
its service, or it may not write into its folder, or everybody may. Then *Open
release page* and replace the AppImage; AppImageUpdate or Gear Lever update the
file in place. Start it once: the unit moves to the new file and restarts once
no start, stop or job runs, and running sessions stay up.

**The session image**: when the update needs a new one, the service builds it by
itself as soon as no session runs or starts, at a low share of CPU and disk.
That can download more than 1 GB; Setup → *Build the session image after an
update* (`app.build_image`) turns it off, and *Build image* then does it. Until
it is there, sessions start from the image before, unless that one is too old
for this podstage: then the `image` check fails. A failed build is not repeated
by itself: the tray tells of it, the `image` check says why, and *Build image*
tries again. A first install builds nothing before you say so.

**Way back**: *Back to <version>*, or delete this AppImage and start the one
before: it takes the service over only once the newer file is gone. Its session
image is kept as `:previous` and is in use again at once, without a build. One
image is kept, so this goes one version back; an older one builds its image
again. podstage 0.12 and older do not look for the kept image and ask for *Build
image*.

**Way back to 0.11**: it does not read a device list with a device that only
plays, and then no device gets in. Remove those devices first, or set them to
manage (`podstage device list`, `podstage device right <name> manage`), and
leave no code open: under 0.11 it lets a device in that manages.

## Update the client

<p align="center">
  <img src="images/deck-update.png" width="49%" alt="Update offer in the client">
</p>

When the host runs another version, the client offers its package: *Update now*
or *Later*; the menu then keeps *Update to <version>*. A host with another API
level requires the update. The download must match the host's size and sha256
and report the expected version before it replaces the client.

A client signed in at several PCs offers only a version higher than its own,
from the PC with the highest, and requires none. A 0.12 client knows only the PC
used last and drops the others, and what it remembered of your PC's certificate,
from `client.json` when it saves.

**Rollback**: the previous client stays as `podstage.AppImage.prev`. If the new
one does not come up, the next start through the Steam shortcut rolls back to
it, and that version stays blocked.

## Remove the client

1. In Steam, remove the *podstage* shortcut (or put
   `shortcuts.vdf.podstage-backup` back while Steam is closed).
2. Delete `~/.local/share/podstage-client/`, `~/.config/podstage-client/` and,
   off SteamOS, `~/.local/share/applications/podstage-client.desktop`.
3. Optional: `controller_base/templates/controller_neptune_podstage.vdf`.
4. On the host: `podstage web revoke <device>`.

The full list of its files: [devices.md](devices.md#see-what-the-client-changes).

## Uninstall the host

Setup → *Remove podstage*, or `podstage uninstall`, detects and removes what
setup created: udev rules, firewall ports, the session images, the user unit,
data, configuration, the desktop entries and fetched NVIDIA libraries. Root steps are printed or, in a
local session, run behind pkexec.

| Option | Effect |
|---|---|
| `--dry-run` | list what would be removed |
| `--sandboxes` | also remove the sandboxes with their Steam logins and saves |
| `--sandbox-ids a,b` | with `--sandboxes`: only these |
| `--shared` | also remove shared pieces other software may use: the mDNS firewall service |
| `--yes` | no confirmation prompt |

The program itself goes last: delete the AppImage, and the version before beside
it if an update by button kept one.

## Move from an older version

0.11 reads nothing of a `config.toml` from 0.9.5 or 0.10. Settings, sandboxes
and games are carried over once, by a script or by hand:
[migrating-with-an-agent.md](migrating-with-an-agent.md). Moonlight devices
pair again and web devices sign in again.

## See also

- [install.md](install.md)
- [configuration.md](configuration.md)
- [troubleshooting.md](troubleshooting.md#tray-and-login-start)
