<p align="center">
  <img src="packaging/podstage.svg" width="96" alt="podstage logo">
</p>

<h1 align="center">podstage</h1>

<p align="center">
  Headless Steam Big Picture in rootless Podman containers, streamed to a
  Steam Deck or any Moonlight client. Shares your game library, not your
  desktop.
</p>

<p align="center">
  <a href="https://github.com/slooock-dev/podstage/actions/workflows/ci.yml"><img src="https://github.com/slooock-dev/podstage/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/slooock-dev/podstage/releases/latest"><img src="https://img.shields.io/github/v/release/slooock-dev/podstage" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/slooock-dev/podstage" alt="License"></a>
</p>

Each stream is an invisible Steam session with its own display, audio, login
and settings. Your monitors, your sound and your desktop Steam stay as they
are while someone plays. Built for one Linux gaming PC and devices on the same
LAN.

![The web UI with a running session, and the podstage client showing it](docs/images/hero.png)

- **Sandboxes**: an isolated Steam `$HOME` per person, account or use case.
  Several sessions run at once, three by default.
- **Shared library**: games come from the host's Steam libraries as read-only
  overlays; nothing downloads twice.
- **Non-Steam games**: from desktop shortcuts, Heroic, Lutris or a folder,
  with save sync between desktop and stream.
- **One host for every device**: the podstage client on a Steam Deck or Linux
  PC, Moonlight, a browser to start and manage, an Android app.

## First stream

<a id="getting-started"></a>

Step by step, from the download to a game on the Deck:
**[docs/first-stream-on-a-deck.md](docs/first-stream-on-a-deck.md)**.

In short: Linux with rootless podman, Steam and a GPU with Vulkan Video encode
(NVIDIA RTX, AMD RDNA2 or newer, Intel Arc). Download the
AppImage from the
[latest release](https://github.com/slooock-dev/podstage/releases/latest):

```bash
chmod +x podstage-*-x86_64.AppImage
./podstage-*-x86_64.AppImage        # tray icon, web UI on the Setup page
```

1. **Setup**: allow access from the network when asked, *Fix all* (one
   password prompt for udev rules and firewall), *Build image* (some minutes,
   once per version).
2. **Devices**: *Add device* shows an address with a one-time code.
3. **Steam Deck, Desktop Mode**: open the address, *Install client*, start the
   file, *Sign in*. The client adds itself to Steam.
4. **Gaming Mode**: *podstage*, the tile `sandbox-steam`, *Steam login*. Steam's
   first start in a sandbox takes minutes.

## I want to

| Task | Page |
|---|---|
| set up the host, pass the checks, run it headless | [docs/install.md](docs/install.md) |
| connect a Deck, a laptop, a phone, Moonlight or the Android app | [docs/devices.md](docs/devices.md) |
| start, leave and end a stream, change its resolution or bitrate | [docs/play.md](docs/play.md) |
| let a second person play at the same time | [docs/sandboxes.md](docs/sandboxes.md#run-several-sessions) |
| add a game from Heroic, Lutris or a folder | [docs/games.md](docs/games.md#add-from-a-source) |
| keep saves in step between desktop and stream | [docs/saves.md](docs/saves.md) |
| start at login, update, uninstall | [docs/maintain.md](docs/maintain.md) |
| fix a stream that stutters or has no input | [docs/troubleshooting.md](docs/troubleshooting.md) |
| look up a command, a config key or a port | [docs/cli.md](docs/cli.md), [docs/configuration.md](docs/configuration.md) |
| come from 0.9.5 or 0.10 | [docs/migrating-with-an-agent.md](docs/migrating-with-an-agent.md) |

Every task with its page: [docs/README.md](docs/README.md).

<p align="center">
  <img src="docs/images/deck-tiles.png" width="32%" alt="podstage client: a tile per sandbox">
  <img src="docs/images/web-play-session.png" width="32%" alt="Web Play view: a running session">
  <img src="docs/images/web-manage-games.png" width="32%" alt="Web Manage: Games">
</p>

## Security

podstage is made for your home network.

- The web UI stays on the host until you allow access from the network.
  Devices then sign in once with a short-lived code. It speaks plain http, so
  keep the web and stream ports inside your LAN.
- Each session runs in a rootless container beside your desktop, with the
  host's game files read-only unless you choose otherwise. The container keeps
  sessions apart; it is not meant to contain hostile software.
- Signed-in devices manage podstage, including what a game starts. Sign in
  your own devices and remove the ones you no longer use.

Details: [docs/security.md](docs/security.md).

## How it works

`podstage serve` wires a sandbox, the GPU and the input devices into a
container per session and supervises it. The stream is GameStream on the wire,
served by `podstage-host`, which builds on moonshine
([Built on](#built-on)). The web UI, the CLI, the tray and the client call the
same operations. Diagram and components:
[docs/architecture.md](docs/architecture.md).

## Built on

- [moonshine](https://github.com/hgaiser/moonshine) v0.24: the stream server
  inside `podstage-host`, with podstage's patches in `vendor/patches/moonshine/`.
- [tokio-enet](https://github.com/hgaiser/tokio-enet) 0.3, from crates.io: its
  control connection.
- [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c):
  the stream protocol of the client `podstage-play`.
- [Moonlight](https://moonlight-stream.org): its clients connect unchanged.

Licences of the bundled projects: [NOTICE](NOTICE).

## Related projects

[Games on Whales / Wolf](https://github.com/games-on-whales/wolf) is a
multi-client streaming platform built on the same isolation idea;
[Apollo](https://github.com/ClassicOldSong/Apollo) gives each client its own
virtual display on Windows. podstage is a complete containerized Big Picture
session on one Linux gaming PC, including the sandboxed Steam login over the
stream, the shared game library and save sync.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for the workspace, the gate and the
conventions.

podstage is written with AI coding assistants, with the design, the
architecture and the concepts behind them coming from a person. Changes are
reviewed and tested before they land, and CI runs the full gate.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Bundled projects and earlier
versions: [NOTICE](NOTICE).
