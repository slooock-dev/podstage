# Install

How to install podstage on the host, run the first setup and remove it
again. The client side (Steam Deck, other Linux PCs) is in
[client.md](client.md).

## Requirements

- Linux with a Wayland desktop. Developed on Bazzite-DX (Fedora-based, KDE
  Plasma); other modern distros should work.
- podman, rootless.
- A GPU with hardware video encode: NVIDIA (NVENC, injected through CDI), AMD
  or Intel (VAAPI through `/dev/dri`, Broadwell+ on Intel). moonshine wants
  more, see [backends.md](backends.md).
- Steam on the host. Its libraries are shared into the sandboxes.
- For an install from source: Python ≥ 3.11 for the CLI and core, PyQt6 ≥ 6.6
  for the desktop app only. The AppImage brings its own Python and Qt.
- A Moonlight client with a gamepad. A PlayStation controller needs the
  `gamepad_ds5` experimental switch on sunshine. Hold Select/Back to press
  Guide (the Steam menu); a desktop Steam left running sees the emulated pad
  too, disable "Guide Button Focuses Steam" there.

`podstage doctor` checks the machine and names a fix for every failed check.

## Install

All three ways run the same code and build the same images.

**AppImage**: download `podstage-<version>-x86_64.AppImage` and its
`.sha256` from the [latest release](https://github.com/slooock-dev/podstage/releases/latest).

```bash
f=podstage-<version>-x86_64.AppImage
echo "$(cat $f.sha256)  $f" | sha256sum -c     # the .sha256 holds the bare hash
chmod +x $f
./$f                                           # the desktop app
./$f runtime build                             # any argument runs the CLI
```

It bundles Python, PyQt6 and the image sources; podman and the root step for
the udev rules come from the host. Without arguments on SteamOS it starts the
[podstage client](client.md) instead of the desktop app. Sandboxes go to
`~/.local/share/podstage/homes/`.

**pipx**, from a release tag, CLI and desktop app (`podstage`, `podstage-ui`):

```bash
pipx install "podstage[ui] @ git+https://github.com/slooock-dev/podstage@v<version>"
podstage runtime build
```

**From source**, the development setup. Sandboxes go to `homes/` in the
checkout:

```bash
git clone https://github.com/slooock-dev/podstage && cd podstage
python3 -m venv .venv && . .venv/bin/activate
pip install -e '.[ui]'       # core + CLI + desktop app; drop [ui] for CLI only
podstage runtime build
```

### Sandbox location

The sandbox root is a setting (Setup page, or `sessions_home_root` in
`~/.config/podstage/config.toml`). A checkout with sandboxes writes its
location there at the first start, so a later switch to the AppImage keeps
them. Sandboxes are gigabytes large and hold logged-in Steam credentials.

## First setup with the desktop app

Start the AppImage, `podstage-ui` (pipx) or `./ui.sh` (checkout), then work
three pages top to bottom.

1. **Setup**: every red or amber check has a fix button; root-gated ones open
   a pkexec prompt. Build the image, install the udev rules, open the
   firewall: mDNS for discovery, the sandbox's Moonlight port block for the
   stream, the web port for browsers and the Deck. Everything after this runs
   without a password.
2. **Sandboxes**: create a sandbox (name, resolution, port, backend), then
   *Streamed login*: the sandbox boots into Big Picture's sign-in, you pair
   Moonlight and log in over the stream, without a window on the host.
   *Start Steam login* opens the isolated Steam on the desktop instead, for
   settings Big Picture does not expose. Either way the library is provisioned
   afterwards.
3. **Session**: pick the sandbox, *Start*, then *Pair* with the PIN Moonlight
   shows.

<p align="center">
  <img src="images/app-setup.png" width="49%" alt="Setup page, every check green">
  <img src="images/app-session.png" width="49%" alt="Session page with a running session">
</p>

A new install runs the [web service](web.md) right away; an existing one asks
once. The Setup page's *Web service* card switches it and adds devices.

## Headless, from the CLI

```bash
podstage doctor                              # what is missing
podstage setup                               # prints the (sudo) setup commands
podstage setup --applied                     # ...and records the ufw ones as done
podstage sandbox add deck
podstage sandbox login deck                  # first Steam login, over the stream
podstage session start deck
podstage session pair deck 1234              # PIN from Moonlight
```

`sandbox login` boots a fresh sandbox into Big Picture's sign-in over the
stream (QR code through the Steam Mobile App, or the on-screen keyboard), and
Steam bootstraps inside the container. Only `sandbox setup` wants a desktop:
it opens the sandbox's Steam visibly on the host.

## Uninstall

`podstage uninstall` (or Setup → *Remove podstage*) detects and removes what
setup created: udev rules, firewall ports, the runtime images, the web unit,
sandboxes, data, configuration and the desktop integration.

| Option | Effect |
|---|---|
| `--dry-run` | list what would be removed |
| `--keep-sandboxes` | keep the sandbox HOMEs; save sync snapshots go with the runtime data |
| `--all` | also remove shared pieces other software may use: the mDNS firewall service, the NVIDIA CDI spec |
| `--yes` | no confirmation prompt |

The program itself goes last: delete the AppImage, `pipx uninstall podstage`,
or the checkout. Removing the client is described in
[client.md](client.md#removal).

## See also

- [architecture.md](architecture.md)
- [configuration.md](configuration.md)
- [troubleshooting.md](troubleshooting.md)
