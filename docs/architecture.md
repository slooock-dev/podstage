# Architecture

How podstage is put together: the layers, what a session start does, and how
the sandbox, the game library and client input are isolated. Run flags and
image internals are in [containers/runtime/README.md](../containers/runtime/README.md).

## Layers

| Layer | Where | Responsibility |
|---|---|---|
| Desktop app | `src/podstage/ui/` | PyQt6 window: Session, Sandboxes, Games, Setup, Logs, Devices |
| CLI | `src/podstage/cli.py` | every operation as a command |
| Web service | `src/podstage/web/`, `assets/web/` | `podstage serve`: HTTP API under `/api/v1`, the Play and Manage views |
| Client | `src/podstage/client/`, `assets/client/` | the Linux client made for the Steam Deck, over the web API |
| Actions | `src/podstage/core/actions/` | the operations all surfaces call, with their rules and refusals |
| Core | `src/podstage/core/` | runtime, provisioner, udev, monitor, games, save sync, doctor |
| Images | `containers/runtime/`, `containers/moonshine/` | the streaming sandbox per backend |

One action serves every surface: the CLI, the desktop app and the web routes
call the same function, so a refusal (a running session, a host lock, the
desktop Steam on the same account) reads the same everywhere. An action
marked `@public` is reachable over the web; `tests/test_web_parity.py` keeps
actions, routes and Manage pages in step.

## A session

One session runs at a time. A start, from any surface:

1. takes the session lock; a second start or stop from another process is
   refused as busy,
2. checks the gates: setup, the image, a running session, host locks, the
   desktop Steam,
3. provisions the sandbox's Steam library and writes its non-Steam shortcuts,
4. builds the `podman run` command in `core/runtime.py`, the single place for
   container flags, and starts the container,
5. inside: compositor, gamescope, Steam Big Picture, the backend, a
   performance probe.

The container is disposable. Stopping tears it down; the sandbox (Steam
login, settings, prefixes, saves) stays on disk and is what the next session
starts from. Config writes from several processes go through a file lock
(`config.update`), so a change from the web and one from the desktop app
both survive.

## Sandboxes

Each sandbox is an isolated `$HOME` for one streaming Steam, under
`~/.local/share/podstage/homes/` (`homes/` in a checkout). Steam is
single-instance per HOME, so a separate HOME is what lets it run next to the
desktop Steam; it also separates logins, settings and Steam Input layouts.
Sandboxes are gigabytes large and hold logged-in credentials.

## Game library

The provisioner shares installed games without copying them: it links
`steamapps/common/<dir>` from the host library and copies the app manifest,
while `compatdata/<appid>` (the Proton prefix) stays per sandbox.

Host libraries mount as overlay lowerdirs. The host library is read-only;
writes go to a per-sandbox upper under `~/.local/share/podstage/overlays/`,
never inside the HOME volume. Once the host manifest overtakes the
sandbox's, the provisioner purges that app's upper; a stale upper would
otherwise shadow the newer host files. The per-sandbox `library_rw` option
mounts the libraries read/write instead: sandbox updates persist to the
host, and the host manifest lags until the host Steam's next update pass.

## Input isolation

- Client input devices (the backend's virtual pads, mice, keyboards) are
  pinned to a dedicated seat by a udev rule; the compositor in the container
  is pointed at that seat by a `libseat` shim. Client input cannot reach the
  desktop, and desktop input cannot reach the session.
- A rootless user namespace receives no udev events. The seat shim fakes the
  compositor's udev monitor through inotify, and SDL uses its inotify
  fallback, so hotplugged pads appear in the session.
- A generated per-user udev OWNER rule gives the container access to those
  devices and `/dev/uinput`. Installing the two rules is the only root step.

## Web service and clients

`podstage serve` is a stdlib HTTP server on port 47800, run as the user unit
`podstage-web.service`. Browsers and the podstage client sign in with an
invite code and get a device token. The client is a separate entry point of the
same AppImage; it uses the host's API and Moonlight, and imports nothing of
the host's core except the binary VDF codec. See [web.md](web.md) and
[client.md](client.md).

## Rejected designs

- **A dedicated runtime user.** Gaming distros grant the desktop user
  `uinput` anyway, revoking ACLs does not revoke open file descriptors, and
  the attacker it would defend against already owns the desktop UID. Not
  worth a root service, ACL upkeep and a second image store.

## See also

- [backends.md](backends.md)
- [security.md](security.md)
- [containers/runtime/README.md](../containers/runtime/README.md)
