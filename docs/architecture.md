# Architecture

How podstage is put together: the parts, what a session start does, and how
the network, the sandbox, the game library and client input are isolated.

```mermaid
flowchart LR
    subgraph host["Host · Linux · rootless podman"]
        serve["podstage serve<br/>web UI · API · tray"]
        head["head container<br/>pairing · app list · launch"]
        libs[("Steam libraries")]
        home[("Sandbox $HOME")]
        subgraph session["Session container, one per sandbox"]
            stream["podstage-host<br/>compositor · encoder · stream"]
            game["gamescope → Steam Big Picture → game"]
            game -->|captured| stream
        end
        serve -->|start · stop| session
        serve --- head
        libs -.->|read-only overlay| game
        home -.->|mounted| game
    end
    clients["Browser · podstage client"] -->|LAN, http| serve
    moonlight["Moonlight"] -->|GameStream| head
    stream -->|stream| clients
    stream -->|stream| moonlight
```

## Parts

| Part | Where | Responsibility |
|---|---|---|
| Service | `podstage serve` | web UI and HTTP API under `/api/v1`, tray, companion |
| Head container | `podstage-host head` | the one GameStream endpoint: pairing, app list, launch; stores nothing |
| Session container | `podstage-host session` | one per running sandbox: compositor, encoder, stream, gamescope with Steam or the launcher |
| CLI | `podstage` | every operation as a command |
| Clients | web UI, `podstage-remote` with `podstage-play`, Android app, Moonlight | start, stop and stream |

The CLI, the web API and the tray call the same operations in the core crate, so
a refusal (a running session, a host lock, the desktop Steam on the same
account) reads the same everywhere. Surfaces carry a blocker code and word it
themselves.

The host binary is a static Rust program. The session image holds
`podstage-host`, which builds on a third-party stream library ([NOTICE](../NOTICE)), and the launcher. Both
are compiled when the image is built, from the sources and patches pinned under
`vendor/`.

| | Component | Role |
|---|---|---|
| Host | [podman](https://podman.io) (rootless) · [pasta](https://passt.top) | one container per session, as your user, with its own network |
| | `podstage` (Rust, static) | CLI, web service, tray, web UI |
| | udev rules · avahi · OverlayFS | client input on its own devices, mDNS, read-only game libraries |
| Container | [gamescope](https://github.com/ValveSoftware/gamescope) · Steam · [Proton](https://github.com/ValveSoftware/Proton) | the session itself |
| | `podstage-host` | compositor, Vulkan Video encode, stream |
| | `podstage-launcher` | the podstage surface |
| | [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) | non-Steam games with Proton outside Steam |
| Client | [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c) · FFmpeg · SDL3 | `podstage-play` |

## The head and the companion

The head is a rootless container on the host network with no GPU. It serves
GameStream on `host.port_base` (47989) and HTTPS five ports below, with one
identity kept in the data folder. Its app list is the sandboxes. While it runs,
the service publishes the host over mDNS (`_nvstream._tcp`).

The companion is part of `podstage serve`: it keeps the head running, pushes the
device and app lists to it, answers its launch, resume and cancel calls and
handles requests from the in-session launcher. Without the service there is no
head, so no Moonlight pairing or launch; `podstage session start` and `stop`
work without it.

## A session

Several sessions run at once, one per sandbox, up to `host.max_sessions`. A
start, from any surface:

1. takes the sandbox's lock; a second start or stop of it is refused as busy,
2. checks the gates: setup, image, other sessions, host locks, the desktop
   Steam, the account, shared writable folders,
3. provisions the sandbox's Steam library and writes its non-Steam shortcuts,
4. builds the `podman run` command and starts the container,
5. waits for the streamer's hello.

Inside, the compositor and the app start with the first launch, in the client's
mode. One device streams at a time; the same or another permitted device
resumes after a disconnect, for `disconnect_grace_min` minutes, after which
the app ends. A session that a Moonlight launch started is stopped by the
companion once its stream ends for good; one started from a surface runs until
stopped. Limits between sessions: [sandboxes.md](sandboxes.md#run-several-sessions).

The container is disposable. The sandbox (Steam login, settings, prefixes,
saves) stays on disk and is what the next session starts from.

## Network

Each session has its own network namespace (pasta). Its stream ports are
published on the host: RTSP over TCP, video, control, audio and the browser
stream over UDP, in a block derived from the sandbox's port
([configuration.md](configuration.md#ports)).

A session therefore does not receive:

- inbound LAN connections to a server inside it,
- LAN broadcast discovery, so sessions on one host do not find each other in
  Steam's LAN list,
- host services under the host's LAN address; only `host.containers.internal`
  reaches them.

Playing together goes through Steam online or published ports.

## Sandboxes

Each sandbox is an isolated `$HOME` for one streaming Steam, under
`~/.local/share/podstage/homes/`. Steam is single-instance per HOME, so a
separate HOME is what lets it run next to the desktop Steam and next to other
sessions; it also separates logins, settings and Steam Input layouts.
Sandboxes are gigabytes large and hold logged-in credentials. Working with
them: [sandboxes.md](sandboxes.md).

## Game library

The provisioner shares installed games without copying them: it links
`steamapps/common/<dir>` from the host library and copies the app manifest,
while `compatdata/<appid>` (the Proton prefix) stays per sandbox.

Host libraries mount as overlay lowerdirs. The host library is read-only; writes
go to a per-sandbox upper under `~/.local/share/podstage/overlays/`, never
inside the HOME volume. Once the host manifest overtakes the sandbox's, the
provisioner purges that app's upper; a stale upper would otherwise shadow the
newer host files. The per-sandbox `library_rw` option mounts the libraries
read/write instead: sandbox updates persist to the host, and such a sandbox runs
alone.

## Input isolation

- Client input enters the session's own compositor. Gamepads are kernel
  devices that the session streamer creates; its app sandbox (bwrap) sees only
  its own `/dev/input`, and a CUSE proxy stands in for `/dev/uinput` so that
  Steam Input can create its virtual controllers.
- A generated udev rule gives your user those devices and tells the desktop
  compositor to skip them. A desktop Steam still opens some of them, which is
  why a session start closes it (`close_desktop_steam`, on by default).
- A session on its own network receives no udev events, so the streamer watches
  `/dev` and `/dev/input` with inotify; hotplugged pads appear in the session.
- Installing the udev rules and loading `cuse` is a root step.

## CPU under load

Two slices of the user manager, beside `app.slice`, hold the stream path.
`podstageforwarder.slice` takes the scope of each session's conmon and pasta;
its `CPUWeight` is set to the maximum at each session start, so the forwarder
runs when it wakes, and its CPU use is bounded by the stream's traffic.
`podstage.slice` takes the session and head containers at the default weight,
as `app.slice` and `user.slice`. The audio clock runs inside the session container and has
that weight. Under podman's cgroupfs manager neither slice is used: a container
without a cgroup of its own runs in conmon's, which must not be the
forwarders'. Load outside the user manager (a TTY or ssh login) competes with
the whole of it.

## Web service and clients

`podstage serve` listens on `127.0.0.1` always, on the LAN only with access from
the network on, on port 47800. It runs as the user unit `podstage.service`,
started on demand. Browsers and the podstage client sign in with a one-time
code and get a device token; the web UI opened on the host is a local session.
The client is part of the same AppImage and talks to the host's API only. See
[install.md](install.md#keep-the-service-running) and [devices.md](devices.md).

## Rejected designs

- **A dedicated runtime user.** Gaming distros grant the desktop user
  `uinput` anyway, revoking ACLs does not revoke open file descriptors, and
  the attacker it would defend against already owns the desktop UID. Not
  worth a root service, ACL upkeep and a second image store.

## See also

- [security.md](security.md)
- [CONTRIBUTING.md](../CONTRIBUTING.md): workspace, contracts and the gate
