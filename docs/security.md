# Security

What podstage isolates, what it does not, and who can do what. In short: a
trusted LAN, one user, and a container for compatibility rather than
containment.

## Network

podstage is built for a local, trusted network. The stream, the pairing
endpoints, sunshine's web UI and the podstage web service listen on the LAN
and belong nowhere else: never forward their ports to the internet, never
run them on a network you do not control.

- Streaming requires a completed Moonlight pairing on both backends.
- moonshine's PIN endpoint has no authentication; that is upstream's design.
- The web service speaks plain http. Codes, tokens and everything a device
  sends cross the LAN unencrypted.

## Web devices

A signed-in device has the same rights as you at the desktop app:

- It can start any program as your user. A game entry sets the program, its
  arguments, its environment and its writable folders, and a session runs
  it. Treat a device token like a shell login.
- Revoke a lost or retired device: Manage → Devices, the desktop app's
  *Add device* dialog, or `podstage web revoke <device>`. A revoke applies to
  the next request and ends every token of the device, a client linked to it
  with *Download client* included.
- `[web] bind = "127.0.0.1"` keeps the service off the LAN; `podstage web
  disable` removes it.

What the service guards: a code is single use, valid 15 minutes, and void
after five wrong tries. The host stores only sha256 hashes of codes and
tokens (files 0600, folder 0700). Requests must name one of this host's
names or addresses in `Host`, and state-changing requests from a browser
must come from the same origin. Cookies are not bound to a port: a browser
sends the device token to any other web service on the same host name, so
trust every service on the host as you trust podstage. Root steps are never run from the web: the
web UI shows the command instead. The folder picker lists only your home,
`game_dirs` and the Steam libraries, and no sandbox HOMEs. The podstage client
follows no redirect and uses no proxy, either would carry the token to
another host.

## The container

Everything runs as your user; after the one-time setup nothing needs root.
The container is a compatibility sandbox, not a security boundary: it shares
your network and the real `/dev/uinput`.

- Steam libraries and the read-only folders of non-Steam games are overlay
  lowerdirs: a hostile game cannot modify host game files, and its writes
  stay in per-sandbox storage.
- Exceptions written directly: the per-sandbox `library_rw` option, `:rw`
  folders, a umu prefix and the prefix of a taken-over game.
- Otherwise treat games with the same trust you would on the desktop.
- Sandboxes hold logged-in Steam credentials. Do not share or publish them.

## Supply chain

The images are built locally, from a digest-pinned base, a sha256-verified
sunshine package, a sha256-verified umu-launcher zipapp and a pinned
moonshine commit. Releases ship the AppImage with a `.sha256`;
`podstage web fetch-client` and the podstage client's update refuse a package
whose checksum does not match.

## See also

- [web.md](web.md)
- [architecture.md](architecture.md)
- [client.md](client.md)
