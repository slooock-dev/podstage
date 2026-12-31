# Set up the host

How to install podstage on the gaming PC, pass its setup checks and keep the
service running. The whole way to a first stream is in
[first-stream-on-a-deck.md](first-stream-on-a-deck.md).

## Check the requirements

- Linux with rootless podman 4.2 or newer, pasta (package `passt`) and `setfacl`
  (package `acl`). Developed on Bazzite-DX (Fedora-based, KDE Plasma).
- A GPU with Vulkan Video encode: NVIDIA RTX (injected through CDI, needs
  `nvidia-ctk`), AMD RDNA2 or newer, or Intel Arc. GTX cards, older AMD cards
  and Intel integrated graphics cannot stream.
- A native Steam on the host, started once so that `~/.steam` exists. Its
  libraries are shared into the sandboxes. The Steam flatpak is not found.
- A graphical session (Wayland or X11) for the tray, the pkexec prompts and
  the Steam login on the host's screen. Without one, see
  [Set up without a desktop](#set-up-without-a-desktop).

| Distribution | Install |
|---|---|
| Fedora | `sudo dnf install podman passt acl kernel-modules-extra steam` (Steam from RPM Fusion nonfree; `kernel-modules-extra` brings `cuse`) |
| Fedora Atomic (Silverblue, Kinoite) | podman is included; layer the RPM Fusion repositories first, then `rpm-ostree install steam`. Bazzite ships Steam. |
| Debian 12+, Ubuntu 24.04+ | `sudo apt install podman passt acl steam-installer` (Debian: contrib and i386; Ubuntu: multiverse); older releases ship podman below 4.2 |
| Arch | `sudo pacman -S podman passt acl steam` (Steam from multilib) |

## Install the AppImage

Download `podstage-<version>-x86_64.AppImage` and its `.sha256` from the
[latest release](https://github.com/slooock-dev/podstage/releases/latest).

```bash
f=podstage-<version>-x86_64.AppImage
echo "$(cat $f.sha256)  $f" | sha256sum -c     # the .sha256 holds the bare hash
chmod +x $f
./$f                                           # tray icon, web UI in the browser
./$f doctor                                    # any argument runs the CLI
```

The file holds the CLI and web service, the podstage client and what the session
image is built from; podman and the root steps come from the host. Started
without arguments on SteamOS, or under a file name that contains `client`, it is
the [podstage client](devices.md#install-the-client-on-a-steam-deck); `client`
as the first argument does the same. These pages write `podstage` for the
AppImage file. Building from the source tree:
[CONTRIBUTING.md](../CONTRIBUTING.md).

## Pass the setup checks

The web UI opens on Setup while a check fails. *Fix all* runs the fixes for
the udev rules (with `uinput`, `uhid` and `cuse`), the firewall, the unit, linger and
the desktop entries; the two root ones run behind one pkexec prompt. The image,
avahi, `ntsync` and the leftovers of an older version have a button on their
own row. *What setup does …* lists the commands first.

```bash
podstage doctor              # the same checks, with the fix for each
podstage setup --fix-all     # runs the user fixes, prints the root ones as one sudo line
```

<p align="center">
  <img src="images/web-manage-setup-fix.png" width="70%" alt="Setup page with failed checks and warnings, Fix all, and Show command on the root fixes">
</p>

| Group | Checks |
|---|---|
| Host | `podman`, `pasta`, `session LAN`, `nvidia cdi`, `gpu vendor`, `gpu/encoder`, `session capacity`, `cpu weight`, `ntsync`, `steam`, `setfacl`, `udev rules`, `uinput`, `uhid`, `cuse`, `image`, `stream encoder`, `stale images`, `old images`, `non-Steam games`, `desktop entries` |
| Streaming | `head ports`, `host identity`, `mdns firewall`, `stream firewall`, `discovery` |
| Access from the network | `web port`, `web firewall`, `unit`, `linger`, `old unit` |

- `cpu weight` names podman's cgroup manager. Without the systemd manager or
  a cpu controller delegated to the user manager, sessions start and the stream
  has no CPU weight of its own.
- `ntsync` is optional: without it Proton uses fsync or esync.
- `udev rules` opens a session's gamepads to the session alone
  ([how](architecture.md#input-isolation)). The root step installs
  `/etc/udev/rules.d/71-podstage-session.rules` and
  `/etc/modules-load.d/podstage.conf`, loads the three modules and removes
  `71-podstage-input-owner.rules` of podstage 0.11 and older, unless that file
  holds lines of your own. It writes its file as a whole: put your rules into
  another one.
- `setfacl` is the program that rule runs, from the package `acl`. Without it, a
  session has no gamepads.
- `session LAN` looks for `ip` (package `iproute2`, `iproute` on Fedora) and
  `nsenter` (`util-linux`), which most distributions install with the base
  system. Without them sessions run, and LAN games in them do not find each
  other.
- `session capacity` names the GPU, its memory and `max_sessions`
  ([limits](sandboxes.md#run-several-sessions)).
- `old images` and `old unit` find what a version before 0.11 left behind.
- A signed-in device runs no root step: it gets the command to run on the host.

## Build the session image

Setup → *Build image*, or `podstage runtime build`. It downloads about 400 MB of
packages from archive.archlinux.org, besides a base image, and takes some
minutes, once per version. No
session starts without it. The AppImage brings the streaming host compiled; a
podstage from a checkout compiles it here, which takes longer, downloads about
twice as much and leaves about 2 GB more on the disk. The first line of the
build and the `image` check say which way it was.

A program newer than its image is reported as the `image` check; *Clean up
images* (`podstage runtime prune-images`) removes the session images nothing
uses. What a build compiled in stays beside them without a name, about 2 GB from
a checkout or from podstage 0.11.1 and older. `podman image prune` removes it,
with every other unnamed image of your podman; the next build from a checkout
then compiles everything again.

Without a failed check Setup reads *All set*, or *Ready, n warning(s).* while a
warning is left:

<p align="center">
  <img src="images/web-manage-setup.png" width="70%" alt="Setup page: all checks passed">
</p>

## Allow access from the network

Setup asks once whether devices in the network may reach podstage. Until then
the web UI and its API listen on `127.0.0.1` only: no podstage client and no
browser of another device gets in. Moonlight does not need it
([security.md](security.md#keep-it-at-home)).

```bash
podstage web enable       # allow it, print the addresses
podstage web status       # on or off, unit state, address
podstage web disable      # loopback only
```

It opens no firewall port by itself: the `web firewall` check offers that fix
(firewalld or ufw). Answered before *Fix all*, the web port opens in the same
prompt as the stream ports. Next: [connect a device](devices.md).

## Keep the service running

`podstage serve` carries the web UI, the API, the tray and Moonlight's pairing
and launches. It runs as the user unit `podstage.service`, started on demand by
the AppImage or the menu entry, and at login while access from the network or
the tray start is on.

```bash
podstage open                            # the web UI on this host, as a local session
podstage serve --bind lan --port 47900   # in the foreground instead
journalctl --user -u podstage            # its log
```

- **Local session**: `podstage open` and the tray sign in with a one-time
  ticket valid for 60 seconds. It needs no code and can do everything on the
  host ([what only the host does](security.md#what-a-signed-in-device-can-do)).
- **Linger**: without `loginctl enable-linger` the unit runs only while you are
  logged in (check `linger`).
- **Moves**: after an AppImage update, Setup and `podstage setup` point the unit
  at the running install and restart it. Running sessions stay up.
- **Discovery**: the service announces `_podstage._tcp` over mDNS through
  `avahi-daemon`; an address typed by hand always works.
- In a container: [container.md](container.md).

## Move the sandbox folder

Sandboxes live in `~/.local/share/podstage/homes/`, are gigabytes large and
hold logged-in Steam credentials. Setup → *Sandbox folder* → *Move* moves every
sandbox; `app.sandbox_root` in [`podstage.toml`](configuration.md#app) names
the folder. Only the host itself can change it.

## Set up without a desktop

```bash
podstage doctor                    # what is missing
podstage setup                     # writes the user unit, prints the root commands
podstage setup --applied           # records firewall commands the doctor cannot verify (ufw) as done
podstage runtime build
podstage web enable
podstage sandbox login sandbox-steam   # first Steam login, over the stream
podstage device pair 1234          # the PIN Moonlight shows; check the address it prints is your device's
podstage session stop sandbox-steam    # after signing in in the stream
podstage session start sandbox-steam
```

`podstage setup` enables the unit when access from the network or the tray
start is on; otherwise start `podstage serve --bind lan` yourself: pairing and
Moonlight launches need the service. `sandbox login` starts the sandbox at Big
Picture's sign-in and prints the address to add in Moonlight. There is no tray,
no pkexec and no Steam login on the host's screen.

## See also

- [first-stream-on-a-deck.md](first-stream-on-a-deck.md)
- [devices.md](devices.md)
- [maintain.md](maintain.md): tray, start at login, updates, uninstall
- [troubleshooting.md](troubleshooting.md)
