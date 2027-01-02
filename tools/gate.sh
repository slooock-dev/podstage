#!/bin/sh
# Runs the gate (or any command) in the pinned development container with
# the worktree mounted. The host's own cargo is not used.
# tools/shared_target.sh fetches vendor/src first: without it no cargo command
# of the workspace loads.
set -eu

usage() {
    cat <<'USAGE'
usage: tools/gate.sh                  run the full gate (cargo xtask gate)
       tools/gate.sh --run <command>  run <command> in the same container
       tools/gate.sh --help           print this text
USAGE
}

case "${1:-}" in
    --help | -h) usage; exit 0 ;;
    --run) shift; [ "$#" -gt 0 ] || { usage >&2; exit 2; } ;;
    "") set -- cargo xtask gate ;;
    *) usage >&2; exit 2 ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
containerfile="$root/containers/dev/Containerfile"
hash=$(sha256sum "$containerfile" | cut -c1-12)
image="localhost/podstage-dev:$hash"

if ! podman image exists "$image"; then
    podman build --tag "$image" --file "$containerfile" "$root/containers/dev"
fi

# A linked worktree keeps its repository outside the tree; `xtask names`
# asks git for the file list.
gitdir=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)

# target/ stays in the worktree for logs and for what a command copies out of
# the shared target; a new worktree has none.
mkdir -p "$root/target"

# label=disable: the worktree is not relabeled. keep-id: what the container
# writes stays owned by the user. tools/shared_target.sh is the first process
# and ends the run on SIGINT or SIGTERM.
# No :U on the volumes: a new volume belongs to the user already, and :U walks
# the whole volume on every start, failing on a file that a running build
# removes meanwhile. PODSTAGE_REQUIRE_BROWSER: a browser test fails here
# instead of skipping. PODSTAGE_REQUIRE_LAN: the same for a test case that
# needs a LAN address (the container's network has one; on a host without a
# default route the gate fails there). line-tables-only keeps file and
# line in backtraces at a fraction of the size.
#
# The target volume is one for all worktrees, mounted at /work each, so
# unchanged crates are built once; runs on it wait for each other
# (tools/shared_target.sh). On the build server (thelab-run sets THELAB_RUN=1)
# the gates of several worktrees run side by side, so each builds into a folder
# of its own and takes compiled crates from one sccache volume
# (tools/sccache.sh), CMake's C and C++ objects included: without the
# launchers shaderc is compiled anew in each worktree. Each container runs its
# own sccache server, its network its own: an entry is renamed into place, and
# a write or read that another server's eviction or start breaks costs a
# compile, not the run. Incremental output is never cached.
#
# tmp in the target folder is memory. The tests keep there what may not lie in
# /tmp, and each atomic write of the product syncs: on the disk the builds
# write to, a sync waits for their output too, and a test with a limit for a
# call that hangs fails on a busy machine.
#
# The vendor cache volume keeps the downloaded sources of vendor/pins.toml
# (tools/fetch_vendor.sh).
set -- "$image" tools/shared_target.sh "$@"
set -- --volume podstage-vendor-cache:/vendor-cache \
    --env PODSTAGE_VENDOR_CACHE=/vendor-cache "$@"
if [ "${THELAB_RUN:-}" = 1 ]; then
    # A mount point podman has to make belongs to the container's root, and so
    # does the target folder above it: cargo could not write there.
    mkdir -p "$root/target/gate/tmp"
    set -- --env CARGO_TARGET_DIR=/work/target/gate \
        --tmpfs /work/target/gate/tmp:mode=1777,exec \
        --volume podstage-sccache:/sccache \
        --env RUSTC_WRAPPER=/work/tools/sccache.sh \
        --env CMAKE_C_COMPILER_LAUNCHER=sccache \
        --env CMAKE_CXX_COMPILER_LAUNCHER=sccache \
        --env SCCACHE_DIR=/sccache \
        --env SCCACHE_CACHE_SIZE=20G \
        --env SCCACHE_IDLE_TIMEOUT=0 \
        --env CARGO_INCREMENTAL=0 "$@"
else
    set -- --env CARGO_TARGET_DIR=/cargo-target \
        --tmpfs /cargo-target/tmp:mode=1777,exec \
        --env "PODSTAGE_WORKTREE=$root" \
        --volume podstage-dev-target:/cargo-target "$@"
fi

exec podman run --rm \
    --name "podstage-gate-$$" \
    --userns=keep-id \
    --env PODSTAGE_REQUIRE_BROWSER=1 \
    --env PODSTAGE_REQUIRE_LAN=1 \
    --env CARGO_PROFILE_DEV_DEBUG=line-tables-only \
    --env CARGO_PROFILE_TEST_DEBUG=line-tables-only \
    --security-opt label=disable \
    --volume "$root:/work" \
    --volume "$gitdir:$gitdir:ro" \
    --volume podstage-dev-cargo:/cargo-home \
    --workdir /work \
    "$@"
