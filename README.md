# podstage

**Play a game streamed to your Steam Deck (or any moonlight client) while your
desktop keeps doing its own thing.**

podstage runs each stream as a headless, isolated Steam Big Picture session
inside a rootless container: its own display, audio, Steam login and settings,
but shared game downloads with your main install. The game renders on a nested
[gamescope](https://github.com/ValveSoftware/gamescope) display, and a
streaming backend captures and encodes only that session:
[sunshine](https://github.com/LizardByte/Sunshine) or
[moonshine](https://github.com/hgaiser/moonshine). Your monitors,
your sound and your Steam config stay untouched.

A PyQt6 GUI on the host handles setup, sandboxes and sessions. Every step is
also a CLI command, including the first Steam login, so a machine without a
desktop works the same way.

![podstage streaming Path of Exile 2 to a Steam Deck](docs/screenshots/session.png)

## Why podstage

The idea came on the couch: my gaming PC playing YouTube on the TV while I
played on the Steam Deck, graphics down, fan roaring. The powerful machine sat
idle while the little one did the work.

Steam Remote Play and a plain sunshine install mirror your desktop session:
streaming takes over the screen you are sitting at, grabs the audio, and shares
one Steam config and one logged-in account. podstage spins up a separate,
invisible session instead:

- The desktop keeps its monitors, audio and Steam settings, and stays usable
  while someone streams. (Desktop Steam closes on session start by default. A
  Setup toggle keeps it running, e.g. for a second account.)
- Input from the client stays inside the session, in both directions.
- Sandboxes sit side by side, each with its own login, Steam settings, Input
  layout and per-game presets. One per client, per account, or per use case.

## What podstage does

podstage is an orchestrator. It writes no compositor, no encoder and no
streaming server. It assembles existing ones into one disposable session and
manages its lifecycle:

- **builds the runtime image**, the container that carries the whole session
  stack, so the host installs nothing but podman
- **creates sandboxes**, one isolated `$HOME` per client or account, with its
  own Steam login, settings and Input layout
- **provisions games**, symlinked from your host Steam libraries and mounted
  read-only, so nothing downloads twice and a session cannot write to host
  game files
- **wires the container to the machine**: GPU (CDI or `/dev/dri`), the host's
  32-bit GL and NGX libraries, input devices and `/dev/uinput`, the ports
- **starts and supervises the session**: compositor, gamescope, Big Picture,
  the streaming backend, plus a focus watchdog and a performance probe inside
  the container
- **handles what surrounds the stream**: sunshine/moonlight pairing, mDNS, encoder
  settings, telemetry, the preview, and the first Steam login over the stream

Only one session runs at a time, by design. The container is disposable:
stopping a session tears it down, while the sandbox it used (Steam login,
settings, saves, prefixes) stays on disk and is what the next session starts
from.

```mermaid
flowchart LR
    subgraph host["Host · Linux · Wayland · NVIDIA / AMD / Intel GPU"]
        gui["Management GUI (PyQt6) or CLI<br/>setup · sandboxes · session · telemetry · logs"]
        libs[("Shared Steam libraries")]
        home[("Sandbox $HOME<br/>login · settings · prefixes")]
        subgraph container["container · rootless podman"]
            pipeline["compositor → gamescope (Vulkan) → Steam Big Picture → game (Proton)<br/>private audio"]
            backend["Streaming backend<br/>sunshine or moonshine"]
            pipeline -->|captures| backend
        end
        gui -->|starts · stops · monitors| container
        libs -.->|symlinked, read-only overlay| pipeline
        home -.->|mounted| pipeline
    end
    backend -->|encode| moonlight["moonlight client"]
```

gamescope plus Big Picture is settled, not a placeholder: Steam forces the
gamepad UI under gamescope, and gamescope provides the Xwayland environment,
fullscreen forcing and scaling the rest builds on. A desktop-UI session exists
in the runtime as a debug path, not as a way to play. The streamed first login
runs the normal Big Picture pipeline.

What is baked into the image vs. mounted at runtime, the exact run flags, and
how input hotplug works inside the container is in
[`containers/runtime/README.md`](containers/runtime/README.md).

## Built on

podstage bundles and drives upstream projects:

| | Component | Role |
|---|---|---|
| Host | [podman](https://podman.io) (rootless) | the sandbox itself: one container per session, running as your user, no daemon, no root |
| | Python ≥ 3.11 · [PyQt6](https://www.riverbankcomputing.com/software/pyqt/) | CLI, core and the management GUI |
| | udev rules · avahi | client input pinned to a dedicated seat, and the mDNS announcement for the sunshine backend |
| | OverlayFS | host game libraries read-only, per-sandbox writes on top |
| Container | [gamescope](https://github.com/ValveSoftware/gamescope) | nested Vulkan compositor: Big Picture, fullscreen, resolution and scaling. Same on both backends |
| | Steam · [Proton](https://github.com/ValveSoftware/Proton) | the game session itself (`-gamepadui`) |
| | [sunshine](https://github.com/LizardByte/Sunshine) | default backend: capture, hardware encode (NVENC/VAAPI), GameStream server |
| | [labwc](https://labwc.github.io) · [PipeWire](https://pipewire.org) | the Wayland output sunshine captures, and a private audio graph, host audio untouched |
| | [moonshine](https://github.com/hgaiser/moonshine) | alternative backend: compositor, capture, Vulkan Video encode, mDNS and server in one Rust process, with its own PulseAudio |
| | [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) | runs non-Steam games of kind `umu` with Proton outside Steam |
| | `seat-shim.c` · `keeper.c` · `perf-probe.c` | podstage's own helpers: the small pieces of glue that keep the stack above working together inside the rootless namespace |

## Streaming backends

How the picture is composited, captured and encoded can be chosen per profile.
Everything else stays the same, gamescope included: it renders the session on
both backends, and the game never sees a difference. What differs is everything
around it.

```mermaid
flowchart TB
    subgraph sun["sunshine · default"]
        direction TB
        s1["labwc<br/>headless wlroots compositor"] --> s2["gamescope"] --> s3["Steam Big Picture → game"]
        s1 -->|wlr-screencopy| s4["sunshine<br/>capture · NVENC/VAAPI · server"]
        s4 -->|host avahi| s5(["moonlight"])
    end
    subgraph moon["moonshine"]
        direction TB
        m1["moonshine<br/>compositor · capture · Vulkan Video · server"] --> m2["gamescope"] --> m3["Steam Big Picture → game"]
        m1 -->|built-in mDNS| m5(["moonlight"])
    end
    classDef shared stroke-width:2px
    class s2,s3,m2,m3 shared
```

| | `sunshine` (default) | `moonshine` |
|---|---|---|
| encode | NVENC / VAAPI: NVIDIA, AMD, Intel (Broadwell+) | Vulkan Video: NVIDIA RTX, AMD RDNA2+, Intel Arc |
| pairing (podstage does it) | web UI or CLI, TLS + login | CLI only, plain HTTP, no auth |
| mouse & keyboard | per-install toggle, host layout | always streamed, layout per profile (XKB) |
| gamepad | Xbox pad; DualSense via the `gamepad_ds5` switch | its own inputtino pad, no switch |
| mid-game pad reconnect | `gamepad_reconnect` switch (Xbox pad) | not available (hidraw) |
| render size | first client's mode, locked until restart | the connecting client's mode, per connect |
| image | `podstage-runtime` (about 3 GB) | `podstage-moonshine` (about 4 GB), built on top of it |

```bash
podstage sandbox add tv --backend moonshine
podstage runtime build --backend moonshine     # once, builds from source
podstage doctor                                # checks this GPU can encode
```

Both backends are checked on every `podstage doctor` run, whether a profile
uses them or not, so you can see whether this machine can do moonshine before
choosing it. The GUI does the same, with a *Build image* button per backend
group on the Setup page.

## Requirements

- Linux with a Wayland desktop. Developed on Bazzite-DX (Fedora-based, KDE
  Plasma). Other modern distros should work.
- podman.
- A GPU with hardware video encode: NVIDIA (NVENC, via CDI injection), AMD or
  Intel (VAAPI via `/dev/dri`, Broadwell+ on Intel). The moonshine backend
  wants more, see [Streaming backends](#streaming-backends). The GUI adapts its
  encoder controls and telemetry to the detected vendor.
- Steam on the host. Its libraries are shared into the sandboxes.
- For an install from source: Python ≥ 3.11 for the CLI and core, PyQt6 ≥ 6.6
  only for the GUI, which is optional. The AppImage brings its own Python and
  Qt.
- A moonlight client with a gamepad (Steam Deck, laptop, phone with
  controller). Mouse and keyboard are a toggle. A PlayStation controller needs
  the `gamepad_ds5` experimental switch on the sunshine backend.
  Hold Select/Back to press Guide (the Steam menu). A desktop Steam left
  running sees the emulated pad too, disable "Guide Button Focuses Steam"
  there.

## Getting started

Pick one way to install. All three run the same code and build the same
images.

**AppImage**: download `podstage-<version>-x86_64.AppImage` from the
[latest release](https://github.com/slooock-dev/podstage/releases/latest).

```bash
chmod +x podstage-*-x86_64.AppImage
./podstage-*-x86_64.AppImage                   # the GUI
./podstage-*-x86_64.AppImage runtime build     # any argument runs the CLI
```

It bundles Python, PyQt6 and the image sources; podman and the root step for
the udev rules still come from the host. Sandboxes go to
`~/.local/share/podstage/homes/`.

**pipx**, from a release tag, CLI and GUI (`podstage`, `podstage-ui`):

```bash
pipx install "podstage[ui] @ git+https://github.com/slooock-dev/podstage@v<version>"
podstage runtime build
```

**From source**, the development setup. Sandboxes go to `homes/` in the
checkout:

```bash
git clone https://github.com/slooock-dev/podstage && cd podstage
python3 -m venv .venv && . .venv/bin/activate
pip install -e '.[ui]'       # core + CLI + GUI; drop [ui] for CLI only

podstage runtime build
```

The sandbox location is a setting (Setup page, or `sessions_home_root` in
`~/.config/podstage/config.toml`). A checkout with sandboxes writes its
location there at the first start, so switching to the AppImage later keeps
them.

### With the GUI

Start the AppImage, `podstage-ui` (pipx) or `./ui.sh` (checkout), then work
three pages top to bottom:

1. **Setup**: every red or amber check has a fix button, root-gated ones open a
   pkexec prompt. Build the image, install the udev rules, open the
   firewall: mDNS for auto-discovery, the profile's moonlight port block for
   the stream itself. Everything after this runs without a password.
2. **Sandboxes**: create a profile (name, resolution, port, backend), then
   *Streamed login*: the sandbox boots into Big Picture's sign-in, so you pair
   moonlight (step 3) and log in over the stream, without a window on the
   host. *Start Steam login* opens the isolated Steam on the desktop instead,
   for the settings Big Picture does not expose. Either way the library is
   provisioned automatically.
3. **Session**: pick the sandbox, *Start*, then *Pair* with the PIN moonlight
   shows.

### Headless, from the CLI

```bash
podstage doctor                              # what is missing
podstage setup                               # prints the (sudo) setup commands
podstage setup --applied                     # ...and records the ufw ones as done
podstage sandbox add deck
podstage sandbox login deck                  # first Steam login, over the stream
podstage session start deck
podstage session pair deck 1234              # PIN from moonlight
```

Everything the GUI does is a command, the first Steam login included:
`sandbox login` boots a fresh sandbox into Big Picture's sign-in over the
stream (QR code via the Steam Mobile App, or the on-screen keyboard), and Steam
bootstraps entirely in-container. The one step that still wants a desktop is
`sandbox setup`, which opens the sandbox's Steam visibly on the host for
settings Big Picture does not expose.

## Managing a session

### The GUI

| Page | What it does |
|------|--------------|
| **Session** | Start and stop the stream, the running game, the Performance card (game FPS, plus GPU/VRAM/encoder and the whole machine's CPU and RAM), a live preview, pairing, and the backend's quality settings: NVENC or VAAPI presets on sunshine, error correction on moonshine. |
| **Sandboxes** | Profiles including the streaming backend, per-sandbox status (login, paired clients, disk and overlay usage with cleanup), and both Steam-login paths (over the stream or on the desktop). |
| **Games** | [Non-Steam games](#non-steam-games) per sandbox: a cover grid with an editor (kind, start file, folders, art, autostart, host lock, save sync with conflicts and snapshots), the folder scan, and copy to another sandbox. |
| **Setup** | Doctor checks grouped by host, streaming and backend, each with a one-click fix; the one-time udev rules install, the sandbox location, desktop integration, streaming toggles (close the desktop Steam, mouse and keyboard, preview, performance metrics), experimental features, an update check, UI language, and the uninstaller. |
| **Logs** | Live journald tail of the runtime container. |

<p align="center">
  <img src="docs/screenshots/sandboxes.png" width="49%" alt="Sandboxes page">
  <img src="docs/screenshots/setup.png" width="49%" alt="Setup page">
</p>

English and German, following the system locale (override in Setup or via
`PS_LANG`). In a checkout, `./ui.sh` picks the interpreter that can `import
PyQt6` (`$PS_QT_PYTHON` overrides) and hands Qt's plugin path to the app
in-process, so child processes keep a clean environment. The menu entry and
autostart from the Setup page point at whichever launcher started the GUI, and
follow a moved AppImage at the next start.

### The CLI

```
podstage doctor                    # validate the environment
podstage setup                     # print guided (sudo) setup commands
podstage uninstall [--keep-sandboxes] [--all] [--dry-run]
podstage runtime build [--backend sunshine|moonshine]
podstage runtime start|stop|status # drive the container directly (by HOME dir)
podstage sandbox list
podstage sandbox add <name> [--resolution R] [--port N] [--backend B] [--apps ID,…] [--fixed-resolution] [--mount PATH[:rw]]…
podstage sandbox login <name>      # streamed first login (Big Picture sign-in)
podstage sandbox setup <name>      # visible desktop login on the host
podstage sandbox remove <name> [--data] | clear-overlay <name>
podstage session start|stop|status <name>   # start: --resolution, --app, --force
podstage session pair <name> <PIN>
podstage game list <sandbox>
podstage game add <sandbox> --name N --target PATH [--kind proton|native|umu] [--mount PATH[:rw]]… [--save HOST[=SANDBOX]]… [--art SLOT=PATH]… [--host-lock REGEX] [--autostart]
podstage game edit|remove <sandbox> <game>  # edit takes the add options, plus --unsave HOST
podstage game copy <sandbox> <game> <to>
podstage game scan [DIR…] [--sandbox S] [--add NR…]
podstage game dirs list|add|remove [DIR]
podstage game saves <sandbox> <game> [resolve --keep host|sandbox | restore <snapshot> | sync]
podstage experimental [enable|disable <feature>]
podstage config mouse-keyboard|perf-metrics [on|off]
podstage desktop [menu|autostart [on|off]]
podstage provision <app_id> <session>
```

`podstage runtime start --home homes/deck --resolution 1280x800@60` is what
`containers/runtime/run.sh` wraps. Live container logs:
`journalctl -f CONTAINER_NAME=podstage-runtime`.

## Non-Steam games

Each sandbox keeps its own list of games outside Steam. podstage writes them
into the sandbox Steam as shortcuts at every session start, so Big Picture
lists them like any other game.

| Kind | Start file | Runs through |
|---|---|---|
| `proton` | Windows exe | Steam with the sandbox's default compat tool, or one set per game |
| `native` | Linux program or script | a generated launcher |
| `umu` | Windows exe | `umu-run` from the image, with the entry's `WINEPREFIX` |

Add games on the **Games** page or from the CLI:

```bash
podstage game add deck --name "Some Game" --target ~/Games/SomeGame/game.exe
podstage game dirs add ~/Games                # folders the scan looks through
podstage game scan --sandbox deck             # numbered suggestions
podstage game scan --sandbox deck --add 1 3   # add the confirmed ones
podstage game copy deck some-game tv          # same entry in another sandbox
```

- **Scan** proposes one entry per game folder, with the most likely start
  file; nothing is added until you confirm it. `game_dirs` in
  `~/.config/podstage/config.toml` is global, shared by all sandboxes.
- **Copy** takes the entry, not its prefix or saves, and never its
  autostart.
- **Folders.** The folders of the start file, the working folder and a umu
  prefix are mounted on their own; more with `--mount PATH[:rw]`. Read-only
  folders are per-sandbox overlays, writes stay in the sandbox. `:rw` folders
  and a umu prefix go through to the host. Proton and umu see all of them.
- **Host lock** (`--host-lock REGEX`) is matched against the desktop's
  process command lines at session start: the game or its prefix is in use
  there. The GUI warns and offers to start anyway, `podstage session start`
  aborts unless `--force`.
- **Autostart** starts one game per sandbox with the session.
- **Art**: `--art SLOT=PATH` for `grid`, `wide`, `hero`, `logo` and `icon`; the
  editor also takes a dropped picture.
- **Renames keep the prefix.** Steam derives a shortcut's id from name and
  start file, so a rename gives the game a new id; podstage moves its Proton
  prefix along. If the new id already has one, both stay and the start says
  so.

### Saves

Steam Cloud covers Steam games. For a non-Steam game played on the desktop
and in the stream in turn, an entry can sync save folders: pairs of a host
folder and the folder the game uses in the session (`${PREFIX}` stands for
its Wine prefix). Set them in the game's editor, with `--save
HOST[=SANDBOX]` and `--unsave HOST` on `podstage game add|edit`, or as
`[[sessions.games.saves]]` in the config.

- **The host is the truth.** At game start the sandbox gets the host's
  saves if they changed; at game end the sandbox's saves go to the host. A
  game end the launcher misses (Steam's *Exit game*, a launcher that forks
  and returns) is caught by a watcher in the container, and stopping the
  session ends an open game and syncs it.
- **A snapshot precedes every overwrite**, under
  `~/.local/share/podstage/saves/<sandbox>/<game>/`. The newest 10 per game
  are kept, plus both sides of an open conflict.
- **Parallel play becomes a conflict.** When both sides changed, nothing is
  overwritten and the game plays on the sandbox copy. Pick the side to keep
  on the Games page or with `podstage game saves deck some-game resolve
  --keep host|sandbox`; the other one stays as a snapshot. `restore
  <snapshot>` puts one back.
- **Host lock and saves.** While the lock matches, podstage does not write
  the game's host save folders: a forced start runs the game without save
  sync for that session, and stop, `sync`, `resolve` and `restore` leave it
  alone. A host game started after the session start is not detected, only
  its effect: changes on both sides become a conflict.
- **Find save folder** in the editor lists the user folders of a Wine
  prefix, newest first. A folder from a host prefix fills both sides of a
  pair, one from the sandbox's own prefix only the session side.

Sync runs at game start and end, there is no live sharing. Do not use `:rw`
mounts to share saves: a pair inside one is rejected, and two sides writing
one folder at once get no snapshot and no conflict check.

## Optimization

### Image quality

The encoder controls on the Session page (NVENC preset, two-pass and VBV on
NVIDIA, the VAAPI quality profile and rate control otherwise) only decide how
well the encoder spends the bitrate it is given. The bigger wins are on the
client and the network:

- **Raise the moonlight bitrate.** The session streams what the client asks
  for, and moonlight's default could be too low.
- **Prefer HEVC or AV1** over H.264 (moonlight → Settings → Video codec). At
  the same bitrate HEVC looks noticeably better, AV1 better still. NVIDIA
  encodes all three; AMD and Intel cover H.264 and HEVC, with AV1 on newer
  GPUs.
- **Match the client's native resolution.** On sunshine the session renders at
  whatever connects first and scales later clients; moonshine rebuilds the
  session per connect, so every client gets its own mode.
- **Prefer a wired host.** High bitrate over Wi-Fi suffers from packet loss.
  Wiring the host, or a clean 5 GHz link, often helps more than any encoder
  setting.

After that, tune the encoder on the Session page: on NVIDIA max the preset (P7)
and two-pass (full res), and raise VBV if fast motion still shows artifacts; on
AMD and Intel raise the VAAPI quality profile.

## Security notes

**podstage is built for a local, trusted network.** The stream, the pairing
endpoints and sunshine's web UI listen on your LAN and belong nowhere else.
Streaming requires a completed pairing on both backends. moonshine's PIN
endpoint has no authentication at all, which is upstream's design and nothing
podstage can tighten.

Everything runs as your user. After the one-time setup, nothing needs root. The
container is a compatibility sandbox, not a security boundary: it shares your
network and the real `/dev/uinput`. Your Steam libraries and the read-only
folders of non-Steam games are overlay lowerdirs by default, so a hostile game
cannot modify host game files and its writes stay in per-sandbox storage. The
per-sandbox "write game updates to the host library" option trades that
protection for persistent updates; `:rw` folders and a umu prefix on the host
are written directly. Otherwise
treat games with the same trust you would on the desktop.

The images are built locally, from a digest-pinned base, a sha256-verified
sunshine package, a sha256-verified umu-launcher zipapp and a pinned
moonshine commit.

## Troubleshooting

- **Client input controls the desktop, or the stream has no input.** Both udev
  rules must be installed: the seat rule pins the streaming devices to a
  dedicated seat, the generated owner rule makes them and `/dev/uinput`
  accessible to the container. Install both from the Setup page. If
  `/dev/uinput` stays unwritable afterwards, run
  `sudo udevadm trigger --sysname-match=uinput`.
- **moonlight can't auto-discover the host.** Open mDNS in the firewall
  (`firewall-cmd --add-service=mdns`, offered as a Setup fix). Pairing by IP
  always works, as long as the profile's moonlight port block is open too,
  which Setup checks separately.
- **Steam's UI or a 32-bit game falls back to Mesa on NVIDIA.** The runtime
  binds the host's 32-bit NVIDIA GL libraries into `/usr/lib32`. Install them
  (`lib32-nvidia-utils` on Arch, the i386 multiarch packages on Debian/Ubuntu)
  and restart the session.
- **No GPU load shown on Intel.** The meter samples `intel_gpu_top`. Install it
  (igt-gpu-tools) and make the GPU PMU readable (CAP_PERFMON or a relaxed
  `perf_event_paranoid`). VRAM stays unavailable on i915/xe.
- **The preview stays blank.** On sunshine the capture only produces a frame
  while the picture is changing; on moonshine there is nothing to capture until
  a client connects, because the compositor only exists then. The placeholder
  shows until the first frame arrives.
- **A game re-downloads the same update in every session.** Sandbox-side
  updates live in per-sandbox overlay storage
  (`~/.local/share/podstage/overlays/`) and are purged once the host updates
  the game past the sandbox. Update games on the host, or enable the
  sandbox's "write game updates to the host library" option.

## Uninstall

`podstage uninstall` (or Setup → *Remove podstage*) detects and removes
everything setup created: udev rules, firewall ports, the runtime images,
sandboxes, data, configuration, and the desktop integration.
`--keep-sandboxes` keeps the sandbox homes; the save sync snapshots live in the
runtime data and are removed with it. Shared pieces (the
mDNS firewall service, the NVIDIA CDI spec) are kept unless `--all`, since
other software uses them too. The program itself goes last: delete the
AppImage, `pipx uninstall podstage`, or the checkout.

## Related projects

[Games on Whales / Wolf](https://github.com/games-on-whales/wolf) is a
multi-client streaming platform built on the same isolation idea;
[Apollo](https://github.com/ClassicOldSong/Apollo) (a sunshine fork) gives each
client its own virtual display on Windows. podstage sits above the
capture/encode layer either way: a complete containerized Steam Big Picture
session, ready to stream, including the sandboxed Steam login itself (done in
the stream, controller or QR code, no window on the host), one Linux gaming PC,
one stream at a time.

The streaming servers it drives are described under
[Streaming backends](#streaming-backends).

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for the dev setup, the Qt/Python quirk
for the GUI, and the test workflow.

podstage is written with AI coding assistants, with the design, the
architecture and the concepts behind them coming from a person. Everything is
reviewed and verified on real hardware before it lands, and CI runs `ruff`,
the test suite on Python 3.11-3.15, and an AppImage build.

## License

MIT, see [LICENSE](LICENSE).
