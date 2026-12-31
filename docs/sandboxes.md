# Sandboxes and sessions

A sandbox is one virtual gaming PC: a home folder with its own Steam login,
settings, Steam Input layouts and Proton prefixes. A session is a sandbox that
runs, in a container of its own. This page covers creating and changing
sandboxes and running several sessions at once.

<p align="center">
  <img src="images/web-manage-sandboxes.png" width="49%" alt="Sandboxes page">
  <img src="images/web-manage-session.png" width="49%" alt="Sessions page with two running sessions and the tab for a new one">
</p>

## Use the standard sandbox

A new install has one sandbox, `sandbox-steam`: 1080p60 unless the device names
its mode, port base 47989. It needs a Steam login and nothing else. An install
that finds a `config.toml` of an older version starts without it, see
[migrating-with-an-agent.md](migrating-with-an-agent.md).

## Create a sandbox

Manage → Sandboxes → *New …* (name, resolution, port), *New sandbox* in the
Play view or the client of a device that [manages](devices.md#let-a-device-manage),
or:

```bash
podstage sandbox add stream-a                       # 1080p60, the next free port block
podstage sandbox add stream-b --resolution deck --apps 1000010,1000020
```

One sandbox per person, account or use case. The name is its app name in
Moonlight: letters, digits, `-` and `_`, starting with a letter or digit. Port
blocks step by 300 from 47989.

## Adopt an existing folder

*New …* → *Use an existing folder* → *Check folder*, or
`podstage sandbox add stream-c --home DIR`. The folder becomes the sandbox's
HOME as it is, with its Steam login. A folder name alone is looked up in the
sandbox folder.

## Sign in to Steam

- **Over the stream**: *Steam login* in the client, *Sign in over the stream*
  in the Play view, `podstage sandbox login <name>`. See
  [play.md](play.md#sign-in-to-steam-over-the-stream).
- **On the host's screen**: Sandboxes → *Steam login (opens on the host's
  screen)* or `podstage sandbox setup <name>`. Log in, confirm Steam Guard,
  quit Steam. The service must run inside your graphical session, and it asks
  before closing a running desktop Steam.

Two sessions on one Steam account are refused unless
*Same Steam account in several sessions* is on.

## Set the resolution

*Edit …* → *Resolution*: `deck` (1280x800@60), `1080p60`, `1080p120`,
`1440p60`, `4k60`, `WxH@R`, or *Choose at the start* (`ask`). With *Follow the
client's resolution* on (the default) the session renders in the connecting
device's mode and uses the setting only for a start without a device.
`--fixed-resolution` turns that off.

A game window smaller than the session is scaled up and keeps its shape, with
bars beside it if the shapes differ. The session has no FSR or NIS scaling and
no variable refresh rate. HDR reaches 64-bit games only.

## Choose what the sandbox shares

*Edit …*, host only for the paths:

- **Games**: the whole installed Steam library, or a selection (`--apps`).
- **Extra mounts**: host folders, one per line; read-only overlay, `:rw` to
  write (`--mount PATH[:rw]`).
- **Write game updates to the host library** (`library_rw`): updates persist to
  the host instead of the sandbox's overlay. Such a sandbox runs alone.
- **Keyboard**: the session's XKB layout and variant.

## Run a sandbox without Steam

*Edit …* → *without Steam*, or `podstage sandbox edit <name> --no-steam`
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
| one device streams a session at a time | none |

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
between PCs in one home ([security.md](security.md#what-a-game-can-reach)).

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
- **Clear overlay …** discards the sandbox's game updates
  (`podstage sandbox clear-overlay <name>`); they download again.
- **Delete …** removes only the profile and keeps the folder, or deletes the
  folder with its Steam login, settings and saves
  (`podstage sandbox remove <name> [--data]`).

All three are locked while the sandbox's session runs.

## See also

- [play.md](play.md)
- [games.md](games.md)
- [configuration.md](configuration.md#sandbox-one-per-sandbox)
- [architecture.md](architecture.md#sandboxes)
