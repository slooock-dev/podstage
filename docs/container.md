# Control container

How to run `podstage serve` in a container instead of as a user unit, and
what does not work there. The container is packaging, not isolation: it
drives the host's podman through the user's podman socket, which is the user
account. Anything that can reach the web port acts as that user, same as
without the container.

## Build

```bash
podman build -f containers/control/Containerfile -t podstage-control .
```

The image holds Python, podstage, `podman-remote` as `podman` and `ip`
(iproute2): the web service accepts only the host's own names and addresses
in `Host`, and reads the addresses with `ip`. The runtime images stay on the
host's podman; the control container only talks to it.

## Run

```bash
podman run --rm --network host --pid=host \
  -v $XDG_RUNTIME_DIR/podman/podman.sock:/run/podman.sock \
  -e CONTAINER_HOST=unix:///run/podman.sock \
  -v $HOME/.config/podstage:$HOME/.config/podstage \
  -v $HOME/.local/share/podstage:$HOME/.local/share/podstage \
  -v $XDG_RUNTIME_DIR/podstage:$XDG_RUNTIME_DIR/podstage \
  -v $HOME/.local/share/Steam:$HOME/.local/share/Steam \
  --security-opt label=disable \
  -e HOME -e XDG_RUNTIME_DIR \
  podstage-control
```

- The guide assumes rootless podman: the container's root is your user on
  the host, so the config and data it writes stay yours. Under rootful
  podman they would belong to root.
- Mounts keep the host path: the session containers are started by the host's
  podman, which resolves every mount source on the host.
- `$XDG_RUNTIME_DIR/podstage` must exist on the host before the start (create
  it with `mkdir`); podman rejects a missing bind source, and the monitor
  reads the session's fps sample from it.
- The sandbox root defaults to `$HOME/.local/share/podstage/homes`, covered by
  the data-dir mount. A custom `sessions_home_root` and each additional Steam
  library need their own path-identical mount. When the host runs podstage
  from a checkout, its sandboxes live in the checkout's `homes/`: set
  `sessions_home_root` explicitly, otherwise the container looks under the
  data dir and finds none.
- Enable the user's podman socket first: `systemctl --user enable --now podman.socket`.
- On SELinux hosts `--security-opt label=disable` is required for the socket
  and the bind mounts.
- `--network host` makes the web port and the stream ports those of the host.
- Set `close_desktop_steam = false` in `config.toml`: with `--pid=host` the
  container can see the desktop Steam but should not signal it.

## Compose

[`containers/control/compose.yaml`](../containers/control/compose.yaml) holds
the same flags as the `podman run` line above, plus `restart:
unless-stopped`. It needs `podman compose` (podman-compose or
docker-compose as provider) and reads `HOME` and `XDG_RUNTIME_DIR` from the
calling shell:

```bash
mkdir -p $XDG_RUNTIME_DIR/podstage
podman compose -f containers/control/compose.yaml up -d --build
```

The notes above apply unchanged. Extra libraries or a custom
`sessions_home_root` go into `volumes` with the same path on both sides.
`restart` covers crashes only: after a reboot, start it again or use the
Quadlet unit below.

## Quadlet

[`containers/control/podstage.container`](../containers/control/podstage.container)
runs the same container as a systemd user unit, started at login like
`podstage web enable` does for the plain service. Use one of the two:

```bash
podstage web disable                       # the plain user unit, if enabled
podman build -f containers/control/Containerfile -t podstage-control .
systemctl --user enable --now podman.socket
mkdir -p ~/.config/containers/systemd
cp containers/control/podstage.container ~/.config/containers/systemd/
systemctl --user daemon-reload
systemctl --user start podstage
journalctl --user -u podstage -f            # log
```

Quadlet units are generated, so `enable` does not apply: the `[Install]`
section starts it at login. Add a `Volume=` line per extra library or custom
`sessions_home_root`, same path on both sides. After a rebuild of the image,
`systemctl --user restart podstage`. To check the generated unit:
`/usr/libexec/podman/quadlet -dryrun -user`.

## Does not work

- The visible Steam login (needs a display).
- Steps that use pkexec (udev rules, firewall).
- Deleting sandboxes that hold container-written files (needs `podman unshare`
  or pkexec).
- Parts of `podstage doctor` (host tools, udev, display checks).
- GPU telemetry tools (`nvidia-smi`, `intel_gpu_top`, `radeontop`).
- The user unit (`web enable`): start the container with podman instead.
- Uninstall from the web: it hands over to `systemd-run --user` and answers
  `handoff_failed` in the container. Run `podstage uninstall` on the host.
- mDNS: the image has no avahi tools, so neither `_podstage._tcp` nor
  sunshine's `_nvstream._tcp` is announced. Add the host by address in
  Moonlight and in the podstage client.

## See also

- [web.md](web.md)
- [security.md](security.md)
- [configuration.md](configuration.md)
