# NVIDIA GPU fails under rootless podman with `--userns=keep-id` (Nov 2026)

## Summary

The cause is **podman 6.2.0, not the kernel**. podman 6.2.0 vendors
container-device-interface (CDI) v1.1.1, which adds `idmap`/`ridmap` to
every CDI bind mount when the container has a user namespace (CDI PR #288).
The kernel has never allowed idmapped mounts of host filesystems without
root, so every rootless keep-id container with a CDI GPU fails. podman
6.2.1 (2026-11-24) reverts CDI to v1.1.0 and fixes it. Bazzite shipped
podman 6.2.0 in `45.20261123`, the image just before the first 7.3.5
kernel, so the kernel update only looked like the cause.

## Plan and status

- Checked on the affected host (2026-11-25): the failure reproduced, where
  `ridmap` comes from (the generated OCI config), which idmapped mounts the
  kernel refuses, how crun handles the errors, and three workarounds run
  end to end (W1, W2 and the CDI-spec idea in W3).
- Checked online (2026-11-25): the stable kernel history v7.3.4..v7.3.5,
  `can_idmap_mount()` at v7.3.5, the podman and CDI issues and PRs, the
  podman releases, and the Bazzite image changelogs. Sources are linked
  below.
- Not checked: whether Fedora 45 or Bazzite already ship podman 6.2.1.
  Fedora's update system (bodhi) is not on the approved hosts.
- Next: the user decides question 4 (options R, W1, W2), then stage 1.

No runtime change in this stage.

## Environment (verified)

| | |
|---|---|
| OS | Bazzite `bazzite-dx-nvidia-45.20261125` (Kinoite), `/usr` on composefs |
| Kernel | `7.3.5-ogc3.1.fc45.x86_64` |
| podman | 6.2.0 (`podman-6.2.0-1.fc45`) |
| crun | 1.31 (commit a84965e), `+SELINUX +SECCOMP ...` |
| nvidia-container-toolkit | 1.20.2 |
| Driver / GPU | 620.73.04, RTX 4080 SUPER |
| CDI specs | `/etc/cdi/nvidia.yaml` (Aug 11) and `/run/cdi/nvidia.yaml` (regenerated at boot) |

Both ostree deployments still on this host run 7.3.5 kernels, so 7.3.4
cannot be re-tested here. The first report said podman did not change
between the working and the failing image. That is wrong: Bazzite's
release notes for `45.20261123` list
"| 🔄 | podman | 6.1.3-1 | 6.2.0-1 |". That image still carried kernel
7.3.4-ogc10, and the kernel moved to 7.3.5 only in the next image,
`45.20261123.1` ([Bazzite releases](https://github.com/ublue-os/bazzite/releases)).
So the working 7.3.4 image (`45.20261117`) ran podman 6.1.3. Prediction,
untested: `45.20261123` fails too, despite kernel 7.3.4.

## Experiments

All runs use `localhost/podstage-runtime:latest` (image user `player`, uid
1000), container names `podstage-gpuprobe-*`, `--rm`. Results:

| # | Flags (besides `--rm` and the image) | Result |
|---|---|---|
| A | `--userns=keep-id --device nvidia.com/gpu=all` | `crun: mount_setattr /usr/bin/nvidia-cuda-mps-control: Operation not permitted: OCI permission denied` |
| A2 | A + `--security-opt label=disable` | same error (not SELinux) |
| B | `--device nvidia.com/gpu=all` (default rootless userns, user `player`) | starts; `/dev/nvidia*`: Permission denied, NVML "Insufficient Permissions" (no `label=disable`, and player is a subuid) |
| C | `--userns=keep-id` (no GPU) | works |
| D1 | keep-id, `-v /usr/bin/nvidia-smi:/x:ro,idmap` (composefs file) | `mount_setattr /x: Operation not permitted` |
| D2 | keep-id, `-v /usr/share/containers:/x:ro,idmap` (composefs dir) | same EPERM |
| D3 | keep-id, `-v <clone>/README.md:/x:ro,idmap` (btrfs file) | same EPERM |
| D4 | keep-id, `-v <clone>/docs:/x:ro,idmap` (btrfs dir) | same EPERM |
| F1 | keep-id, `-v /sys/kernel/mm/transparent_hugepage/enabled:/x:ro,idmap` (sysfs) | `mount_setattr /x (maybe the file system used doesn't support idmap mounts on this kernel?): Invalid argument` |
| F2 | keep-id, `-v /usr/bin/nvidia-smi:/x:ro,rbind,ridmap` | `Error: invalid option type "ridmap"` (CLI does not accept it) |
| F3 | keep-id, `-v /usr/bin/nvidia-smi:/x:ro` (plain bind) | works, file shows `nobody nobody` |
| H | keep-id, `label=disable`, `--device` for `/dev/nvidiactl /dev/nvidia0 /dev/nvidia-uvm /dev/nvidia-modeset`, plain `ro` binds of `nvidia-smi` and `libnvidia-ml.so.620.73.04` (as `.so.1`) | `GPU 0: NVIDIA GeForce RTX 4080 SUPER` |
| G2 | keep-id, `label=disable`, all device nodes of the spec, plain `ro` binds of the spec's mounts, plus the hook's symlinks as binds of their target | `vulkaninfo --summary`: `deviceName = NVIDIA GeForce RTX 4080 SUPER`, `driverInfo = 620.73.04` |
| I | `--user 0:0 label=disable --device nvidia.com/gpu=all` (default userns), then `unshare --user --map-user=1000 --map-group=1000` | `nvidia-smi -L` works as root and inside the nested userns as uid 1000 |

G was also run without `label=disable`. The container starts, but NVML reports
"Insufficient Permissions" and Vulkan falls back to llvmpipe. podstage
already passes `label=disable`.

### What podman generates

`podman create --userns=keep-id --device nvidia.com/gpu=all ...`, then
`podman init` (fails as in A), then the OCI config from
`podman container inspect --format '{{.OCIConfigPath}}'`, read with
`podman unshare`:

- 61 CDI mounts carry `["ro","nosuid","nodev","rbind","rprivate","ridmap"]`.
  The spec itself lists only `ro, nosuid, nodev, rbind, rprivate`.
- `/var/run/nvidia-container-devices/void` (spec: `ro, nosuid, nodev, bind`)
  gets `idmap`.
- The container uid map is
  `[{0→1, 1000}, {1000→0, 1}, {1001→1001, 64536}]` (keep-id, relative to
  podman's rootless userns).

So podman, not the CDI spec or crun, adds `idmap` to `bind` and `ridmap` to
`rbind` for every CDI mount when the user namespace is remapped.

## 1. Root cause

**There is no kernel change.** podman 6.2.0 brought it in through the CDI
library it vendors.

**Kernel (verified):**
- No commit between v7.3.4 (tagged 2026-11-10T18:10:10Z) and v7.3.5
  (2026-11-17T10:14:21Z) touches `fs/namespace.c`, `fs/mnt_idmapping.c`,
  `kernel/user_namespace.c` or `security/`. The newest commits on those paths
  are all dated at or before the v7.3.4 tag. Source: GitHub API on the stable
  mirror, e.g.
  `api.github.com/repos/gregkh/linux/commits?sha=v7.3.5&path=fs/namespace.c`,
  and `commits/v7.3.4`, `commits/v7.3.5` for the tag dates.
- `can_idmap_mount()` at v7.3.5
  (`raw.githubusercontent.com/gregkh/linux/v7.3.5/fs/namespace.c`) contains:
  ```c
  /* We're not controlling the superblock. */
  if (!ns_capable(fs_userns, CAP_SYS_ADMIN))
          return -EPERM;
  ```
  Here `fs_userns` is `m->mnt_sb->s_user_ns`, which is the initial user
  namespace for btrfs and composefs. Rootless podman never holds
  `CAP_SYS_ADMIN` there.
- So rootless idmapped mounts of host filesystems are **not meant to work**,
  and they don't on this kernel (D1 to D4: btrfs and composefs, file and
  directory, NVIDIA or not).
- podman's own documentation agrees (podman 6.2.0, `podman-run(1)`, `idmap`
  mount option): "The idmap option is only supported by Podman in rootful
  mode. The Linux kernel does not allow the use of idmapped file systems for
  unprivileged users."
- The ogc patch set on top of the stable kernel was not examined. It is not
  needed to explain the failure.

**podman and CDI (verified):**
- The options come from CDI's injection, not from podman's own code. CDI
  [PR #288](https://github.com/cncf-tags/container-device-interface/pull/288)
  ("cdi: inject mount UID/GID mappings if user NS is in use.", merged
  2026-01-19, fixes CDI issue #287) adds the OCI spec's uid/gid mappings,
  as `idmap`/`ridmap`, to injected mounts when a user namespace is set.
- PRs [#370](https://github.com/cncf-tags/container-device-interface/pull/370)
  and [#371](https://github.com/cncf-tags/container-device-interface/pull/371)
  (merged 2026-11-09/10) only require both uid and gid mappings. keep-id
  sets both, so they change nothing here.
- podman 6.2.0 (released 2026-11-10) moved CDI from v1.1.0 to v1.1.1
  (podman #29719, per a maintainer in podman #30233). That matches the OCI
  config observed above: `idmap` on `bind`, `ridmap` on `rbind`, for every
  CDI mount.
- Turning it off: podman 6.2.0 has no switch (F2, man pages). The fix is
  podman 6.2.1.
- crun does not fall back silently. It aborts on EPERM (A, D*) and on EINVAL
  (F1). crun only carries out the options podman writes into the OCI
  config. Its changelog was not checked.

## 2. Upstream

- **podman [#30233](https://github.com/containers/podman/issues/30233)**:
  "[Regression 6.2.0] Rootless container fails to start with NVIDIA CDI
  devices: crun: mount_setattr: Operation not permitted". Opened 2026-11-11,
  open, labels kind/bug and regression, milestone 6.3. Same error, including
  `nvidia-cuda-mps-control`. Downgrading to 6.1.x fixes it.
  - The maintainers (Luap99, giuseppe) agree that idmapped mounts cannot
    work rootless and should not be automatic.
  - A CDI maintainer (klihub) posted a proof of concept that injects idmap
    only in the initial user namespace with `CAP_SYS_ADMIN`
    (branch `fixes/limit-idmap-injection`). It is not merged: no open CDI
    PR (searched `is:pr idmap`, 2026-11-25).
  - One user reports a manual CDI spec failing on 6.2.0 and passing on 6.2.1.
- **podman [#30293](https://github.com/podman-container-tools/podman/pull/30293)**:
  "[v6.2] downgrade tags.cncf.io/container-device-interface to v1.1.0",
  merged 2026-11-18 into `v6.2`. The proper fix is deferred to 6.3.
- **podman v6.2.1** (released 2026-11-24): "Downgraded
  tags.cncf.io/container-device-interface to v1.1.0" (#30233). v5.8.11 the
  same day does not mention CDI.
- **Bazzite**: no issue for `mount_setattr`. Image `45.20261123` brought
  podman 6.1.3 → 6.2.0. Whether a newer image already ships 6.2.1 was not
  checked (their changelog lists only changed packages; the newest images
  show no podman row).
- **Fedora**: no Red Hat bugzilla entry for podman with "mount_setattr".
  Whether 6.2.1 is in Fedora 45 updates was not checked (bodhi is not on the
  approved hosts).
- **nvidia-container-toolkit**: no issue. The only hit,
  [#2157](https://github.com/NVIDIA/nvidia-container-toolkit/pull/2157)
  ("Mount the driver params file read-only"), is unrelated.
- **Kernel**: nothing to report, see question 1.

## 3. Workarounds

**W1: no CDI, plain flags generated from the CDI spec.** Verified (H, G2:
NVML and Vulkan on the NVIDIA GPU under keep-id).
- What it is: `--device` for every `deviceNodes` path, `-v host:ctr:ro` for
  every mount, and the `create-symlinks` links as binds of their target file.
- No idmap is involved at all, so it behaves the same on every kernel.
  Libraries owned by host root show up as `nobody:nobody`, read-only, which
  is harmless.
- Not replicated, and not needed for games as far as I can tell:
  `update-ldcache` (Arch's ld.so finds `/usr/lib64` → `/usr/lib` without a
  cache), `enable-cuda-compat`, `apply-cuda-memory-limits` (CUDA only),
  `disable-device-node-modification`, `update-application-profile`
  (unknown, toolkit 1.20).
- Cost: podstage re-implements a slice of CDI.
  - It has to parse the spec, which is YAML (a new dependency or a parser
    of our own), or obtain JSON some other way (`nvidia-ctk cdi generate
    --format json` is untested here).
  - It has to pick the spec podman would pick: `/etc/cdi` and
    `/var/run/cdi`, later dirs win.
  - On this host the two specs differ. Only `/run/cdi` lists
    `/dev/nvidia-modeset` and the `apply-cuda-memory-limits` hooks, while
    the doctor checks `/etc/cdi` only.
- Risk: the hook semantics have to be followed as the toolkit changes.
  About 90 flags on the command line.

**W2: container user 0 in the default rootless userns, Steam in a nested
userns as uid 1000.** Verified for the GPU only (I).
- CDI works unchanged because there is no remap, so no `ridmap`. Inside the
  nested userns, uid 1000 is the container's root, which is the host user,
  so device and HOME access are the same as with keep-id.
- Cost: the entrypoints change. Image files owned by `player` (a subuid)
  appear as `nobody` inside the nested userns (seen for `/home/player`), so
  the image has to change too.
- Not tested: Steam's bubblewrap/pressure-vessel one namespace deeper,
  uinput/uhid, gamescope, and the stream host.
- Risk: high. It touches the whole access model.

**W3: other routes, not viable or not verified.**
- A CDI spec change cannot help: podman adds the idmap to whatever bind
  mounts the spec lists.
- `--uidmap`/`--gidmap` instead of keep-id: also remapped, so also idmapped
  (overseer's observation).
- A podman or crun option to turn it off: none in podman 6.2.0 (F2, man
  pages, `containers.conf(5)`). Upstream fixed it with a version, not an
  option.
- Rootful podman: against podstage's rootless design.
- Host side, the real fix: podman ≥ 6.2.1. On Bazzite that arrives with an
  image that carries it. Until then, roll back to an image with podman 6.1.3
  (`45.20261117`; `45.20261123` already has 6.2.0), or
  `rpm-ostree override replace` the podman package. Both change the host,
  so they are the user's decision, not podstage's.

## 4. Recommendation

The failure is a podman 6.2.0 regression with a released fix, so podstage
does not need to rebuild GPU injection for it. Options for the user:

- **R: diagnose instead of working around (recommended).** No new dependency,
  small change:
  - The doctor gets a check for podman 6.2.0 exactly with an NVIDIA GPU:
    FAIL with "podman 6.2.0 breaks CDI GPUs in rootless keep-id containers
    (podman #30233); update to 6.2.1 or newer".
  - `runtime.start` translates crun's `mount_setattr ... Operation not
    permitted` on a CDI path into the same hint, instead of the raw OCI
    error.
  - Users on podman 6.1.x or ≥ 6.2.1 see nothing new (the check is OK).
    Users on 6.2.0 get the cause and the fix instead of an OCI error.
- **W1: plain flags instead of CDI.** Verified above. It makes podstage
  independent of how podman and CDI handle idmap. That matters only if
  podman 6.3 brings the problem back; the upstream direction (#30233) is
  the opposite.
  - Cost: a CDI-spec reader. YAML means PyYAML (new dependency,
    `pyproject.toml` is protected), a parser of our own, or JSON from
    `nvidia-ctk`.
  - It has to follow podman's spec precedence (`/var/run/cdi` wins over
    `/etc/cdi`; on this host the two differ).
  - It has to follow the toolkit's hook semantics.
  - Keep it as plan B if 6.3 regresses.
- **W2: container root plus a nested user namespace.** Not recommended:
  high cost and risk, and no longer needed.

Independent of the choice, and small: the doctor's `check_cdi` only looks at
`/etc/cdi/nvidia.yaml`. Bazzite regenerates `/run/cdi/nvidia.yaml` at boot,
and that one wins in podman. The check should accept either directory.
