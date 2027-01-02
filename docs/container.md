# Control container

How to run `podstage serve` in a container instead of as a user unit, and what
does not work there. The container is packaging, not isolation: it drives the
host's podman through the user's podman socket, which is the user account.
Anything that can reach the web port acts as that user, same as without the
container.

**NVIDIA**: a session started from this container is degraded, silently. The
container has no `nvidia-ctk`, so no hook-free CDI spec is generated (the one in
the data folder is removed) and the host's spec with its hook applies, which
breaks nested sandboxes such as Proton's runtime. The 32-bit GL, the GLX module
and the DLSS files are looked up in the container's own `/usr`, which has none,
so they are not mounted, and graphics libraries podstage fetched for the host
are not used. Use the user unit on NVIDIA.

## Build

```bash
podman build -f containers/control-rs/Containerfile -t podstage-control .
```

The image holds the `podstage` binary, `podman-remote` as `podman` and `ip`
(iproute2): the web service accepts only the host's own names and addresses in
`Host`, and reads the addresses with `ip`. The session images stay on the
host's podman. *Build image* from here compiles the streaming host on your
machine: this image brings no compiled files for it.

## Run with compose

[`containers/control-rs/compose.yaml`](../containers/control-rs/compose.yaml)
holds the flags. It needs `podman compose` (podman-compose or docker-compose as
provider) and reads `HOME` and `XDG_RUNTIME_DIR` from the calling shell:

```bash
systemctl --user enable --now podman.socket
mkdir -p $XDG_RUNTIME_DIR/podstage-api $XDG_RUNTIME_DIR/podstage-sessions \
    $HOME/.config/podstage $HOME/.local/share/podstage
podman compose -f containers/control-rs/compose.yaml up -d --build
```

- The guide assumes rootless podman: the container's root is your user on the
  host, so the config and data it writes stay yours.
- Mounts keep the host path: the session containers are started by the host's
  podman, which resolves every mount source on the host.
- A sandbox root elsewhere (`app.sandbox_root`), the host's own Steam library
  elsewhere (`host.steam_library`) and each additional Steam library need their
  own path-identical mount.
- `network_mode: host` is required: without it a caller on this machine cannot
  be told from any other.
- On SELinux hosts `label=disable` is required for the socket and the bind
  mounts.
- Keep `close_desktop_steam = false` in `podstage.toml` (a new install writes
  it): the container cannot close the desktop Steam.
- *Play here* in a browser on another device also needs `lan = true` under
  `[web]`; the container's `--bind lan` alone does not offer it.
- `restart: unless-stopped` covers crashes only: after a reboot, start it again
  or use the Quadlet unit below.

## Quadlet

[`containers/control-rs/podstage-control.container`](../containers/control-rs/podstage-control.container)
runs the same container as a systemd user unit, started at login. Use it instead
of the plain user unit:

```bash
podstage web disable
podman build -f containers/control-rs/Containerfile -t podstage-control .
systemctl --user enable --now podman.socket
mkdir -p ~/.config/containers/systemd
cp containers/control-rs/podstage-control.container ~/.config/containers/systemd/
systemctl --user daemon-reload
systemctl --user start podstage-control
journalctl --user -u podstage-control -f      # log
```

Quadlet units are generated, so `enable` does not apply: the `[Install]`
section starts it at login. After a rebuild of the image,
`systemctl --user restart podstage-control`.

## Does not work

- The tray and the sandbox's Steam on the desktop (need a display).
- Steps that use pkexec (udev rules, firewall).
- Deleting sandboxes that hold container-written files.
- Parts of `podstage doctor` (host tools, udev, display checks) and the GPU
  load on the Sessions page.
- Uninstall from the web: run `podstage uninstall` on the host.
- The LAN between the sessions: `podman-remote` cannot enter their networks.
  Set `session_lan = false`, else every session says that it could not join.
- Discovery: the container has no system bus, so nothing is announced over
  mDNS. Add the host by address in Moonlight and in the podstage client.

## See also

- [install.md](install.md#keep-the-service-running)
- [security-guide.md](security-guide.md)
- [configuration.md](configuration.md)
