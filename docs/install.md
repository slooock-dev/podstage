# Install

How to install podstage on the host, run the first setup and remove it
again. The client side (Steam Deck, other Linux PCs) is in
[client.md](client.md).

## Requirements

- Linux with a Wayland desktop. Developed on Bazzite-DX (Fedora-based, KDE
  Plasma); other modern distros should work.
- podman 4 or newer, rootless.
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
podman and Steam are the distribution's. After the install start Steam once,
so it creates `~/.steam`:

| Distribution | Install |
|---|---|
| Fedora | `sudo dnf install podman steam` (Steam from RPM Fusion nonfree) |
| Fedora Atomic (Silverblue, Kinoite) | podman is included; layer the RPM Fusion repositories first, then `rpm-ostree install steam`. Bazzite ships Steam. |
| Debian 12+, Ubuntu 24.04+ | `sudo apt install podman steam-installer` (Debian: contrib and i386; Ubuntu: multiverse); older releases ship podman below 4 |
| Arch | `sudo pacman -S podman steam` (Steam from multilib) |

The Steam flatpak is not found: podstage looks for a native Steam under
`~/.steam` and `~/.local/share/Steam`.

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

Start the AppImage, `podstage-ui` (pipx) or `./ui.sh` (checkout). The window
opens on Setup while a check fails.

1. **Setup**: *Fix all* runs the fixes of every red or amber check, the root
   ones (udev rules, firewall: mDNS for discovery, the sandbox's Moonlight
   port block for the stream, the web port for browsers and the Deck) behind
   one pkexec prompt. *Build image* builds the runtime image; it takes some
   minutes, once. Everything after this runs without a password.
2. **Add device** (Setup, *Web service*) shows a one-time code and the
   host's addresses.
3. **On the Deck in Desktop Mode**: open the address, *Install client*, make
   the file executable and start it. Host and code are in its file name; the
   assistant signs in, then sets up Moonlight and the Steam shortcut
   ([client.md](client.md)).
4. **In Gaming Mode**: *podstage*, a sandbox tile (or *New sandbox*), *Steam
   login*. The first connect pairs Moonlight; once Steam is signed in, the
   session continues into the library by itself.

<p align="center">
  <img src="images/app-setup.png" width="49%" alt="Setup page, every check green">
  <img src="images/app-session.png" width="49%" alt="Session page with a running session">
</p>

From the desktop app instead: the Sandboxes page creates a sandbox (name,
resolution, port, backend). *Streamed login* (also *Steam login* on the
Session page) boots it into Big Picture's sign-in for any Moonlight; *Start
Steam login* opens the isolated Steam on the desktop, for settings Big
Picture does not expose. After the sign-in the Session page offers
*Continue with your library*; later starts are *Start*, then *Pair* with the
PIN Moonlight shows.

The [web service](web.md) is on for a new install; an existing one asks
once. The Setup page's *Web service* card switches it and adds devices.

## Start at login

Setup → *Desktop integration* → *At login*: *Do nothing*, *Start podstage in
the tray* or *Open the podstage window*. It writes
`~/.config/autostart/podstage.desktop`; `podstage desktop autostart
tray|on|off` does the same. With a tray, the first start of the desktop app
offers the tray entry once.

- **Tray**: session state, load, start and stop per sandbox, the pairing
  PIN, access requests, the web UI and *Add device*. Closing the window
  hides it there; *Quit* asks whether a running session keeps streaming.
  *Load in the tray*: *Always*, *While the window is open* or *Off*.
- **Desktops**: KDE Plasma may put the icon in the tray's overflow; pin it
  there. GNOME has no tray without the AppIndicator extension: the tray
  option is disabled, and a tray start opens the window after 15 s.
- **One instance**: a second start brings up the running window.
- **AppImage updates**: the entries and the web unit name the AppImage
  file. Start a new AppImage once: it moves autostart, menu entry and web
  unit to itself. Deleted before that, the old file leaves entries that
  start nothing; `podstage doctor` reports them (`desktop entries`). An older
  AppImage given a tray entry starts nothing either.
- **Keep the AppImage in ~/Applications** (Setup, or a checkbox in the login
  offer for a file in Downloads) moves the file there and restarts from it.
  A running session keeps streaming.

## Headless, from the CLI

```bash
podstage doctor                              # what is missing
podstage setup                               # prints the (sudo) setup commands
podstage setup --applied                     # ...and records the ufw ones as done
podstage setup --fix-all                     # runs the user fixes, prints the root ones as one sudo line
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
