# Troubleshooting

Symptom, cause and fix, grouped by area. Start with `podstage doctor` (or the
Setup page): most problems show up there with a fix.

- [Image build](#image-build)
- [Stream quality](#stream-quality)
- [Streaming and input](#streaming-and-input)
- [Tray and login start](#tray-and-login-start)
- [Web service](#web-service)
- [Client](#client)

## Image build

- **The packages did not arrive from archive.archlinux.org.** The build takes
  every package from this one server, as it was on the day this podstage names,
  and tries five times. The image you have stays as it is. Check the network
  (`curl -I https://archive.archlinux.org/`) and build again later; no other
  mirror has these versions.
- **pacman stopped: ...** Another try would not help, so the build ends at once
  with pacman's own error. *Failure writing output to destination* is a full
  disk: free some space where podman keeps its images (`podman info`, line
  `graphRoot`).
- **The build says *the stream host is compiled here*.** The line names the
  reason. From a checkout that is as it should be; from an AppImage its files
  are damaged: download it again and compare it with its `.sha256`.

## Stream quality

The Sessions page and the client's session screen show fps, bitrate, encode
time, round trip and loss, and name the one part that does not keep up.

| Line | Cause | Fix |
|---|---|---|
| *The host GPU cannot keep up.* / *The host encodes slower than the frames come.* | a frame takes longer to encode than its frame time | lower the resolution or the frame rate (client menu → *Stream*) |
| *This device decodes too slowly.* | decoding a frame takes longer than its frame time | lower the resolution or the frame rate on the device |

The Sessions page also draws the last ten minutes of these figures while it is
open; the pointer reads one moment.

Loss on these screens is the network's, packets the client repaired included.
If it stays above about 2 %, lower the bitrate on the device or improve the
network.
The player's statistics overlay shows the frames that did not arrive after
repair, so it can read 0 while the screens show loss. With H.264 a client asks
for a whole new picture after a loss and drops the frames until it comes; the
screens count those too, as an estimate. Loss is *not measured* for the browser stream.

## Streaming and input

- **The stream freezes or drops to about 1 fps, and the Sessions page shows *no
  new frames* (or *not measured* on the podstage surface).** Another program
  holds most of the GPU memory, so the game cannot draw. Check `nvidia-smi` (or
  your GPU's tool) on the host, close that program, then restart the session. A
  static picture, a paused game for example, looks the same on this line.
- **A stream has no gamepad.** Look at `setfacl`, `udev rules`, `uinput` and
  `uhid` on the Setup page and install the udev rules from there, also after a
  change in `/etc/subgid`. A session that ran before gets its gamepads after a
  restart.
- **Steam Input in a session makes no virtual controller.** `/dev/cuse` is
  missing or closed: see `cuse` on the Setup page. On Fedora the module is in
  the package `kernel-modules-extra`.
- **Another streaming host on the machine has no keyboard or mouse.** A udev
  rule left over from 0.9.x moves its virtual devices off the desktop. Delete
  `/etc/udev/rules.d/99-podstage-virtual-inputs.rules`, run
  `sudo udevadm control --reload` and restart that host.
- **Packets get lost with Moonlight on the host itself.** It reaches the host
  over `127.0.0.1`. Add the host in Moonlight by its LAN address.
- **Moonlight cannot find the host by itself.** The service must run,
  `avahi-daemon` must be running, and mDNS must be open in the firewall
  (`firewall-cmd --add-service=mdns`, offered as a Setup fix). Adding the host
  by IP address always works, as long as the stream ports are open, which Setup
  checks separately.
- **Moonlight fails to open a sandbox while the desktop Steam runs.** The start
  asks whether to close it, and Moonlight cannot show the question: see
  [play.md](play.md#answer-the-questions-before-a-start).
- **A game's LAN lobby is empty.** Sessions find each other only with more than
  one sandbox and *Sessions find each other for LAN games* on (Setup), each
  started after both held: restart a session that ran before. A session that
  could not join says so on the Sessions page; `podstage doctor` checks what it
  needs (`session LAN`), and the service's log names the cause. The desktop and
  other PCs are not on that LAN: play with them over Steam online or published
  ports.
- **A device from another network behind the router never connects.** The range
  of the sessions' LAN avoids only networks the host has a route to. When the
  device's address lies in it (`podman exec podstage-session-<name> ip -4 addr
  show lan0`), the session answers on `lan0` instead. Run
  `podstage config session-lan off` and restart the session.
- **LAN games stopped finding each other in running sessions.** The switch,
  the container `podstage-lan`, was stopped or killed under them, by
  `podman stop --all` for example. Streams go on, and nothing in the sessions
  says so. Restart the sessions.
- **Steam's UI or a 32-bit game falls back to Mesa on NVIDIA.** The session
  binds the host's 32-bit NVIDIA GL libraries into `/usr/lib32`. Install them
  (`lib32-nvidia-utils` on Arch, the i386 multiarch packages on Debian/Ubuntu)
  and restart the session.
- **The preview stays blank.** It exists only while the app runs, which starts
  with the first connection.
- **The stream stays black on the first start.** Steam updates itself on a new
  sandbox's first start and draws nothing for minutes. The stream shows black
  until Steam's first window and stays connected; a still screen sends one
  frame a second.
- **A start is refused: a stream port is in use** (`port_busy`, with the port).
  The sandbox's ports sit in the range the kernel hands out for outgoing
  connections, which can hold one for a moment. Start again; when it repeats,
  move the sandbox's port base.
- **A start is refused: the GPU cannot encode.** It needs Vulkan Video encode
  (see [install.md](install.md#check-the-requirements)); `podstage doctor`
  reports it as `gpu/encoder` or `stream encoder`.
- **A game re-downloads the same update in every session.** Sandbox-side
  updates live in per-sandbox overlay storage and are purged once the host
  updates the game past the sandbox. Update games on the host, or enable the
  sandbox's `library_rw` option.
- **A session start takes up to 30 s longer after a game update on the host.**
  It compares the sandbox's copy of the update with the host's and drops what
  is equal; its progress lines say how much, and what follows at the next start
  or stays. *Clear overlay …* drops the copy at once, mods and saves in the
  games' folders included.
- **A game from the desktop starts on an empty prefix**, its progress looks
  lost: see [saves.md](saves.md#use-the-desktops-prefix).
- **The autostart or queued game does not start; the session says it waits for
  a confirmation in Steam.** Steam holds the launch at a confirmation that the
  stream does not show (first launch of a shortcut or after a compat tool
  change). Start the game once in Big Picture.
- **A Proton log fills the disk.** `PROTON_LOG=1` on Unreal Engine 5 titles
  writes gigabytes within a minute. Name a narrow channel list with it:
  `PROTON_LOG=1 WINEDEBUG=-all,+seh,+loaddll %command%` in the game's Steam
  launch options.

## Tray and login start

- **No tray icon.** KDE Plasma may put it in the system tray's overflow; pin it
  there. GNOME shows none without the AppIndicator extension.
- **Nothing starts at login.** The unit or the menu entry names an AppImage that
  is gone (`podstage doctor`: `desktop entries`). Start the current AppImage
  once, or run `podstage desktop refresh` (*Fix* on the Setup page).

## Web service

- **The browser gets no answer.** `podstage web status` shows whether access
  from the network is on and the unit runs; `journalctl --user -u podstage`
  says why not. Check the `web port` and `web firewall` doctor checks.
- **No web service after a reboot until you log in.** Linger is off:
  `loginctl enable-linger`.
- **`421 Misdirected Request`.** The request named a host the service does not
  know as its own. Use the host's address or name from `podstage web invite`; a
  new address (DHCP, a second interface) is picked up within 30 s, by *Play
  here* in a browser only after a restart of the session.
- **The code is refused.** A code is single use, valid 15 minutes, and void
  after five wrong tries; a new invite replaces the previous one. A code used to
  sign in a browser is spent for the client too. Create a new one (*Add
  device*).
- **`curl … | sh` prints "this invite code expired or was used".** The invite is
  gone; create a new one (*Add device*) and use its console line.
- **No question appears for an access request.** Answer on the Devices page, or
  with `podstage web requests` and `podstage web allow <id>`.
- **The invite page offers no client install.** The host has no client package:
  `podstage web fetch-client`.
- **Steam login on the host is refused from the web.** The user manager holds
  neither `WAYLAND_DISPLAY` nor `DISPLAY`: the unit was started outside your
  graphical session, or outlived a logout. Use the streamed login, or restart
  the unit from the desktop session (`systemctl --user restart podstage`).
- **Settings from an older version are missing.** This version keeps its own
  `podstage.toml` and does not read `config.toml`; see
  [migrating-with-an-agent.md](migrating-with-an-agent.md).

## Client

- **The client finds no host.** mDNS is blocked on the host's firewall,
  `avahi-daemon` is off or access from the network is; type the host's address
  instead.
- **"Another device is waiting for an answer."** One access request waits at a
  time, for up to 5 minutes; a client killed while waiting leaves its request
  until then. Deny it on the host, or sign in with a code.
- **"Steam did not close within a minute."** The shortcut cannot be written
  while Steam runs. Close Steam and try again; with `steamos-add-to-steam`
  present the client adds the shortcut through the running Steam, without
  artwork and trackpad layout.
- **Trackpad clicks do nothing in the stream.** The shortcut has a layout of
  your own, or none was written: set the right trackpad of the *podstage*
  shortcut to *As mouse*, and the sandbox's pointer mode to *Desktop*.
- **Trackpads, back buttons or gyro of a Deck do nothing in the stream.**
  Steam Input is on for the *podstage* shortcut, or the session starts on
  podstage's launcher: [play.md](play.md#use-the-controls-of-a-steam-deck).
- **Mouse-look spins or jumps in a game.** The sandbox's pointer mode is
  *Desktop*; switch it to *Games*.
- **Mouse and keyboard do nothing in the stream, the pad works.**
  `host.mouse_keyboard` is off (Setup → *Mouse and keyboard input*); a
  change applies at the next session start.
- **The client asks for a new code.** The device was revoked on the host, or the
  token was lost; create an invite and sign in again.
- **An update did not come up.** The next start through the Steam shortcut rolls
  back to the previous client.

## See also

- [install.md](install.md)
- [devices.md](devices.md)
- [play.md](play.md)
