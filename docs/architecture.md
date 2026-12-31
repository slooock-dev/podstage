# Architecture

How podstage is put together: a layer between your Linux installation and the
virtual gaming PCs it runs. This page names the parts, what a session start
does, and how the network, the sandbox, the game library and client input are
isolated.

```mermaid
flowchart LR
    subgraph host["Host · Linux · rootless podman"]
        serve["podstage serve<br/>web UI · API · tray"]
        head["head container<br/>pairing · app list · launch"]
        libs[("Steam libraries")]
        home[("Sandbox $HOME")]
        subgraph session["Session container, one per sandbox"]
            stream["podstage-host<br/>compositor · encoder · stream"]
            game["Steam Big Picture or launcher → game"]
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
| Session container | `podstage-host session` | one per running sandbox: compositor, encoder and stream, Steam or the launcher as the compositor's app |
| CLI | `podstage` | every operation as a command |
| Clients | web UI, `podstage-remote` with `podstage-play`, Android app, Moonlight | start, stop and stream |

The CLI, the web API and the tray call the same operations in the core crate, so
a refusal (a running session, a host lock, the desktop Steam on the same
account) reads the same everywhere. Surfaces carry a blocker code and word it
themselves.

The host binary is a static Rust program. The session image holds
`podstage-host`, which builds on a third-party stream library
([NOTICE](../NOTICE)), and the launcher, both from the sources and patches
pinned under `vendor/`.

The podstage version fixes the content of the image: the base image by digest,
every package from archive.archlinux.org as it was on one day, the sources by
commit. The image is built on your machine. The AppImage brings the stream host,
the launcher and the Vulkan layer compiled, made by the same stage of the image
recipe that would compile them on your machine. `podstage runtime build` takes
them only if their stamp names the sources of this podstage and the right
checksum of every file. Otherwise, and always from a checkout or the control
container, the build compiles them.

Package signatures are judged as of the archive's day: a key that expired later
still counts, an unknown key or a wrong signature fails the build. umu-launcher
is checked against a sha256. The checksums beside the compiled stream host catch
a damaged file, not a forged AppImage. `podstage web fetch-client` and the
client's update refuse a package whose checksum does not match.

| | Component | Role |
|---|---|---|
| Host | [podman](https://podman.io) (rootless) · [pasta](https://passt.top) | one container per session, as your user, with its own network |
| | `podstage` (Rust, static) | CLI, web service, tray, web UI |
| | udev rules · avahi · OverlayFS | client input on its own devices, mDNS, read-only game libraries |
| Container | Steam · [Proton](https://github.com/ValveSoftware/Proton) | the session itself |
| | `podstage-host` | compositor ([ferriscope](https://github.com/hgaiser/ferriscope)), Vulkan Video encode, stream |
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
mode. The podstage client reports the refresh of a display with a fixed rate
that fits the stream (Wayland, and the Deck's Gaming Mode; not with V-Sync), and
the compositor times the frames to arrive shortly before it. One device streams
at a time; the same or another permitted device resumes after a disconnect, for
`disconnect_grace_min` minutes, after which the app ends. A session that a
Moonlight launch started is stopped by the companion once its stream ends for
good; one started from a surface runs until stopped. Limits between sessions:
[sandboxes.md](sandboxes.md#run-several-sessions).

The container is disposable. The sandbox (Steam login, settings, prefixes,
saves) stays on disk and is what the next session starts from.

## Network

Each session has its own network namespace (pasta). Its stream ports are
published on the host: RTSP over TCP, video, control, audio and the browser
stream over UDP, in a block derived from the sandbox's port
([configuration.md](configuration.md#ports)).

With more than one sandbox the sessions also share a LAN of their own
(`session_lan`, on by default), so games in them find each other by broadcast,
multicast or address:

- The switch is `podstage-lan`, a container of the session image without network
  or capabilities that holds a bridge. The first session starts it, and it ends
  some seconds after the last one, however that ended.
- Each session gets a second NIC, `lan0`, made from the host with `podman
  unshare`, `nsenter` and `ip` after its container runs and before anything is
  launched in it. The container needs no capability or device for it.
- The range is a private /24 that overlaps no route of the host. A sandbox keeps
  its address in it, and the session's host name, `ps-<sandbox>`, resolves to
  it. Broadcast and multicast leave over `lan0`; the default route and the
  stream stay on pasta. `lan0` has no IPv6 address; IPv6 multicast still
  passes.
- A session whose NIC cannot be made runs without the LAN. The log names the
  cause, and the session shows a line in the web UI, the client and
  `podstage session status`.

A session does not receive:

- connections or broadcasts from the desktop, the host's network or another
  PC: they are not on the sessions' LAN,
- host services under the host's LAN address; only `host.containers.internal`
  reaches them.

Playing with those goes through Steam online or published ports.

The streamer takes no client from the sessions' LAN: no handshake, video, audio,
control stream or browser stream.

## Sandboxes

A sandbox is one virtual gaming PC on disk: an isolated `$HOME` for one
streaming Steam, under `~/.local/share/podstage/homes/`. Steam is
single-instance per HOME, so a separate HOME is what lets it run next to the
desktop Steam and next to other sessions; it also separates logins, settings and
Steam Input layouts. Sandboxes are gigabytes large and hold logged-in
credentials. Working with them: [sandboxes.md](sandboxes.md).

## Game library

The provisioner shares installed games without copying them: it links
`steamapps/common/<dir>` from the host library and copies the app manifest,
while `compatdata/<appid>` (the Proton prefix) stays per sandbox.

Host libraries mount as overlay lowerdirs. The host library is read-only; writes
go to a per-sandbox upper under `~/.local/share/podstage/overlays/`, never
inside the HOME volume. Once the host manifest overtakes the sandbox's, the
provisioner purges that app's upper; a stale upper would otherwise shadow the
newer host files. While both manifests name the same version, it removes from
the upper only what the overlay shows the same without: files with the host's
bytes, mode and owner, whiteouts that hide nothing, folders that became empty.
A folder the overlay does not merge with the host's (an opaque one) stays
whole. The comparison takes at most 30 s per start. The per-sandbox
`library_rw` option mounts the libraries read/write instead: sandbox updates
persist to the host, and such a sandbox runs alone.

## Input isolation

- The app sandbox gets device nodes from an allowlist by device class and kernel
  name: the GPU's (`/dev/dri`, NVIDIA's, `/dev/kfd`, `/dev/dxg`), `/dev/fuse`,
  `/dev/ntsync` and the session's own pads. Every other device stays out, also
  of a kind the list does not know: other HID and USB devices, security keys,
  cameras, sound devices, terminals, serial ports, I2C, disks, clocks, `kvm`,
  `tun`, `rfkill`. A node bound for a device that is unplugged during a session
  can reach the next device the kernel gives its number.
- Sound runs on a PipeWire instance inside the container.
- Client input enters the session's own compositor. Gamepads are kernel
  devices that the session streamer creates; its app sandbox (bwrap) sees only
  its own `/dev/input`, and a CUSE proxy stands in for `/dev/uinput` so that
  Steam Input can create its virtual controllers.
- The gamepads belong to root, and so do the devices an app makes through the
  proxy. A generated udev rule opens them, and `uinput`, `uhid` and `cuse`, to
  one group through an access list entry (`setfacl`): 2900 in the session
  container (`--group-add`), on the host a number of your range in
  `/etc/subgid`. No program of the desktop is in that group, a running desktop
  Steam included. The entry stays through a user switch and with nobody at the
  seat. Owner and group stay root because udev takes no account there that is no
  system account.
- The rule also takes these devices from the seat, from libinput and from
  joystick detection.
- This keeps programs apart, it does not hold off malware: a program of your
  user can enter the group through a user namespace of its own, as podman does.
- A session on its own network receives no udev events, so the streamer watches
  `/dev` and `/dev/input` with inotify; hotplugged pads appear in the session.
- Installing the udev rule and loading `uinput`, `uhid` and `cuse` is one root
  step. The rule holds the number of one user's range: podstage serves one user
  per host, the one who ran the setup last, and a changed range needs the step
  again. The doctor compares both.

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
The same port answers a TLS client with the stream page, whose WebTransport and
WebCodecs exist on an encrypted page only; the web UI hands that page its ticket
over `postMessage` ([security.md](security.md#the-certificate-warning)).
The client is part of the same AppImage and talks to the host's API only. See
[install.md](install.md#keep-the-service-running) and [devices.md](devices.md).

## Access

What the user decides and has to know: [security.md](security.md).

**Pairing and stream**

- A PIN pairs only the request it names by a random id. The host shows the
  requesting address before the name. Each pairing step runs once and in order,
  one pairing at a time: a second device that asks while one request waits fails
  both, during a handshake it is refused.
- The pairing ports listen on every address while podstage runs and the session
  image is built, whatever *Access from the network* says.
- A session answers the stream handshake of Moonlight and the podstage client,
  sends video and audio and takes control traffic only at the address of the
  launch or resume; without one, nothing is sent or accepted. The binding is to
  an IP address: any program that sends from it counts as the client.
- The streamer serves no web pages and opens no port for a client microphone. The
  browser stream could carry one; podstage's stream page does not record.
- A program in a session can read the session's own settings, its ports among
  them. With access from the network on they hold the host's name and all its
  IPv4 addresses, those of VPN and container networks included: the origins
  *Play here* may come from.

**Sign-in**

- A code has 6 characters, letters and digits without look-alikes. It is single
  use, valid 15 minutes and void after five wrong tries; one invite is live at a
  time.
- The device token is a cookie (`HttpOnly`, `SameSite=Strict`, one year) for
  browsers and a bearer token for the podstage client. The host stores only
  sha256 hashes of codes and tokens.
- Requests must name one of this host's names or addresses in `Host`, and
  state-changing requests from a browser must come from the same origin.
- Cookies are not bound to a port: a browser sends the device token to any other
  web service on the same host name, so such a service has to be as trusted as
  podstage.
- The podstage client follows no redirect and uses no proxy: either would carry
  the token to another host.
- The web UI opened on the host signs in with a one-time ticket. The API socket
  under `$XDG_RUNTIME_DIR` is not mounted into any session.
- Only that local session and the command line change `extra_mounts`,
  `library_rw`, the sandbox folder, the game folders, access from the network
  and the login start, and quit podstage. Root steps run behind pkexec; a device
  gets the command to run on the host. A device's file picker lists the
  configured game folders only.

**What a device may do**

- A web device has the right `play` or `manage`; a Moonlight always plays. A
  record without the field `right` in `auth/devices.json` manages; the field is
  written for playing devices only.
- The route table names the caller of every route: anyone, a device, a device
  that manages, or the host. A route that names none is for managing devices.
  The service compares it with the device's right before a handler runs, and
  once more after a request body arrived; a refusal is `manage_only`.
- The routes of a playing device: its state, the check, start, stop and preview
  of a session, the Steam login over the stream, *Play here* and the client's
  ticket, the jobs it started itself, and signing itself out. The state names no
  other sandbox or session to it, a job carries no log, and a refusal no path of
  the host: the service's log has the whole text. Of the other devices it reads
  only the name of the one that streams a sandbox both open.
- The sandboxes of a new device come with the allow, the code or the PIN
  (`sandboxes`: a list, or null for every one, also later ones). A request
  without the field gives what its caller opens. Until the device picks its
  token up, the list follows a renamed or removed sandbox like that of a
  signed-in device; emptied, it opens none.
- Only the host lets a device manage: with a request, a code or later. A
  managing device lets others in for playing only, lowers and removes.
- A lowered device is refused at its next request. Its stream goes on, and so
  does a job of it that already runs.
- Removing a device, or taking a sandbox away from it, ends its stream of it
  within seconds. The session runs on like after a disconnect. The Moonlights a
  playing device paired go with it, and open no sandbox it does not open.
- Removing, lowering or limiting a managing device also ends the live code and
  the allowed requests nobody picked up, in the same step and whoever made them:
  neither names its giver.

**Access requests**

- A request can do nothing until it is allowed. The host shows the connection's
  own address beside the name and the check number.
- The token goes once, in the answer to the poll of the request's holder, who
  alone knows the poll secret. The id the host shows proves nothing.
- One request waits at a time, for 5 minutes; an address may ask once per 30 s,
  and not for 5 minutes after a deny. Any device on the LAN can hold that slot;
  the invite code still works then.
- A client killed while waiting leaves its request until it expires. One killed
  after the allow is in the device list without a working client: revoke it.
- Switching the requests off (`[web] access_requests`) refuses new ones and
  denies the pending one.

**Stream page**

- On the web port a TLS client gets the stream page of *Play here*: a fixed list
  of files, readable by anyone who reaches the port. No API, no sign-in, no
  cookie or token is read there.
- The page gets its ticket from the web UI that opened it. The ticket crosses
  the LAN over http: https is there because browsers require it for the stream,
  not to protect the web UI.
- The key lies in `~/.local/share/podstage/host/stream-page.json`, readable by
  your user only, valid for ten years. `podstage uninstall` removes it.

## Rejected designs

- **A dedicated runtime user.** Gaming distros grant the desktop user
  `uinput` anyway, revoking ACLs does not revoke open file descriptors, and
  the attacker it would defend against already owns the desktop UID. Not
  worth a root service, ACL upkeep and a second image store.

## See also

- [security.md](security.md)
- [CONTRIBUTING.md](../CONTRIBUTING.md): workspace, contracts and the gate
