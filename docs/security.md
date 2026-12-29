# Security

What podstage isolates, what it does not, and who can do what. In short: a
trusted LAN, one user, and a container for compatibility rather than
containment.

## Network

podstage is built for a local, trusted network. The stream, the pairing
endpoints and the web service listen on the LAN and belong nowhere else: never
forward their ports to the internet, never run them on a network you do not
control.

- Streaming requires a completed pairing (Moonlight) or a signed-in device
  (podstage client, browser).
- Pairing: the PIN is entered on the host, a signed-in device or the CLI, and
  pairs only the request it names by a random id. The host shows the requesting
  address before the name. Each pairing step runs once and in order, one pairing
  at a time: a second device that asks while one request waits fails both, and
  during a handshake it is refused.
- A session answers the stream handshake of Moonlight and the podstage client
  only from the address of the launch or resume, sends video and audio only
  there and takes control traffic only from there. Without that address
  nothing is sent or accepted. The binding is to an IP address: any program
  that sends from it counts as the client.
- The session's streamer serves no web pages, offers no client microphone and
  publishes no microphone port. The browser stream page ships only in the
  Android app.
- The web service speaks plain http. Codes, tokens and everything a device sends
  cross the LAN unencrypted. Access from the network is off until you allow it.

## Web devices

A signed-in device can do almost everything you can:

- It can start any program as your user. A game entry sets the program, its
  arguments, its environment and its writable folders, and a session runs it.
  Treat a device token like a shell login.
- Revoke a lost or retired device: Manage → Devices or `podstage web revoke
  <device>`. A revoke applies to the next request.
- A device's sandbox rights limit what it plays. They are no security boundary:
  every web device can still open Manage.
- Only the host itself changes host paths (`extra_mounts`, `library_rw`, the
  sandbox and game folders), LAN access, the login start and quits podstage.
  Root steps are never run for a device; it gets the command to run on the host.
- *Allow access from the network* off (`[web] lan`) keeps the service on
  `127.0.0.1`.

What the service guards: a code is single use, valid 15 minutes, and void after
five wrong tries. The host stores only sha256 hashes of codes and tokens.
Requests must name one of this host's names or addresses in `Host`, and
state-changing requests from a browser must come from the same origin. Cookies
are not bound to a port: a browser sends the device token to any other web
service on the same host name, so trust every service on the host as you trust
podstage. A device's file picker lists only the configured game folders. The
podstage client follows no redirect and uses no proxy, either would carry the
token to another host.

The local web session on the host signs in with a one-time ticket, and the API
socket under `$XDG_RUNTIME_DIR` is not mounted into any session.

## Limits of the web UI

- **Root steps run only in a local session**, behind pkexec. A device gets the
  command to run on the host instead.
- **Host paths are host-only.** `extra_mounts`, `library_rw`, the sandbox
  folder, the game folders, access from the network and the login start change
  only on the host. A device's file picker lists the configured game folders
  only.
- **Codes and tokens**: a code is 6 characters, letters and digits without
  look-alikes; one invite is live at a time. The token is a cookie (`HttpOnly`,
  `SameSite=Strict`, one year) for browsers and a bearer token for the podstage
  client.
- **Uploads**: art takes PNG or JPEG up to 16 MiB; own copies are editable in
  the browser up to 500 KiB.
- **Plain http.** Use it on a LAN you trust.

## Access requests

A client or a browser on the sign-in page without a code can ask for access. It
is answered on the Devices page, in the tray, or with `podstage web allow|deny
<id>`.

- A request can do nothing until it is allowed. It carries a device name; the
  host shows it with the connection's own address and a two-digit check number
  the requester shows too. Allow only when both numbers match.
- The token goes once, in the answer to the poll of the request's holder, who
  alone knows the poll secret. The id the host shows proves nothing.
- One request waits at a time, for 5 minutes; an address may ask once per 30 s,
  and not for 5 minutes after a deny. Any device on the LAN can hold that slot:
  the invite code and the off switch remain.
- A client killed while waiting leaves its request until it expires; deny it, or
  let it run out.
- A device whose pickup got lost (the client died after the allow) is in the
  device list without a working client: revoke it.
- Switching *Allow access requests* off (`[web] access_requests`) refuses new
  requests and denies the pending ones.

## The container

Sessions run as your user; after the one-time setup nothing needs root. The
container is a compatibility sandbox, not a security boundary.

- Each session has its own network namespace; only its stream ports are
  published.
- The session's sound runs on a PipeWire instance inside its container. No host
  sound server is reached.
- Of the host's devices games get only the GPU's nodes (`/dev/dri`, NVIDIA's,
  `/dev/kfd`, `/dev/dxg`), `/dev/fuse`, `/dev/ntsync` and the session's own
  pads, from an allowlist by device class and kernel name. Every other device
  stays out, also of a kind the list does not know: the host's other HID and
  USB devices (controllers, mice, keyboards, security keys), its cameras,
  sound devices, terminals and serial ports, I2C and other buses, disks,
  clocks, `kvm`, `tun` and `rfkill`. A node bound for a device that is
  unplugged during a session can reach the next device the kernel gives its
  number.
- Steam libraries and the read-only folders of non-Steam games are overlay
  lowerdirs: a hostile game cannot modify host game files, and its writes stay
  in per-sandbox storage.
- Exceptions written directly: the per-sandbox `library_rw` option, `:rw`
  folders, a umu prefix and the desktop's prefix of a game that uses it.
- A desktop Steam that runs beside a session opens the session's Xbox, Switch,
  DualSense and app-made pads and is driven by their input; a session start
  closes it unless you turn `close_desktop_steam` off. A DualSense it opens at
  any time, the others when they appear while it runs.
- Otherwise treat games with the same trust you would on the desktop.
- Sandboxes hold logged-in Steam credentials. Do not share or publish them.

## Supply chain

The images are built locally from a digest-pinned base, a sha256-verified
umu-launcher and the streaming host compiled from vendored sources at pinned
versions with the patches of `vendor/patches/`. Releases ship the AppImage with a
`.sha256`; `podstage web fetch-client` and the podstage client's update refuse a
package whose checksum does not match.

## See also

- [devices.md](devices.md)
- [architecture.md](architecture.md)
- [configuration.md](configuration.md#ports)
