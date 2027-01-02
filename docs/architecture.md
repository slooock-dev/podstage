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
    clients["Browser · podstage client"] -->|LAN: http, client over TLS| serve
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

A new image is built beside the one in use, under the tag `:next`. Once its own
health check passed in a container without network, GPU or a folder of the host,
the image in use becomes `:previous` and the new one `:latest`, which sessions
start from. A build or a check that fails changes neither, and a running session
keeps the image it started with. When `:previous` is the image of the podstage
that runs and `:latest` is not, the two change places and nothing is built.

Package signatures are judged as of the archive's day: a key that expired later
still counts, an unknown key or a wrong signature fails the build. umu-launcher
is checked against a sha256. The checksums beside the compiled stream host catch
a damaged file, not a forged AppImage. `podstage web fetch-client` and the
client's update refuse a package whose checksum does not match.

An update by button replaces no file. The service fetches the AppImage and its
`.sha256` from the release page, an address fixed in the build, compares them,
and has the file say its version. It then puts it beside its own and starts a
transient unit, `podstage-update`, that runs the AppImage of now. That one holds
the jobs lock, stops the service, copies the config and the device store, and
starts the service with the new file through a drop-in in the runtime folder.
Once `hello` names the new version twice, five seconds apart, it writes the new
path into `podstage.service`: that one rename is the update. Without an answer
in two minutes it removes the drop-in, puts the copies back and starts the unit,
which still names the old file. A power cut clears the runtime folder, so the PC
starts what the unit names, and the service tidies up at its start
(`state/update.json` says what was under way). A full disk ends the trial too:
the version before starts first, and the watcher stays and tries again every 30
seconds until the change is recorded as over.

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

## The idea of an immutable system, for games

An immutable distribution ships the system as one image and keeps what is yours
apart from it. podstage does the same one floor up, on any distribution:

| Immutable system | podstage |
|---|---|
| comes as one image, not changed in place | a session's programs come as one image, whose content the podstage version fixes |
| an update is a new image, used from the next boot | an update is a new AppImage beside the old one and a new session image, used from a session's next start |
| packages of your own are a layer on top | what a session writes into a game's folder is an overlay on top of the read-only library |
| `/home` holds what is yours | a sandbox's home holds what is the player's: Steam login, settings, Proton prefixes |
| going back is booting the image before | going back is starting the AppImage before, by button or by itself when the new one does not come up: its session image is still there and takes over at once |

Outside your home folder and your user's Podman, the setup changes this, as
root and only where a check asks for it:

| What | For | After the uninstall |
|---|---|---|
| `/etc/udev/rules.d/71-podstage-session.rules`, `/etc/modules-load.d/podstage.conf` | the sessions' gamepads | gone |
| open ports in the firewall | the streams, and the web UI in your network | gone |
| mDNS in the firewall | finding the PC in the network | stays, goes with `--shared` |
| `/etc/modules-load.d/ntsync.conf`, `avahi-daemon` switched on | faster synchronization in Proton, finding the PC | stay |

## The head and the companion

The head is a rootless container with no GPU. It serves GameStream on
`host.port_base` (47989) and HTTPS five ports below, with one identity kept in
the data folder. Its app list is the sandboxes. It is on the host network while
*Access from the network* is on or a Moonlight device is paired, and the service
then publishes it over mDNS (`_nvstream._tcp`); otherwise it runs without a
network. A change of either starts it again within seconds; sessions and
their streams are not touched.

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
the compositor times the frames to arrive shortly before it. One device plays
at a time; the same or another permitted device resumes after a disconnect, for
`disconnect_grace_min` minutes, after which the app ends. A session that a
Moonlight launch started is stopped by the companion once its stream ends for
good; one started from a surface runs until stopped. Limits between sessions:
[sandboxes.md](sandboxes.md#run-several-sessions).

A second podstage client can stream beside the one that plays. It asks for a
ticket with `beside` (`watch` or `pads`); the streamer asks the player over the
control channel and answers once that one did, at the latest after 45 seconds.
The second device gets a stream of its own from the same picture and sound, with
its own encoder, keys and address binding, at most as large, as fast and with as
many bits as the player's. It is no launch: the session keeps
its mode, its app and its player. A player's client says at its launch whether
it takes the question (`lets_in`); Moonlight, a browser and an older client do
not, and a session with one of them refuses a second device at once.
`stream.json` names the second device while it is there, and `can_join` in the
state tells a client that it may ask.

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
`library_rw` option mounts the desktop's libraries read/write instead: sandbox
updates persist to the host, and such a sandbox runs alone.

`steam::shared` is the host's own library, on a host without a desktop Steam or
where `host.steam_library` names one. It is read after the desktop's libraries
and shared the same way; only the run that installs games mounts it writable, so
links in it are never followed by a mount or a write of the host. A marker file
at its root, outside `steamapps` and out of every session's reach, tells an empty
library from the mount point of a drive that is away: without it the library is
missing, nothing is retracted and nothing is installed there.

Installing, updating and removing a Steam game is an order, a line in
`state/steam-orders.json`. One process at a time works on the orders, the
service or `podstage steam`, and only while no session of the host runs:

- A remove needs no Steam: the manifest and the folder go while every Steam of
  that library is off.
- For an install or update it writes the request into Steam's own app manifest
  (`StateFlags`), then starts the sandbox's Steam with nobody connected and
  reads from the manifests how far it is. Its `steamapps` is the writable folder
  the game goes to, in place of the HOME's, so the links and manifests of a
  session's shared games are untouched. No stream can join it, and it is in no
  list of sessions.
- An update of a game of the desktop's Steam, by a `library_rw` sandbox, runs in
  the sandbox's HOME. The libraries are read-only there, as for every order of
  such a sandbox, with the folders of the ordered game and of Steam's
  redistributables mounted writable over them: Steam also updates what else it
  finds outdated, and the end of the run would cut that off in the desktop's
  library. podstage writes the desktop's manifest of that game twice, whole and
  only while the desktop's Steam is closed: the flag that an update is required
  before the run, and after it the version fields of the sandbox's manifest
  (`buildid`, the depots). The flag keeps a cut-off update from passing for a
  whole game. The sandbox's manifest starts from the desktop's: one that is
  ahead, from an update in the overlay, would make Steam take the old files for
  the new ones.
- That update is done once the sandbox's manifest names the build that waited.
  Where no newer one is known, or Steam loaded another than the awaited one, it
  is done once Steam called the game current for 30 s: before it signs in it goes
  by what it knew at its last start. The game's files are flushed to disk before
  the desktop's manifest is written. An update Steam gave up beside the ordered
  ones, over the read-only library, waits again after the run, put off by a day
  so that the next run does not load it for nothing. Steam's redistributables have no flag of their own: cut off there,
  the desktop's Steam brings them up to date at its next start.
- Each start of Steam gets one new install. A compat tool the game needs and the
  library lacks comes first, alone: Steam crashes in about half of its starts
  that bring Proton along with a game. A Steam that ends by itself is started
  once more, then the order fails. So does one that gives a download up
  (paused with an `UpdateResult`): no start of Steam goes on with that, so the
  next one loads it anew.
- Two locks say who goes first. A start holds one and waits for the other; the
  work sees that within a second, asks Steam to exit, stops its container and
  leaves the orders open. Everything else that needs the sandbox off, such as a
  rename or a delete, does the same.
- Before an order for a game of the desktop the sandbox takes over the desktop's
  compat tools and their mapping, as at a start, and the order is refused when
  Steam would load other files with them than the desktop has.
- An order is for now: the time Steam put an update off to goes from the
  manifest, and so does a pause.
- An order nothing has moved for two minutes fails: Steam waits for an answer,
  or the account may not load the game. Steam says neither in a file.
- A process that dies in the middle leaves the open order, Steam's half download
  and the running container; the next one goes on from there.
- The manifest decides right before files go: an install taken back leaves a game
  that is installed by then, a session may have finished it. `common/<dir>` stays
  while the manifest of another game names it.

What an account owns is read from the caches Steam keeps in the sandbox
(`appcache/packageinfo.vdf`, `appcache/appinfo/`), without starting it. The
second names the build each game's public branch has: a library whose manifest
has a lower one waits for an update, whether or not a Steam looked there. A game
can write them as well: sizes that do not add up and maps beyond a fixed number
of fields are not read.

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
The same port answers a TLS client with the API for the podstage client and with
the stream page, whose WebTransport and WebCodecs exist on an encrypted page
only; the web UI hands that page its ticket over `postMessage`
([security-guide.md](security-guide.md#the-certificate-warning)). The client is part of the
same AppImage and talks to the host's API only: over http until it knows the
host's certificate, over TLS from then on. `Hello.api_tls` tells it that the host
has the API there.

`GET /api/v1/library` lists every installed game of the host once: Steam's
games and the own ones, with size and update state where known, and the
sandboxes that contain each. A device that only plays reads its own sandboxes
and their games alone. A start may name one of them (`StartRequest.game`), for
this start only: on podstage's surface the launcher starts it, the way of
`autostart_game`, and on Big Picture Steam gets it once its UI is up. The
launcher starts no Steam game; the answer's `direct` says which sandbox goes
into which game. `StreamRequest.game` hands one to the Steam of a session that
runs already, through Steam's own pipe in the HOME, unless a game runs in it.
`State.host.library` and `State.host.stream_game` tell a client what the host
takes.

A session a device started for one game on Big Picture ends with that game. The
helper that launched it reads the end in Steam's `console_log.txt`, where a game
counts until its last process is gone, waits for a few quiet seconds, and writes
`launch.json` into the session's share folder; the service then stops the
session as a person would. The file can end its own session and nothing else.
See
[install.md](install.md#keep-the-service-running) and [devices.md](devices.md).

## Access

What the user decides and has to know: [security-guide.md](security-guide.md).

**Pairing and stream**

- A PIN pairs only the request it names by a random id. The host shows the
  requesting address before the name. Each pairing step runs once and in order,
  one pairing at a time: a second device that asks while one request waits fails
  both, during a handshake it is refused.
- The pairing and launch ports listen on every address while *Access from the
  network* is on or a Moonlight device is paired, and nowhere otherwise. The
  podstage client and *Play here* do not use them: they stream from the
  session's own ports.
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
- A link from another program or site comes without that cookie. The sign-in
  page asks `/` once itself and, signed in, goes on to the linked page, always
  one of this host.
- Requests must name one of this host's names or addresses in `Host`, and
  state-changing requests from a browser must come from the same origin.
- Cookies are not bound to a port: a browser sends the device token to any other
  web service on the same host name, so such a service has to be as trusted as
  podstage.
- The podstage client follows no redirect and uses no proxy: either would carry
  the token to another host.
- The API over TLS is the one over http, with the same guards, rights and limits,
  for a device with a bearer token. No cookie is read and none is set there, and
  being on the host grants nothing: a browser sends the web UI's cookies to the
  TLS side of the port too.
- The client pins the sha256 of the host's certificate at the first contact, for
  a new sign-in before the code goes out, and checks in every handshake that the
  host holds its key. Names, chain and dates are not checked: the certificate is
  self-signed and names no address. `client.json` keeps the hash (`cert`).
- A pinned host is never asked over http again. Another certificate gets no
  request before the user trusts it; a host without the API over TLS gets none
  before a new sign-in.
- An existing sign-in is pinned at the client's first start. Its first `state`
  goes out beside that hello, still over http. Where something between both
  blocks TLS, the client stays on http for the run and tries again at its next
  start.
- The web UI opened on the host signs in with a one-time ticket. The API socket
  under `$XDG_RUNTIME_DIR` is not mounted into any session.
- Only that local session and the command line change `extra_mounts`,
  `library_rw`, the sandbox folder, the game folders, the folder of the host's
  own Steam library, access from the network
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
- The routes of a playing device: its state, the game library, the check, start, stop and preview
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

**Taking over the devices of another podstage**

In code and on the wire it is a `handover`; "old" is the podstage that has the
devices, "new" the one that asks.

- New searches the network once per opened Devices page. It asks old with an
  access request marked `handover`, over TLS only; old without the API over TLS
  or without the mark (0.12) is too old. The limits of access requests hold.
- The search takes up to 64 announcements, asks each for its hello at once, two
  seconds per call, and lists the first eight that answer as podstage. Whoever
  is in the network can announce hosts that answer and fill those places, or make
  new connect to an address of their choice; it gets one hello request.
- Only a local caller of old allows: the page opened there, the command line. A
  managing device sees the question and may deny it, as a request holds the one
  place until it is answered; an allow from it is `local_only`.
- Nothing vouches for old at new: a stranger's podstage allows its own request.
  Page and command line show old's address and take the list only after the
  person said that they allowed it; no invite exists before.
- The poll after the allow brings the `web` devices once: name, right and a
  random id for this handover. No token, no device id. New gets no other route
  of old.
- New makes an invite of 256 bits per device, stored as a hash, single use, for
  30 days, and sends old the codes with its port and certificate hash. Old takes
  them once the allow was picked up, for ten minutes, with the poll secret and
  from the address the question showed; that address is the one the devices get.
  It keeps one set per allow. Without old's confirmation new takes the invites
  back: a second try succeeds or finds the list gone (`not_found`), and
  `invites_used` says that one was used by then.
- Old keeps the codes readable, since it has to hand them on: until one is used,
  old and whoever reads its files can sign in with it. Everything else new and
  old store is a hash.
- A device reads its own offer in `state`, only over TLS with its bearer token.
  An offer ends when the device says it is done, when the device is removed or
  may do less than before, and after 30 days.
- The client takes offers only from a state it asked for over the pinned
  connection. It connects to the offered address, accepts the offered certificate
  alone and sends nothing before. A PC it knows is never changed, and with 16 PCs
  offers wait.
- A device only plays at new. One that manages at old manages new too where the
  local caller of new, who also began the handover, asks for it per device.
  Removing or lowering a managing device at new ends the open invites with the
  live code.
- First contact between both hosts: new does not know old's certificate, old sees
  new's address only. The check number comes from old and names the request; who
  stands between both at that moment can pass it on, read the list and use the
  codes.
- Files under `state/web/`: `handover_invites.json` at new,
  `handover_offers.json` at old, each gone with its last entry. The flow between
  request and codes is in memory: one at a time, gone with a restart or after ten
  minutes.

**Stream page**

- On the web port a TLS client gets the stream page of *Play here*: a fixed list
  of files, readable by anyone who reaches the port, beside the API and the
  client's package. No page of the web UI is there, and no cookie is read.
- The page gets its ticket from the web UI that opened it. The ticket crosses
  the LAN over http: https is there because browsers require it for the stream,
  not to protect the web UI.
- The key lies in `~/.local/share/podstage/host/stream-page.json`, readable by
  your user only, valid for ten years. The API over TLS uses the same one: a new
  key makes every podstage client ask. `podstage uninstall` removes it.

## Rejected designs

- **A dedicated runtime user.** Gaming distros grant the desktop user
  `uinput` anyway, revoking ACLs does not revoke open file descriptors, and
  the attacker it would defend against already owns the desktop UID. Not
  worth a root service, ACL upkeep and a second image store.

## See also

- [security-guide.md](security-guide.md)
- [CONTRIBUTING.md](../CONTRIBUTING.md): workspace, contracts and the gate
