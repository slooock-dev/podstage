<p align="center">
  <img src="assets/podstage.svg" width="96" alt="podstage logo">
</p>

<h1 align="center">podstage</h1>

<p align="center">
  Headless Steam Big Picture in a rootless Podman container, streamed to a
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
are while someone plays. Start it from the desktop app, a browser on the LAN
or the podstage client on a Steam Deck or another Linux PC.

![The desktop app with a running session, and the podstage client on a Deck showing it](docs/images/hero.png)

## What it does

- **Sandboxes**: one isolated Steam `$HOME` per client, account or use case,
  each with its own login, settings and Steam Input layouts.
- **Shared library**: games come from your host Steam libraries, nothing
  downloads twice, and a session cannot write to host game files unless
  `library_rw` is on.
- **Non-Steam games**: Windows and Linux games outside Steam, games taken over
  from desktop shortcuts, save sync between desktop and stream.
- **Web UI**: play and manage from any browser on the LAN, phones included.
- **podstage client**: a Linux app made for the Steam Deck, a tile per sandbox
  in Gaming Mode; one press starts the session and Moonlight.
- **One session at a time**, by design. The container is disposable, the
  sandbox stays.

## Who it is for

One Linux gaming PC, one stream at a time, clients on the same LAN: a Steam
Deck on the couch, a laptop in another room, a phone with a controller.

Not covered: streaming over the internet, several streams at once, Windows
hosts. For several streams see the [related projects](#related-projects).

## How it works

```mermaid
flowchart LR
    subgraph host["Host · Linux · rootless podman"]
        app["Desktop app · CLI"]
        serve["podstage serve<br/>web UI · API"]
        libs[("Steam libraries")]
        home[("Sandbox $HOME")]
        subgraph container["Runtime container"]
            pipeline["gamescope → Steam Big Picture → game"]
            backend["sunshine or moonshine"]
            pipeline -->|captured| backend
        end
        app -->|start · stop| container
        serve -->|start · stop| container
        libs -.->|read-only overlay| pipeline
        home -.->|mounted| pipeline
    end
    browser["Browser · podstage client"] -->|LAN, http| serve
    backend -->|stream| moonlight["Moonlight"]
```

podstage writes no compositor, encoder or streaming server. It builds a
runtime image from upstream projects, wires a sandbox, the GPU and the input
devices into a container, and supervises the session. The desktop app, the
CLI and the web service call the same actions, so each can do what the
others do. Details: [docs/architecture.md](docs/architecture.md).

| | Component | Role |
|---|---|---|
| Host | [podman](https://podman.io) (rootless) | one container per session, as your user |
| | Python ≥ 3.11 · [PyQt6](https://www.riverbankcomputing.com/software/pyqt/) | CLI, core, desktop app, podstage client |
| | udev rules · avahi · OverlayFS | client input on its own seat, mDNS, read-only game libraries |
| Container | [gamescope](https://github.com/ValveSoftware/gamescope) · Steam · [Proton](https://github.com/ValveSoftware/Proton) | the session itself, on both backends |
| | [sunshine](https://github.com/LizardByte/Sunshine) · [labwc](https://labwc.github.io) · [PipeWire](https://pipewire.org) | default backend: capture, NVENC/VAAPI encode |
| | [moonshine](https://github.com/hgaiser/moonshine) | alternative backend: compositor, Vulkan Video encode and server in one process |
| | [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) | non-Steam games with Proton outside Steam |

### Streaming backends

sunshine is the default and encodes on NVIDIA, AMD and Intel. moonshine uses
Vulkan Video and gives every connecting client its own mode. The backend is
chosen per sandbox, and `podstage doctor` checks both. Comparison and image
quality: [docs/backends.md](docs/backends.md).

## Requirements

- Linux with a Wayland desktop, and podman.
- A GPU with hardware video encode: NVIDIA (NVENC), AMD or Intel (VAAPI,
  Broadwell+).
- Steam on the host; its libraries are shared into the sandboxes.
- A Moonlight client with a gamepad. Mouse and keyboard are a setting.

`podstage doctor` (or the Setup page) checks all of it and names the fix.
Details: [docs/install.md](docs/install.md).

## Quick start

<a id="getting-started"></a>

Download `podstage-<version>-x86_64.AppImage` from the
[latest release](https://github.com/slooock-dev/podstage/releases/latest):

```bash
chmod +x podstage-*-x86_64.AppImage
./podstage-*-x86_64.AppImage                   # the desktop app
./podstage-*-x86_64.AppImage doctor            # any argument runs the CLI
```

1. **Setup**: the app opens here while a check fails. *Fix all* runs the
   fixes, the root ones (udev rules, firewall) behind one pkexec prompt.
   Then *Build image*: the build takes some minutes, once.
2. **Add device** on the Setup page shows an address with a one-time code.
3. **On the Deck in Desktop Mode**: open that address, *Install client*,
   make the file executable and start it. Host and code are in its file
   name: one press on *Sign in*, then the assistant sets up Moonlight and
   the Steam shortcut.
4. **In Gaming Mode**: start *podstage*, open a sandbox tile (or *New
   sandbox*), *Steam login*, and confirm Moonlight's pairing dialog with A.
   Once you are signed in to Steam, the session continues into your library
   by itself.

Without a code: download the client from `http://<host>:47800/client`,
*Request access* in its assistant, and allow it on the host once both
screens show the same number.

pipx, a source checkout and the headless CLI path:
[docs/install.md](docs/install.md).

## Play from

**podstage client**: a Linux app with Steam integration (Gaming Mode tiles,
Steam shortcut with art, trackpad layout), made for the Steam Deck. *Add
device* in the app shows a link; open it on the device, on the Deck in
Desktop Mode. The invite page installs the client; it sets up Moonlight and
the Steam shortcut. See [docs/client.md](docs/client.md).

<p align="center">
  <img src="docs/images/deck-tiles.png" width="49%" alt="podstage client on the Deck: a tile per sandbox">
  <img src="docs/images/deck-session.png" width="49%" alt="podstage client on the Deck: a running session">
</p>

**Browser**: open an invite link on a phone or laptop. The Play view starts
and stops sessions with a gamepad, touch or mouse and takes Moonlight's
pairing PIN.
See [docs/web.md](docs/web.md).

<p align="center">
  <img src="docs/images/web-play-tiles.png" width="49%" alt="Web Play view: sandbox tiles">
  <img src="docs/images/web-play-session.png" width="49%" alt="Web Play view: a running session">
</p>

**Any Moonlight client**: client and web UI are optional. Start the session
in the desktop app or CLI, pair once with the PIN, connect to
`<sandbox>-<backend>`.

## Manage

| | Desktop app | Web Manage | CLI |
|---|---|---|---|
| Session: start, stop, pair, preview, performance | ✓ | ✓ | ✓, start, stop, pair |
| Sandboxes, Steam login over the stream | ✓ | ✓ | ✓, no edit |
| Steam login on the host desktop | ✓ | ✓, needs the host's display | ✓ |
| Non-Steam games, takeover, saves, art | ✓ | ✓ | ✓ |
| Setup checks and fixes | ✓, pkexec | ✓, root steps as commands | ✓, `setup` prints them |
| Web devices: invite, revoke, allow a request | ✓ | ✓ | ✓ |
| Tray: session state, start, stop, PIN, requests | ✓ | no | no |

<p align="center">
  <img src="docs/images/app-sandboxes.png" width="49%" alt="Desktop app: Sandboxes page">
  <img src="docs/images/web-manage-games.png" width="49%" alt="Web Manage: Games page">
</p>

The desktop app and the web UI speak English and German. Command reference:
[docs/cli.md](docs/cli.md); config keys:
[docs/configuration.md](docs/configuration.md).

## Games

**Steam library.** Host libraries are read-only overlays per sandbox: a
sandbox-side update stays in the sandbox until the host catches up. The
per-sandbox `library_rw` option writes updates to the host instead.

### Non-Steam games

Each sandbox keeps its own list of games outside Steam, written into its
Steam as shortcuts at every start. A desktop shortcut that starts a Windows
game can be taken over: the sandbox uses the same game folder and Wine prefix
in place. Save sync copies save folders between host and sandbox at game
start and end, with snapshots and conflict detection. See
[docs/games.md](docs/games.md).

## Security notes

- Built for a trusted LAN. Never expose the stream or the web port to the
  internet or to networks you do not control.
- The container is a compatibility sandbox, not a security boundary.
- A signed-in web device can run any program as your user: a game entry sets
  the program, its environment and its writable folders. Treat a device like
  a shell login and revoke lost ones.
- The web service speaks plain http. `[web] bind = "127.0.0.1"` keeps it off
  the LAN.

Trust model and supply chain: [docs/security.md](docs/security.md).

## Troubleshooting

Symptom, cause and fix for input, discovery, the preview, the web service and
the podstage client: [docs/troubleshooting.md](docs/troubleshooting.md).

## Uninstall

`podstage uninstall` (or Setup → *Remove podstage*) removes what setup
created: udev rules, firewall ports, images, the web unit, sandboxes, data and
configuration. Options: [docs/install.md](docs/install.md#uninstall).

## Documentation

| File | What it covers |
|---|---|
| [install.md](docs/install.md) | AppImage, pipx, source; first setup; start at login; headless; uninstall |
| [architecture.md](docs/architecture.md) | layers, session lifecycle, sandboxes, overlays, input isolation, actions |
| [backends.md](docs/backends.md) | sunshine and moonshine compared, image quality |
| [games.md](docs/games.md) | Steam library, non-Steam games, saves, takeover, own copies |
| [web.md](docs/web.md) | `podstage serve`, devices, the Play and Manage views |
| [client.md](docs/client.md) | the podstage client (Steam Deck, Linux): install, update, removal |
| [security.md](docs/security.md) | trust model, web devices, supply chain |
| [cli.md](docs/cli.md) | command overview |
| [configuration.md](docs/configuration.md) | `config.toml`, data paths, environment variables |
| [troubleshooting.md](docs/troubleshooting.md) | symptom, cause, fix |
| [container.md](docs/container.md) | `podstage serve` in a container |
| [containers/runtime/README.md](containers/runtime/README.md) | run flags and image internals |

## Related projects

[Games on Whales / Wolf](https://github.com/games-on-whales/wolf) is a
multi-client streaming platform built on the same isolation idea;
[Apollo](https://github.com/ClassicOldSong/Apollo) (a sunshine fork) gives each
client its own virtual display on Windows. podstage sits above the
capture/encode layer: a complete containerized Big Picture session, including
the sandboxed Steam login over the stream, on one Linux gaming PC, one stream
at a time.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for the dev setup, tests, conventions
and the screenshot pipeline.

podstage is written with AI coding assistants, with the design, the
architecture and the concepts behind them coming from a person. Everything is
reviewed and verified on real hardware before it lands, and CI runs `ruff`,
the test suite on Python 3.11-3.15, and an AppImage build.

## License

MIT, see [LICENSE](LICENSE).
