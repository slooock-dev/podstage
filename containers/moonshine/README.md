# podstage moonshine backend

Alternative streaming image: **moonshine → gamescope → Steam Big Picture**,
where [moonshine](https://github.com/hgaiser/moonshine) is compositor, capture
path and GameStream server in one process. Built `FROM podstage-runtime`, so
the base, the CDI GPU injection, the rootless `player` user, Steam and
gamescope are identical to the sunshine backend.

Pick it per profile (`podstage sandbox add --backend moonshine`, or the GUI's
profile dialog). The sunshine backend stays the default.

## What changes against the sunshine backend

| | sunshine backend | moonshine backend |
|---|---|---|
| compositor | labwc (headless) + seatd + seat-shim + keeper | moonshine's own (ferriscope, built on smithay) |
| capture / encode | wlr-screencopy + NVENC/VAAPI | internal + Vulkan Video |
| GPU requirement | every GPU podstage supports | Vulkan video-encode queue: NVIDIA RTX, AMD RDNA2+, Intel Arc |
| input | sunshine virtual evdev → udev OWNER rule → seat-shim fake hotplug | client input straight into moonshine's Wayland seat; inputtino creates the gamepads |
| discovery | host `avahi-publish-service` (no avahi in the container) | built-in mDNS responder |
| name in the client | `PS_SUNSHINE_NAME` → `sunshine.conf` | `PS_MOONSHINE_NAME` → `config.toml` + its mDNS record |
| pairing | `POST /api/pin`, TLS + basic auth | `POST /submit-pin`, plain HTTP, **no auth** |
| config changes | live via the web API | rewrite `config.toml`, restart the session |
| quality settings | profile `sunshine_extra`, applied live | `fec_percentage`, applied at the next start |
| keyboard layout | host default | `compositor.keyboard` per profile |
| mouse & keyboard | `PS_MOUSE_INPUT` gates sunshine's virtual devices | always in the compositor seat, nothing to gate |
| GUI preview | wf-recorder on the labwc output | `gamescopectl screenshot` on the nested gamescope |
| render size | first client's mode, locked until restart | the connecting client's mode, per session |

The whole labwc bug class (seat capability churn, faked udev hotplug, cursor
delegation) disappears structurally: moonshine's compositor never opens an
evdev device. gamescope still runs nested, so the perf probe and the
`touch_click_mode` pin (`podstage-touch-pin`) carry over unchanged.

`gamepad_ds5` is a sunshine switch (`gamepad = ds5` in `sunshine.conf`), so
`core/session.py` drops `PS_GAMEPAD_DS5` here instead of shipping dead env.
Which pad this inputtino builds is unmeasured. No `/dev` switch needed either:
`full_dev=True` is fixed for this backend, every gamepad goes through uhid.

## Build

```bash
podstage runtime build --backend moonshine    # builds podstage-runtime first if missing
```

Stamps the source-hash label over `containers/moonshine/`, so `doctor` and
session start flag a forgotten rebuild. Expect a long first build: the image
compiles moonshine and its Rust dependency graph from source.

`MOONSHINE_VERSION` in the Containerfile pins the upstream commit.

## Which config keys are real

moonshine ignores unknown config keys silently but rejects a wrong type, so
feeding a key the wrong type is what proves it is actually read. Verified that
way and wired to the profile: `stream.video.fec_percentage`,
`compositor.keyboard.layout` and `.variant`. Also verified present but not
wired: `stream.video.encrypt`, `stream.timeout`. Verified absent despite the
obvious guess: `stream.control.encrypt` (the control stream config only holds
`gamepad`). Written but never type-checked: `compositor.hdr` (from `PS_HDR`).

## Four pieces that need explaining

**A generated seccomp profile.** moonshine caches its Vulkan DMA-BUF imports by
raw fd number and validates a hit with `kcmp(2)`: fd numbers are recycled and
two images of one swapchain match in size, format, stride and modifier.
Without that check the encoder re-encodes a stale frame from a dead buffer,
fixed upstream in `749a663a`, which is why the pin is at least v0.15.0.

podman's default profile blocks the syscall. moonshine then falls back to
comparing inode numbers, which holds for DMA-BUFs but is the less exact check
upstream keeps as a fallback only. `CAP_SYS_PTRACE` would unblock it but lands in the ambient set for a
non-root user, and bubblewrap refuses to run with unexpected capabilities:
every Steam and Proton start dies with "Steam now requires user namespaces to
be enabled". So `core/runtime.py` writes podman's default back out with that
one syscall ungated (`ensure_seccomp_profile`) and the container keeps an empty
capability set. `core/backends.py` carries the flag (`needs_kcmp`), `podstage
doctor` probes the syscall under the generated profile.

**`unmask=/proc/*` for moonshine's app sandbox.** From v0.20 moonshine starts
every application in a bubblewrap sandbox of its own (own PID namespace, own
`/dev` with only the session's pads, tmpfs `/run`), and checks at startup that
bwrap can nest a second one, which Steam's games need. That needs a fresh
procfs in a nested user namespace, and the kernel refuses it while any part of
the container's `/proc` is masked, so moonshine refuses to start. `/proc/*` is
the narrowest unmask that passes; rootless with keep-id it exposes nothing the
host user cannot read on the host. `core/backends.py` carries it
(`nested_procfs`). With no systemd user manager in the container (no delegated
cgroup), the sandbox shares `/tmp` and `XDG_RUNTIME_DIR` with the container,
which is what the gamescope helpers in `entrypoint.sh` rely on to find the
nested gamescope's sockets. The control panel (`[ui]`) is off: `config.toml` is
regenerated on every start, so its edits would be lost silently.

**`DISABLE_FERRISCOPE_WSI=1` in `app.sh`.** moonshine exports
`ENABLE_FERRISCOPE_WSI=1` to every app, and pressure-vessel imports host
implicit Vulkan layers, so ferriscope's WSI layer (Xwayland bypass) lands in
every game. The games present to the nested gamescope, not to ferriscope;
with the layer they fail silently (black picture, or a "not enough video
memory" dialog). Same reason podstage sets `DISABLE_GAMESCOPE_WSI=1`.

**`LIBDECOR_PLUGIN_DIR` in `app.sh`.** moonshine implements no
`zxdg_decoration_manager_v1` while gamescope is linked against libdecor, so
gamescope decorates itself and Big Picture arrives with a titlebar whose close
button the client's touchpad can click. `-f -b` fixes the visible frame.
Pointing `LIBDECOR_PLUGIN_DIR` at an empty directory drops the two remaining
frame subsurfaces that otherwise hold pointer focus and produce a stuck resize
cursor. Also upstream-fixable: advertising xdg-decoration and answering
"server-side" would make libdecor stand down on its own.

**The preview loop in `entrypoint.sh`.** The host GUI reads
`$HOME/.cache/podstage/thumb.png` from the mounted sandbox, and the sunshine
path fills it with wf-recorder. That does not work here: neither moonshine's
compositor nor gamescope's `--expose-wayland` display implements
wlr-screencopy (wf-recorder rejects both), and gamescope's PipeWire capture
needs a PipeWire daemon this image deliberately does not run, because
moonshine brings its own PulseAudio server. What does work is
`gamescopectl screenshot <path>`: gamescope writes its own composited output,
which is the exact picture moonshine encodes, roughly 150 ms after the
request. The loop re-resolves the gamescope socket every round on purpose:
gamescope only exists while a client is connected, and comes back with the
session.

## Modes

`PS_MODE` (set by `core/runtime.py`):

| MODE | what it does |
|---|---|
| `pipeline` | run the moonshine server (**default**) |
| `healthcheck` | `moonshine healthcheck`: render node, EGL, Vulkan codecs, DMA-BUF, XWayland, uinput, uhid. A manual diagnostic; `podstage doctor` uses vulkaninfo against the runtime image instead |
| `shell` | drop into bash with the buses already up |

`desktop`, `steam` and `probe` are sunshine-only and exit with an error here.

## Ports

The moonlight block derives from the profile's base port with the usual
offsets (`base-5` https, `base` http, `+9/+10/+11` video/control/audio, `+21`
rtsp), the same ones sunshine uses, mirrored in `core/backends.py`. There is
no web UI, so nothing sits on `base+1`.

## Status

Deck-verified end to end: discovery, pairing, Steam login through the streamed
Big Picture, controller input, and Big Picture fullscreen without a titlebar.
Encode throughput at 1080p is around 1.1-1.4 ms per frame (H.264/HEVC/AV1 on an
RTX 4080 SUPER), a whole frame budget below 60 Hz.

On v0.22.0, verified in the container with `moonshine-bench`: the app sandbox
starts under the session flags on NVIDIA, Steam renders at 60 fps through the
nested gamescope, and the preview, perf probe and client-mode file still work
from outside the sandbox. With the udev install (owner rule plus the `cuse`
module) moonshine creates its CUSE uinput proxy rootless and binds it at
`/dev/uinput` in the sandbox, and its test pads appear in the sandbox's
`/dev/input`.

Not yet confirmed on real hardware: the v0.22.0 sandbox with a real client
(pads, Steam Input through the CUSE proxy), the `LIBDECOR_PLUGIN_DIR` fix for
the stuck resize cursor (confirmed in-container only), and image quality.

## Known limits

**The preview loop costs a colour-converter rebuild.** Asking the nested
gamescope for a screenshot takes it out of direct scanout, and moonshine
rebuilds its colour converter when the format changes under it: 3 rebuilds in
3 minutes with the loop running, 0 with it stopped. The preview stays on by
default. Set a profile's `preview_interval_s` to 0 to turn it off for sessions
that must not be disturbed.
