#!/usr/bin/env bash
# Prepares the cargo target directory of a gate container, fetches the vendored
# sources and runs the command. Runs inside the container (tools/gate.sh) with
# CARGO_TARGET_DIR set. PODSTAGE_WORKTREE names the worktree mounted at this
# path when the target is the one all worktrees share; unset for a target of
# the worktree's own, which needs neither the lock nor the touching.
set -eu

# `podman run` hands SIGINT and SIGTERM to the container's first process only,
# which ignores them without a handler, and a shell holds SIGINT back while a
# program runs in its foreground: a cancelled run would go on and keep the
# lock. So the run is a child in a process group of its own (job control, which
# also keeps its SIGINT default) and this shell only waits for it. Its exit
# ends the container with everything in it.
if [ "${1:-}" != --supervised ]; then
    set -m
    "$0" --supervised "$@" &
    child=$!
    trap 'kill -s KILL -- "-$child" 2>/dev/null; exit 130' INT
    trap 'kill -s KILL -- "-$child" 2>/dev/null; exit 143' TERM
    wait "$child"
    exit
fi
shift

target=${CARGO_TARGET_DIR:?}
worktree=${PODSTAGE_WORKTREE:-}
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
mkdir -p "$target"

# One run at a time on the shared target, held until the command ends. cargo's
# own lock covers compiling only: the tests of one run would then execute
# binaries another worktree has just rebuilt.
if [ -n "$worktree" ]; then
    exec 9<"$target"
    if ! flock -n 9; then
        echo "waiting for another run on the shared target" >&2
        flock 9
    fi
fi

# A new toolchain rebuilds everything, so what the old one built is only
# disk space.
rustc=$(rustc --version)
if [ -f "$target/.rustc-version" ] && [ "$(cat "$target/.rustc-version")" != "$rustc" ]; then
    echo "shared target: the toolchain changed, emptying it" >&2
    # tmp is a mount in the gate (tools/gate.sh), which can neither be changed
    # nor removed.
    mounted=""
    ! mountpoint -q "$target/tmp" || mounted=1
    old() {
        find "$target" -mindepth 1 -maxdepth 1 ! -name .rustc-version ${mounted:+! -name tmp} "$@"
    }
    # A killed test run leaves closed folders below tmp.
    old -exec chmod -R u+rwX {} +
    old -exec rm -rf --one-file-system {} +
fi
printf '%s\n' "$rustc" >"$target/.rustc-version"

tools/fetch_vendor.sh

# Every worktree has the same path in the container, and cargo takes an
# output for fresh when no source is newer than it. After another worktree's
# run its binaries would pass for this one's, silently: touching the sources
# rebuilds the path crates, registry crates stay. A vendored tree fetched anew
# may carry old file times, so its stamp counts too. Ignored files (homes/) are
# left alone, vendor/src aside.
sources=$(printf '%s\n' "$worktree"; cat vendor/src/*/.podstage-applied 2>/dev/null || true)
if [ -n "$worktree" ] && [ "$(cat "$target/.worktree" 2>/dev/null)" != "$sources" ]; then
    rm -f "$target/.worktree"
    list=$(mktemp)
    git ls-files -z --cached --others --exclude-standard >"$list"
    if [ -d vendor/src ]; then
        find vendor/src -type f -print0 >>"$list"
    fi
    xargs -0 -r touch -c -h -- <"$list"
    rm -f "$list"
    printf '%s\n' "$sources" >"$target/.worktree"
fi

exec "$@"
