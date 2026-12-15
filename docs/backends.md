# Streaming backends

What differs between sunshine and moonshine, how to choose one per sandbox,
and where image quality comes from. gamescope renders the session on both, so
the game never sees a difference.

```mermaid
flowchart TB
    subgraph sun["sunshine · default"]
        direction TB
        s1["labwc<br/>headless wlroots compositor"] --> s2["gamescope"] --> s3["Steam Big Picture → game"]
        s1 -->|wlr-screencopy| s4["sunshine<br/>capture · NVENC/VAAPI · server"]
        s4 -->|host avahi| s5(["Moonlight"])
    end
    subgraph moon["moonshine"]
        direction TB
        m1["moonshine<br/>compositor · capture · Vulkan Video · server"] --> m2["gamescope"] --> m3["Steam Big Picture → game"]
        m1 -->|built-in mDNS| m5(["Moonlight"])
    end
    classDef shared stroke-width:2px
    class s2,s3,m2,m3 shared
```

## Comparison

| | `sunshine` (default) | `moonshine` |
|---|---|---|
| encode | NVENC / VAAPI: NVIDIA, AMD, Intel (Broadwell+) | Vulkan Video: NVIDIA RTX, AMD RDNA2+, Intel Arc |
| pairing (podstage does it) | PIN through its API, TLS + login | PIN over plain HTTP, no auth |
| mouse and keyboard | per-install setting, host layout | always streamed, layout per sandbox (XKB) |
| gamepad | Xbox pad; DualSense with the `gamepad_ds5` switch | its own inputtino pad, no switch |
| mid-game pad reconnect | `gamepad_reconnect` switch (Xbox pad) | not available (hidraw) |
| render size | first client's mode, locked until restart | the connecting client's mode, per connect |
| preview | while the picture changes | only while a client is connected |
| image | `podstage-runtime` (about 3 GB) | `podstage-moonshine` (about 4 GB), built on top of it |

## Choosing

The backend is a sandbox setting (Sandboxes page, Manage → Sandboxes, or the
CLI):

```bash
podstage sandbox add tv --backend moonshine
podstage runtime build --backend moonshine     # once, builds from source
podstage doctor                                # checks this GPU can encode
```

`podstage doctor` checks both backends on every run, whether a sandbox uses
them or not, so you can see whether this machine can do moonshine before
choosing it. The Setup page has a *Build image* button per backend group.

## Image quality

The encoder controls on the Session page (NVENC preset, two-pass and VBV on
NVIDIA; the VAAPI quality profile and rate control otherwise; error
correction on moonshine) decide how well the encoder spends the bitrate. The
bigger wins are on the client and the network:

- **Raise the Moonlight bitrate.** The session streams what the client asks
  for.
- **Prefer HEVC or AV1** over H.264 (Moonlight → Settings → Video codec).
  NVIDIA encodes all three; AMD and Intel cover H.264 and HEVC, with AV1 on
  newer GPUs.
- **Match the client's native resolution.** On sunshine the session renders
  at whatever connects first and scales later clients; moonshine gives every
  client its own mode.
- **Prefer a wired host.** High bitrate over Wi-Fi suffers from packet loss.

After that: on NVIDIA max the preset (P7) and two-pass (full res), and raise
VBV if fast motion still shows artifacts; on AMD and Intel raise the VAAPI
quality profile.

## See also

- [architecture.md](architecture.md)
- [troubleshooting.md](troubleshooting.md)
- [containers/runtime/README.md](../containers/runtime/README.md)
