<p align="center">
  <img src="packaging/podstage.svg" width="96" alt="podstage logo">
</p>

<h1 align="center">podstage</h1>

<p align="center">
  <strong>One PC, one game library, a virtual gaming PC for everyone who
  plays.</strong>
</p>

<p align="center">
  <a href="https://github.com/slooock-dev/podstage/actions/workflows/ci.yml"><img src="https://github.com/slooock-dev/podstage/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/slooock-dev/podstage/releases/latest"><img src="https://img.shields.io/github/v/release/slooock-dev/podstage" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/slooock-dev/podstage" alt="License"></a>
</p>

podstage streams games from your Linux PC to a Steam Deck, a Linux client, a
phone, a web browser or any Moonlight client, without taking over your desktop.
Each player gets a virtual gaming PC: a rootless Podman container with its own
screen, sound, Steam login and settings.

You need one Linux gaming PC and one device to play on. With a second device,
someone else plays a different game at the same time, with a Steam account of
their own that owns the game or shares it through Steam Families.

![The web UI with a running session, and the podstage client showing it](docs/images/hero.png)

## A layer on top of your installation

A **sandbox** is one virtual gaming PC: a home folder and a configuration of
its own, kept on your disk. While it runs, it is a **session**.

```
     Steam Deck              TV or phone
         |                        |
 +----------------+      +----------------+
 | sandbox "deck" |      | sandbox "tv"   |   virtual gaming PCs:
 | 1280x800       |      | 3840x2160      |   own screen, sound, home, Steam
 | own mods       |      | second account |   login, settings and network
 +----------------+------+----------------+
 | podstage                               |   sets up, starts, streams, syncs
 +----------------------------------------+
 | your Linux installation                |   desktop, game library, GPU driver
 +----------------------------------------+
```

podstage carries the idea of an immutable distribution on to your games. The
system stays as it was shipped, all a session runs comes from one container
image, and what a player changes stays in their sandbox. It runs on ordinary
distributions just as well.

| Shared | Separate |
|---|---|
| the game library, read-only | screen, sound and controllers |
| the GPU, which games use directly | Steam login, settings and mods |
| save folders you choose to sync | Proton prefixes (a game's Windows folders), unless you share one |
| folders you add | network: games reach the internet, your home network reaches only the stream |
| a LAN between the sessions, so LAN games find each other; you can switch it off | |

- **Games** come from the Steam on your desktop. podstage can also
  [install and update Steam games](docs/games.md#install-steam-games-without-a-session)
  itself, on a server without a desktop too. An update or a mod that a session
  puts into a game's folder stays in its sandbox and is dropped once the PC
  updates the game.
- **Three sessions** run at once by default. They share one GPU, so how many run
  well depends on the card and the games.

The separation keeps things in order. It is not a barrier against hostile
software: trust a game here as you would on the desktop.

## Fits what you have

- **Your PC**: Linux with Podman, and with Steam where it has a desktop. An
  immutable distribution such as Bazzite does as well as any other. A recent GPU:
  NVIDIA RTX, AMD Radeon RX 6000 or newer, or Intel Arc. The stream server and
  the sessions' Steam come in podstage's own image. Setup adds udev rules,
  firewall ports and a user service to your system, and the uninstall removes
  them.
  [Requirements per distribution](docs/install.md#check-the-requirements)
- **Your games**: what Steam on your desktop has installed, plus games from
  Heroic (GOG and sideloaded, not Epic or Amazon), Lutris or a folder. Those
  also run in a
  [sandbox without Steam](docs/sandboxes.md#run-a-sandbox-without-steam),
  Windows games there with a Proton such as GE-Proton.
- **Your devices**:

| Device | Plays with |
|---|---|
| Steam Deck, Linux PC | the podstage client, which your PC hands out |
| any computer | the browser (Chrome, Edge, or Firefox from version 155) or [Moonlight](https://moonlight-stream.org) |
| phone, tablet | Moonlight; on Android also podstage's own app, which you [build yourself](docs/android.md) |
| TV | Moonlight on the TV or on the box connected to it |

## First stream

<a id="getting-started"></a>

<p align="center">
  <img src="docs/images/web-manage-setup-fix.png" width="32%" alt="1. Setup page: failed checks and Fix all">
  <img src="docs/images/web-invite.png" width="32%" alt="2. Invite page on the device: Install client">
  <img src="docs/images/deck-tiles.png" width="32%" alt="3. podstage client: a tile per sandbox">
</p>

1. **Set up the PC.** Download the AppImage from the
   [latest release](https://github.com/slooock-dev/podstage/releases/latest) and
   start it; the Setup page opens in your browser.

   ```bash
   chmod +x podstage-*-x86_64.AppImage
   ./podstage-*-x86_64.AppImage
   ```

   Allow access from the network, press *Fix all* (one password prompt, for the
   udev rules and the firewall), then *Build image*. After an update
   podstage builds it by itself.
2. **Connect the device.** *Devices* → *Add device* shows an address with a
   one-time code. On a Steam Deck open it in Desktop Mode, press *Install
   client* and start the file: it adds *podstage* to Steam. Every other way is in
   [docs/devices.md](docs/devices.md).
3. **Play.** Start *podstage* in Gaming Mode, open the tile `sandbox-steam`, the
   sandbox podstage begins with, and press *Steam login*. Steam updates itself
   first in a new sandbox, which takes minutes. Then your library is there.

Each step with what you see:
[docs/first-stream-on-a-deck.md](docs/first-stream-on-a-deck.md).

## I want to

- [play in the browser](docs/play.md#play-in-a-browser), with
  [Moonlight](docs/devices.md#pair-moonlight) or on
  [another Linux PC](docs/devices.md#use-the-client-on-another-linux-pc)
- [let a second person play at the same time](docs/sandboxes.md#run-several-sessions)
- [hold a LAN party on one PC](docs/sandboxes.md#hold-a-lan-party-on-one-pc)
- [add games from Heroic, Lutris or a folder](docs/games.md#add-from-a-source)
- [keep saves in step with the desktop](docs/saves.md)
- [change resolution, frame rate or bitrate](docs/play.md#change-the-stream-settings)
- [fix a stream that stutters or has no input](docs/troubleshooting.md)
- [start podstage at login, update or remove it](docs/maintain.md)
- [come from 0.9.5 or 0.10](docs/migrating-with-an-agent.md)

Every task and the reference pages: [docs/README.md](docs/README.md).

## Security

podstage is made for your home network; never forward its ports to the internet.

- No device gets in by itself: it signs in once with a short-lived code, or
  pairs Moonlight with a PIN that you enter. The web UI stays on the PC until
  you allow access from the network, and speaks plain http; the podstage client
  signs in and controls the PC over an encrypted connection.
- A new device only plays. Managing podstage, including what a game starts, is a
  right you give at the PC. Remove the devices you no longer use.

What is isolated and what is not: [docs/security-guide.md](docs/security-guide.md).

## Built on

- [moonshine](https://github.com/hgaiser/moonshine): the stream server, with
  podstage's patches in `vendor/patches/`. It brings
  [ferriscope](https://github.com/hgaiser/ferriscope), the invisible screen of a
  session and patched as well, and [tokio-enet](https://github.com/hgaiser/tokio-enet), the control
  connection.
- [Moonlight](https://moonlight-stream.org): its clients connect unchanged, and
  the podstage client speaks its protocol through
  [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c).
- [Podman](https://podman.io) runs the sessions, Steam and
  [Proton](https://github.com/ValveSoftware/Proton) the games,
  [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) Windows
  games outside Steam.

How the parts fit together: [docs/architecture.md](docs/architecture.md).

**Status**: version 0.x, developed on Bazzite (Fedora-based, KDE Plasma). An
update can ask for a new image or a restart of the sessions; the
[changelog](CHANGELOG.md) says when. The Android app is experimental.

**License**: GPL-3.0-or-later, see [LICENSE](LICENSE). Bundled projects and
earlier versions: [NOTICE](NOTICE).

**Development**: the workspace, the gate and the conventions are in
[CONTRIBUTING.md](CONTRIBUTING.md). podstage is written with AI coding
assistants; the design and the decisions come from a person, and changes are
reviewed and tested before they land.
