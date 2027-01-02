# Sandboxes and sessions

A sandbox is one virtual gaming PC: a home folder with its own Steam login,
settings, Steam Input layouts and Proton prefixes. A session is a sandbox that
runs, in a container of its own. This page covers creating and changing
sandboxes and running several sessions at once.

<p align="center">
  <img src="images/web-manage-sandboxes.png" width="49%" alt="Sandboxes page: the list, and the settings of the chosen sandbox">
  <img src="images/web-manage-session.png" width="49%" alt="Sessions page with two running sessions and the tab for a new one">
</p>

## Use the standard sandbox

A new install has one sandbox, `sandbox-steam`: 1080p60 unless the device names
its mode, port base 47989. It needs a Steam login and nothing else. An install
that finds a `config.toml` of an older version starts without it, see
[migrating-with-an-agent.md](migrating-with-an-agent.md).

## Create a sandbox

*New sandbox* on Manage → Sandboxes, in the Play view or in the client of a
device that [manages](devices.md#let-a-device-manage), or:

```bash
podstage sandbox add stream-a                       # 1080p60, the next free port block
podstage sandbox add stream-b --resolution deck --apps 1000010,1000020
```

One sandbox per person, account or use case. The name is its app name in
Moonlight: letters, digits, `-` and `_`, starting with a letter or digit. Port
blocks step by 300 from 47989.

## Change a sandbox

Manage → Sandboxes lists the sandboxes and shows the settings of the chosen one;
with one sandbox they show at once. A change saves by itself: a switch or a list
when you set it, a text with Enter or when you leave its field. One the host
refuses says why in its row. During a session a change counts from the next
start; *With Steam*, *Discard …*, *Rename …* and *Delete …* are locked until it
ends.

*Start with the session* names a game that starts right away, a Steam game or
one of your own.

## Adopt an existing folder

*New sandbox* → *Use an existing folder* → *Check folder*, or
`podstage sandbox add stream-c --home DIR`. The folder becomes the sandbox's
HOME as it is, with its Steam login. A folder name alone is looked up in the
sandbox folder.

## Sign in to Steam

- **Over the stream**: *Steam login* in the client, *Sign in over the stream*
  in the Play view, *Sign in to Steam* on the Sandboxes page of a device,
  `podstage sandbox login <name>`. See
  [play.md](play.md#sign-in-to-steam-over-the-stream).
- **On the host's screen**: Sandboxes → *Sign in to Steam* on the PC itself,
  later *Advanced* → *Open Steam …*, or `podstage sandbox setup <name>`. Log in,
  confirm Steam Guard, quit Steam. The service must run inside your graphical
  session. A running desktop Steam stays open, or is closed first with *Close the
  desktop Steam when a session starts* on.

Two sessions on one Steam account are refused unless
*Same Steam account in several sessions* is on.

## Set the resolution

*Picture and keyboard* → *Resolution*: a mode of the list (`deck`, `1080p60`,
`1080p120`, `1440p60`, `4k60` on the command line), *Another one* with `WxH@R`,
or *Choose at the start* (`ask`). With *Follow the device* on (the default) the
session renders in the connecting device's mode and uses the setting, then
called *Otherwise*, only for a start without a device. `--fixed-resolution`
turns that off.

A game window smaller than the session is scaled up and keeps its shape, with
bars beside it if the shapes differ. The session has no FSR or NIS scaling and
no variable refresh rate. HDR is
[experimental](play.md#stream-hdr) and reaches 64-bit games only.

## Choose what the sandbox shares

The folders and the library are under *Advanced* and change on the host only:

- **Games here**: the whole installed Steam library, or a selection (`--apps`).
- **Folders of the PC**: host folders, one per line; read-only overlay, `:rw` to
  write (`--mount PATH[:rw]`).
- **Write game updates to the PC's library** (`library_rw`): updates persist to
  the host instead of the sandbox's overlay. Such a sandbox runs alone, and can
  [update the desktop's games](games.md#update-games-of-the-desktops-steam-without-a-session)
  while nobody plays. The host's
  [own Steam library](games.md#share-games-without-a-desktop-steam) stays an
  overlay.
- **Keyboard**: the session's XKB layout and variant. Empty takes those of the
  host (`localectl status`), or `us` where it has none, as on many servers.

## Run a sandbox without Steam

*Advanced* → *With Steam* off, or `podstage sandbox edit <name> --no-steam`
(`--steam` turns it back). The session shows the [podstage
surface](play.md#pick-big-picture-or-the-podstage-surface) and runs non-Steam
games only. A Windows game there needs a Proton other than Valve's own,
GE-Proton for example, or the kind `umu`. A Steam login in the folder stays, and
the desktop Steam is not closed for such a session.

## Run several sessions

One session per sandbox, three at once by default. *+* on the Sessions page
starts another sandbox; a device opens another tile.

| Rule | Setting |
|---|---|
| at most `max_sessions` sessions | Setup → *Sessions at once*, `podstage config max-sessions N` |
| one Steam account in one session | Setup → *Same Steam account in several sessions*, `podstage config same-account on` |
| a `library_rw` sandbox runs alone | per sandbox |
| two sessions never write the same `:rw` folder | per sandbox |
| a game in a shared prefix runs in one session | [games.md](games.md#choose-a-prefix) |
| one device plays a session at a time; a second one can [watch or play along](play.md#watch-or-play-along) | none |

A refused start names its rule. All sessions render and encode on the one GPU and
share its memory, the CPU and the RAM; the Sessions page shows the load. The
GeForce driver encodes 12 streams at once: a session past that starts and never
streams.

Each player signs in with a Steam account of their own. With Steam Families two
people can play different games of the shared library at once; for the same game
the family needs one copy per player, and some games cannot be shared.

## Hold a LAN party on one PC

Sessions of different sandboxes share a LAN on the host, so a game with a LAN
mode finds the players in the other sessions. On by default from the second
sandbox on: Setup → *Sessions find each other for LAN games*,
`podstage config session-lan on`.

Each player needs:

- a device of their own that streams, see [devices.md](devices.md),
- a sandbox of their own,
- for a Steam game, a Steam account and a copy of the game
  ([above](#run-several-sessions)),
- for a non-Steam game, a prefix of their own: a Windows game with the prefix
  `parallel`, or a native game. A game in a `shared` prefix or the desktop's
  runs in one session at a time, see [games.md](games.md#choose-a-prefix).

The game needs a LAN mode, one that finds servers by itself or takes an address.

1. Create a sandbox per player and sign in to Steam where the game needs it.
2. Raise *Sessions at once* on the Setup page to the number of players when
   there are more than three.
3. Start a session per player. One that ran before the second sandbox existed
   joins after a restart.
4. Host the game in one session and join from the LAN list in the others. A game
   that asks for an address takes the hosting session's: each sandbox keeps
   its own, `podman exec podstage-session-<name> ip -4 addr show lan0` prints
   it.

Screen, sound, controllers, files, Steam login and saves stay separate on this
LAN. What a game or Steam opens for a network, the other sessions reach, as
between PCs in one home ([security-guide.md](security-guide.md#what-a-game-can-reach)).

Limits:

- The PC's desktop and other PCs are not on this LAN.
- A game that allows one copy per Steam account or checks online keeps doing so.

## Watch a session

Manage → Sessions has a tab for the standard sandbox, one per other running
session and *+*. A tab shows the game, the streaming device with resolution,
frame rate and codec, stream FPS, bitrate, encode time, round trip and loss,
the surface, the preview and the host's load.

```bash
podstage session list
podstage session status stream-a
```

Manage → Logs shows all sessions or one sandbox, live. The tray lists every
session with its device and game.

## Rename, clear or delete a sandbox

- **Rename …** keeps the folder; the app gets a new id in Moonlight.
- **Changes to games → Discard …** drops what sessions changed in the games'
  folders: updates, mods and the saves some games keep there
  (`podstage sandbox clear-overlay <name>`). Updates download again.
- **Delete …** takes the sandbox off the list and keeps its folder, or deletes
  the folder with its Steam login, settings and saves
  (`podstage sandbox remove <name> [--data]`).

All three are locked while the sandbox's session runs. *Measure* beside *Space
in use* reads the size of the folder and of the changes.

## See also

- [play.md](play.md)
- [games.md](games.md)
- [configuration.md](configuration.md#sandbox-one-per-sandbox)
- [architecture.md](architecture.md#sandboxes)
