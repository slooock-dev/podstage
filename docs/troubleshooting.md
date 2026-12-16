# Troubleshooting

Symptom, cause and fix, grouped by area. Start with `podstage doctor` (or the
Setup page): most problems show up there with a fix.

<p align="center">
  <img src="images/app-setup-fix.png" width="70%" alt="Setup page with a warning and its fix button">
</p>

## Streaming and input

- **Client input controls the desktop, or the stream has no input.** Both
  udev rules must be installed: the seat rule pins the streaming devices to a
  dedicated seat, the generated owner rule makes them and `/dev/uinput`
  accessible to the container. Install both from the Setup page. If
  `/dev/uinput` stays unwritable afterwards, run
  `sudo udevadm trigger --sysname-match=uinput`.
- **A host-installed Sunshine has no keyboard or mouse.** podstage's rules
  match sunshine's virtual devices by name (`Sunshine*`, `libvirtualhid*`,
  `*passthrough*`) and move them off the desktop seat, so a Sunshine on the
  host loses them while the rules are installed.
- **Moonlight cannot auto-discover the host.** Open mDNS in the firewall
  (`firewall-cmd --add-service=mdns`, offered as a Setup fix). Pairing by IP
  always works, as long as the sandbox's Moonlight port block is open too,
  which Setup checks separately.
- **moonshine pairing ends with *pairing not completed*.** moonshine takes
  the PIN only together with the id of the Moonlight that asks, and Moonlight
  6 keeps a random id per install. The podstage client sends its
  Moonlight's id. The desktop app, the web UI and `podstage session pair`
  take the id of the newest Moonlight waiting in the session's moonshine log:
  with two waiting, the newest wins, so pair one at a time. Without such a
  line they submit the legacy id `0123456789ABCDEF`, which a Moonlight with
  its own id never matches.
- **Pairing over `127.0.0.1` ends with "Incorrect PIN".** Moonlight already
  knows another sandbox at `127.0.0.1`. Pair with the host's LAN address.
- **"Found unexpected PC", or a new sandbox never pairs.** Moonlight still
  holds a removed sandbox's host at that address and port. A new sandbox
  avoids the ports of removed ones, and the editors warn on such a port;
  where it happens, delete the old host in Moonlight (*Delete PC*). The
  podstage client names it.
- **Steam's UI or a 32-bit game falls back to Mesa on NVIDIA.** The runtime
  binds the host's 32-bit NVIDIA GL libraries into `/usr/lib32`. Install them
  (`lib32-nvidia-utils` on Arch, the i386 multiarch packages on
  Debian/Ubuntu) and restart the session.
- **No GPU load shown on Intel.** The meter samples `intel_gpu_top`. Install
  it (igt-gpu-tools) and make the GPU PMU readable (CAP_PERFMON or a relaxed
  `perf_event_paranoid`). VRAM stays unavailable on i915/xe.
- **The preview stays blank.** On sunshine the capture only produces a frame
  while the picture changes; on moonshine there is nothing to capture until a
  client connects. The placeholder shows until the first frame arrives.
- **Moonlight shows "No video received from host" on the first start.**
  Steam updates itself on a new sandbox's first start and draws nothing for
  minutes. On moonshine, and on sunshine with dynamic resolution (the
  default), Steam starts only once a client connects; on sunshine with a
  fixed resolution it starts with the session. The podstage client shows
  *Steam is getting ready*, waits up to 10 minutes for the first frame and
  connects again by itself; with another Moonlight, connect again once the
  preview shows Steam.
- **A start is refused: a stream port is in use** (`port_busy`, with the
  port). The sandbox's ports sit in the range the kernel hands out for
  outgoing connections, which can hold one for a moment; the start waits
  5 s for it. Start again; when it repeats, move the sandbox's port base.
- **A game re-downloads the same update in every session.** Sandbox-side
  updates live in per-sandbox overlay storage and are purged once the host
  updates the game past the sandbox. Update games on the host, or enable the
  sandbox's `library_rw` option.
- **A taken-over game starts on an empty prefix**, its progress looks lost:
  see [games.md](games.md#take-over-from-the-desktop), last point.

## Desktop app

- **No tray icon.** KDE Plasma may put it in the system tray's overflow;
  pin it there. GNOME shows none without the AppIndicator extension; the
  Setup page then disables the tray option, closing the window asks and
  stops a running session, and a tray start opens the window after 15 s.
- **Nothing starts at login.** The autostart entry names an AppImage that
  is gone (`podstage doctor`: `desktop entries`), or an AppImage older than
  its tray entry. Start the current AppImage once, or run `podstage desktop
  refresh` (*Fix* on the Setup page).

## Web service

- **The browser gets no answer.** `podstage web status` shows whether the
  unit runs; `journalctl --user -u podstage-web` says why not. Check the
  `web port` and `web firewall` doctor checks, and that `[web] bind` is not
  `127.0.0.1`.
- **No web service after a reboot until you log in.** Linger is off:
  `loginctl enable-linger`.
- **`421 Misdirected Request`.** The request named a host the service does
  not know as its own. Use the host's address or name from `podstage web
  invite`; a new address (DHCP, a second interface) is picked up within 30 s.
- **The code is refused.** A code is single use, valid 15 minutes, and void
  after five wrong tries; a new invite replaces the previous one. A code
  used to sign in a browser is spent for the client too. Create a new one
  (*Add device*).
- **`curl … | sh` prints "this invite code expired or was used".** The
  invite is gone; create a new one (*Add device*) and use its console line.
- **No question appears for an access request.** The desktop app asks only
  while it runs. Answer in Manage → Devices, or with `podstage web requests`
  and `podstage web allow <id>`.
- **The invite page offers no client install.** The host has no client
  package: `podstage web fetch-client`, or `tools/build_appimage.sh` in a
  checkout.
- **Steam login on the host is refused from the web.** The unit has no X11
  display: it was started outside your graphical session, or outlived a
  logout. Use the streamed login, or restart the unit from the desktop
  session (`systemctl --user restart podstage-web`).
- **A change in `config.toml` does not show.** The unit reads `bind` and
  `port` at start: `systemctl --user restart podstage-web`.
  `access_requests` applies at once.

## Client

- **The client finds no host.** mDNS is blocked on the host's firewall or the
  service is off; type the host's address instead.
- **"Moonlight is missing. Set it up in Desktop Mode."** at a start through
  the shortcut or menu entry. Start the downloaded client by hand (on the
  Deck in Desktop Mode); the assistant installs the flatpak from Flathub.
- **"Another device is waiting for an answer."** One access request waits
  at a time, for up to 5 minutes; a client killed while waiting leaves its
  request until then. Deny it on the host, or sign in with a code.
- **"Steam did not close within a minute."** The shortcut cannot be written
  while Steam runs. Close Steam and try again; with
  `steamos-add-to-steam` present the client adds the shortcut through the
  running Steam, without artwork and trackpad layout.
- **Trackpad clicks do nothing in the stream.** The shortcut has a layout of
  your own, or none was written: set the right trackpad of the *podstage*
  shortcut to *As mouse*, and the sandbox's pointer mode to *Desktop*.
- **Mouse-look spins or jumps in a game.** The sandbox's pointer mode is
  *Desktop*; switch it to *Games*.
- **The client asks for a new code.** The device was revoked on the host, or
  the token was lost; create an invite and sign in again.
- **An update did not come up.** The next start through the Steam shortcut
  rolls back to the previous client.
- **A 0.9.0 client never offers 0.9.1.** *Later* in 0.9.0 blocked the
  version for good. Reinstall the client with the console line of a new
  invite or the Manage → Devices download.

## See also

- [install.md](install.md)
- [web.md](web.md)
- [client.md](client.md)
