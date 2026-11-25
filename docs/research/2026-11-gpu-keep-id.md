# NVIDIA GPU fails under rootless podman with `--userns=keep-id` (Nov 2026)

## Plan and status

- Checked (on the affected host, 2026-11-25): the failure reproduced, where
  `ridmap` comes from (the generated OCI config), which idmapped mounts the
  kernel refuses, how crun handles the errors, and three workarounds run
  end to end (W1, W2 and the CDI-spec idea in W3).
- Not checked, needs network (not approved yet): the kernel commit between
  7.3.4 and 7.3.5, the podman source that adds `ridmap`, and upstream issues
  (question 2). Suggested hosts: `git.kernel.org`, `lore.kernel.org`,
  `cdn.kernel.org` (stable changelogs), `github.com` (containers/podman,
  containers/crun, NVIDIA/nvidia-container-toolkit, ublue-os/bazzite).
- Next: after the decision on question 4, the runtime change (stage 1). With
  network approval: fill in questions 1 and 2.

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
cannot be re-tested here. That 7.3.4 worked and that podman, crun and nvidia
did not change between the images comes from the overseer's report
(unverified by me).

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

**Verified:**
- On 7.3.5 the kernel refuses `mount_setattr(MOUNT_ATTR_IDMAP)` from rootless
  podman for **any** host filesystem: btrfs and composefs, files and
  directories (D1 to D4). Nothing about it is specific to NVIDIA or CDI. The
  NVIDIA files are just the first idmapped mounts a podstage container gets.
- With keep-id, podman adds `ridmap`/`idmap` to all CDI bind mounts (OCI
  config above). There is no CLI switch for it (F2, and no matching option in
  `podman-run(1)` or `containers.conf(5)`).
- podman's own documentation (podman 6.2.0, `podman-run(1)`, `idmap` mount
  option): "The idmap option is only supported by Podman in rootful mode. The
  Linux kernel does not allow the use of idmapped file systems for
  unprivileged users."
- crun does not fall back silently. It aborts on EPERM (A, D*) and on EINVAL
  (F1). So 7.3.4 did not "work" through a crun errno fallback.
- This kernel has no sysctl for idmapped mounts or user namespaces
  (`/proc/sys/{kernel,fs,user}`).

**Assumptions (need the kernel and podman sources):**
- The kernel checks for `CAP_SYS_ADMIN` in the user namespace that owns the
  filesystem's superblock (`can_idmap_mount()` in `fs/namespace.c`, from
  memory, not checked against 7.3.5). That is the initial namespace for
  btrfs and composefs, so the EPERM is intended behaviour, matching podman's
  documentation.
- That 7.3.4 accepted the same mounts would then mean 7.3.4 (or the ogc
  patch set on top of it) allowed something that 7.3.5 closed again, for
  example as a stable fix. I could not identify the commit offline.
- The podman code that adds `ridmap` to CDI mounts was not identified (no
  source access). Observed behaviour: every CDI bind mount, as soon as the
  user namespace is remapped.

## 2. Upstream

Not researched: no network. To look up once hosts are approved:
- Kernel: 7.3.5 stable changelog, `fs/namespace.c` and `fs/mnt_idmapping.c`
  between v7.3.4 and v7.3.5, and lore threads about idmapped mounts in user
  namespaces.
- podman: the change that idmaps CDI mounts under a remapped userns (the
  man page says rootless idmap is unsupported, so this may be a podman bug).
- crun 1.31: `ridmap` handling.
- nvidia-container-toolkit and Bazzite/ublue: reports with "mount_setattr"
  plus "nvidia" or "keep-id".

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
  uinput/uhid, gamescope, and moonshine.
- Risk: high. It touches the whole access model.

**W3: other routes, not viable or not verified.**
- A CDI spec change cannot help: podman adds the idmap to whatever bind
  mounts the spec lists.
- `--uidmap`/`--gidmap` instead of keep-id: also remapped, so also idmapped
  (overseer's observation).
- A podman or crun option to turn it off: none found in the 6.2.0 man pages
  or `containers.conf(5)`. Needs the source to be sure.
- Rootful podman: against podstage's rootless design.
- Host side: pin or roll back to a 7.3.4 image
  (`rpm-ostree rebase` to the dated tag `45.20261117`). Changes the host and
  misses security fixes, so it is a user's stopgap, not a podstage fix.

## 4. Recommendation

Use W1 for NVIDIA in both `runtime.container_flags` and the doctor's
`_vulkaninfo_argv`, always rather than as a fallback. AMD/Intel already use
plain `/dev/dri` and are unaffected.

- Users on unaffected kernels: they get the same libraries and nodes as
  today, minus the idmap (the files show up as `nobody`, still read-only),
  minus the CUDA-only hooks. Games see no difference that I know of. One
  code path for every kernel, so there is no detection and no second start
  attempt.
- Users on affected kernels: the GPU works again.
- Expensive decisions for the overseer, before stage 1:
  1. How to read the CDI spec: PyYAML (new dependency, `pyproject.toml` is
     protected), a minimal parser of our own, or JSON from `nvidia-ctk`.
     My recommendation is PyYAML: the spec format is real YAML and owned by
     NVIDIA.
  2. Which spec to follow: podman's precedence (`/etc/cdi`, then
     `/var/run/cdi` wins). The doctor check should look in both.
- Fallback if W1 turns out incomplete in a real session: keep W2 as the
  second option. It needs a Steam session test before anyone commits to it.
- Before stage 1: a full podstage session (sunshine and moonshine) with W1
  on this host, as an acceptance test.
