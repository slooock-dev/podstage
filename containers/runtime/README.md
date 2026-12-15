# podstage runtime container

Self-contained streaming sandbox image. Runs the full pipeline
(**labwc(headless) → gamescope → Steam Big Picture**, captured by a bundled
sunshine with wlr + hardware encode) inside one podman container, so input and
audio can be isolated from the host via namespaces. gamescope renders directly
on Vulkan. No virtual DRM display is involved.

## What's baked in vs. mounted

| Baked into the image (host-independent) | Provided at runtime |
|---|---|
| gamescope, labwc (stock Arch; pointer constraints and Xwayland are native), Vulkan loader (64+32-bit), mesa (RADV/ANV Vulkan, Mesa/iHD VAAPI) | GPU access: NVIDIA userspace via **CDI** (`--device nvidia.com/gpu=all`), matching the host driver; or `/dev/dri` on AMD/Intel |
| Steam client, PipeWire stack | **HOME volume** `/home/player`: Steam login, saves, games, downloaded Proton |
| sunshine (pinned native Arch package) | |

## Build

```bash
podstage runtime build    # from the repo root; stamps the source-hash label
```

A plain `podman build -t podstage-runtime:latest .` works too, but lacks the
label, so `doctor` reports the image as stale.

## Run

```bash
./run.sh [MODE] [HOME_DIR] [RESOLUTION]
```

| MODE | what it does |
|---|---|
| `probe` | gamescope Vulkan-init check only (fast smoke test) |
| `shell` | drop into bash in the container |
| `steam` | labwc → gamescope → Steam, **no** sunshine (render smoke test) |
| `pipeline` | full pipeline incl. sunshine capture (**default**) |
| `desktop` | like `pipeline` but without gamescope: Steam desktop UI (or `PS_DESKTOP_CMD`) as a window under labwc, mouse/keyboard enabled, cursor shown. A debug path, reachable only via `podstage runtime start --mode desktop`: the streamed login runs `pipeline` (Big Picture sign-in) and `podstage setup` opens Steam on the host, so neither goes through here |

Examples:

```bash
./run.sh probe                                   # is the GPU wired up?
./run.sh steam  homes/deck                     # does Steam render in the sandbox?
./run.sh pipeline homes/deck 1280x800@60       # full stream, pair from moonlight
```

`homes/deck` is an isolated, already-logged-in Steam sandbox HOME as created by
the GUI's Steam-login bootstrap (or `podstage sandbox setup`).

Dynamic resolution is the default (`PS_DYNAMIC_RES=disabled` opts out, set
per profile by the host GUI/CLI): the
pipeline launches on the first connect at that client's WxH@R, locked until
restart. Other clients get scaled. `PS_MOUSE_INPUT=enabled` injects the
client's mouse + keyboard (Setup-page toggle, off by default). Pointer focus
and cursor stay inert until deliberate mouse use, and the cursor hides 3 s
after the last use (see below). Experimental:
`PS_HDR=enabled` adds gamescope `--hdr-enabled` plus `DXVK_HDR=1`
(gamescope and DXVK only, labwc and the capture path stay untouched, so the
stream carrying HDR is unverified). `PS_GAMEPAD_DS5=enabled` appends
`gamepad = ds5` to `sunshine.conf`: inputtino builds a DualSense over
`/dev/uhid` instead of the X360 pad over uinput, which is why the host binds
the whole `/dev` for it (the `/dev/hidraw*` node Steam Input needs appears
only with that pad). `PS_GAMEPAD_RECONNECT=enabled` turns /dev/input into a
symlink mirror so `podstage-pad-bounce` can fake a pad unplug/replug
(sunshine backend only; hidraw pads, DS5/moonshine, are out of its reach).

`DISABLE_GAMESCOPE_WSI=1` is set for every session: the nested gamescope fails
the stricter WSI hook that GE and CachyOS Proton check for, and those builds
answer with a blocking "non-Gamescope swapchain, hooking has failed" dialog
that nobody can click away in a headless session. Neither backend uses the
bypass. `PS_GAMESCOPE_WSI=enabled` opts back in.

## Required run flags (why)

The container is rootless (`--userns=keep-id`): no sudo, no extra capabilities.

- `--device nvidia.com/gpu=all`: CDI GPU injection (64-bit NVIDIA userspace).
  On AMD and Intel, `--device /dev/dri` is used instead and the NVIDIA-only
  flags do not apply.
- `--device /dev/nvidia-modeset`: not in the CDI spec, but the NVIDIA Vulkan
  wayland-WSI present path needs it. Without it gamescope aborts at
  `vulkan_make_output failed`. (Regenerating CDI with `nvidia-ctk cdi
  generate` also fixes that.)
- `--userns=keep-id`: the container user IS the host user. The mounted HOME
  stays writable, and the host udev OWNER rule's chown on `/dev/uinput` and
  the streaming devices applies inside the container (groups don't map through
  the user namespace, owner-uid does).
- `--device /dev/uinput` + `-v /dev/input:/dev/input`: sunshine creates its
  virtual input devices on the real uinput, which is what keeps Steam Input
  working (Steam feeds its own virtual pad there too). labwc reads them from
  /dev/input.
- `--device /dev/ntsync`: in-kernel NT sync primitives for Proton instead of
  fsync/esync. Added only when the host node exists and is writable for this
  user (kernel 6.14+ with the `ntsync` module loaded); `--device` on a missing
  node would fail container creation. Which games use it is the Proton build's
  call (proton-cachyos 10.x: curated appid list plus `PROTON_USE_NTSYNC`; 11.x:
  device presence, `PROTON_NO_NTSYNC` to opt out; GE: `WINENTSYNC`), so the
  image exports no ntsync variable. Absent, Proton uses fsync.
- `-v /run/udev:/run/udev:ro`: libinput enumerates devices through the udev DB,
  which is readable rootless. Hotplug uevents do NOT reach the user namespace;
  the seat shim fakes the monitor via inotify (`PS_FAKE_UDEV=1`), and
  `SDL_JOYSTICK_DISABLE_UDEV=1` switches Steam/SDL to its inotify fallback.
- `--shm-size=1g`: Steam's CEF renderer needs around 450 MB of shared memory,
  and podman's default `/dev/shm` is 64 MB, which crash-loops it into a black
  or flashing Big Picture.
- `--security-opt label=disable`: host SELinux is enforcing.
- `--network host`: moonlight ports. (Collides with host X on the abstract
  `@/tmp/.X11-unix/X0`. gamescope harmlessly falls back to Xwayland `:2`.)
- Shared host Steam libraries (steamapps + `compatibilitytools.d`) are
  **overlay volumes** (`:O,upperdir=…,workdir=…`) at their host paths: the
  host library is a read-only lowerdir, and writes go to per-sandbox upper dirs
  under `~/.local/share/podstage/overlays/` (`:ro` broke pending updates
  with "Disk write failure", rw let the sandbox write into host game files).
  Uppers persist across streams, are purged per app once the host overtakes
  it (higher buildid, or newer depots while the sandbox has an update
  pending), and are deleted with the sandbox. A game uninstalled on the host
  is removed from the sandbox at the next start, its prefix kept. Prefixes,
  saves and shader caches still live in the sandbox HOME.

## Status

The full stack runs self-contained: labwc → gamescope (Vulkan) → Steam
`-gamepadui`, plus sunshine with wlr screencopy capture and hardware encode
(NVENC on NVIDIA, VAAPI on AMD/Intel) on 47984/47989/47990/48010. Pair from moonlight,
or the web UI at `https://<host>:47990`. End-to-end streaming is verified: a
game on a Steam Deck with controller and audio, the host desktop left
undisturbed.

### How the hard parts are handled

- **Input isolation.** sunshine's virtual devices are pinned to a dedicated
  seat: udev sets `ID_SEAT=seat9` on the names `Sunshine*`, `libvirtualhid*`
  and `*passthrough*` and on Valve's vendor id 28de. labwc is pointed at that
  seat by a `libseat` LD_PRELOAD shim, so client input can't reach the host
  desktop and vice versa. A generated per-user udev OWNER rule grants the
  rootless container access (owner-uid maps through the user namespace,
  groups don't). A private PipeWire is started by the entrypoint.
- **Rootless input hotplug.** The kernel delivers no udev uevents into a
  rootless user namespace. The seat shim therefore fakes labwc's udev monitor
  (inotify on /dev/input plus the visible udev DB, gated by `PS_FAKE_UDEV`),
  and `SDL_JOYSTICK_DISABLE_UDEV=1` makes Steam/SDL discover gamepads via its
  own inotify fallback. Steam Input works because Steam's virtual X360 pad
  lives on the real uinput, with no proxy in between.
- **Gamepad-only streams stay cursor-free.** sunshine creates virtual mice
  for every stream even with mouse injection off, so the seat shim blanks
  labwc's cursor by default (`PS_SHOW_CURSOR=1` shows it, the desktop-mode
  and mouse-input default). In Big Picture the outer cursor is
  client-controlled either way: gamescope hides it over its surface and
  draws its own, which `-C 3000` hides 3 s after the last use.
- **Mouse input survives device churn.** gamescope's (3.16) Wayland-backend
  input thread releases its `wl_pointer` whenever the seat's pointer
  capability drops, which sunshine's per-stream virtual devices would trigger
  constantly. The recreated object never gets another `enter`,
  killing mouse input for the session. The entrypoint therefore starts
  `podstage-keeper`, a silent persistent uinput pointer that keeps the
  capability up (see `keeper.c`).
- **Gamepad reconnect on demand** (gamepad_reconnect experimental feature).
  The host runtime mounts the real `/dev/input` at `/dev/input-real` and a
  tmpfs at `/dev/input`, kept populated with symlinks by
  `podstage-input-mirror`. `podstage-pad-bounce` (via `podman exec`) removes
  and restores the gamepads' symlinks, a real unplug/replug to every consumer.
  seatd resolves the symlinks and accepts evdev only under
  `/dev/input/event`, so the seat shim opens the mirrored nodes for labwc
  itself; without that no keyboard, mouse, touch or pen reaches the session.
  The streamed pad itself lives on sunshine's uinput fd and cannot
  be bounced without dropping the stream (see `pad-bounce.c`).
- **mDNS discovery.** There is no avahi in the container. Discovery is
  announced host-side (open the `mdns` firewall service). Pairing by IP always
  works.
- **32-bit NVIDIA (NVIDIA only).** CDI injects only the 64-bit NVIDIA
  userspace, so the runtime also bind-mounts the host's 32-bit NVIDIA GL
  libraries (and `libglxserver_nvidia`). Without them Steam's 32-bit client UI
  falls back to llvmpipe (64-bit games still render on the GPU). AMD and Intel
  need none of this: the image ships 32-bit Mesa.
