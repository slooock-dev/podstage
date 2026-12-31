#!/bin/sh
# podstage session entrypoint, the child of the image's init (catatonit),
# which reaps orphans and forwards signals. Every mode ends in `exec`, so the
# mode's program takes this script's place under the init.
#
#   podstage-entrypoint MODE [ARGS...]
#
# The mode is the first argument after the image in the host's `podman run`;
# the host passes the full flags of the stream host's modes as ARGS.
#
#   stream [ARGS...]       start the session D-Bus, the system bus stub and
#                          the save watcher in the background, then
#                          exec `podstage-host session ARGS` with the
#                          stream host's HOME (see below). Without ARGS
#                          they are `--config <share dir>/session.json`, the
#                          file the host writes before the run. Needs the
#                          stream host and the read-only binary
#   head ARGS...           exec `podstage-host head ARGS`. Refused without
#                          the identity folder the host mounts at
#                          /run/podstage-head/identity and without the
#                          socket folder it mounts at /run/podstage-head/sock:
#                          a socket in the container's own folder reaches
#                          no service, and only the service notices
#   caps [ARGS...]         exec `podstage-host caps ARGS`; its capabilities
#                          line is the only output on stdout
#   identity ARGS...       exec `podstage-host identity ARGS`. Refused
#                          without the identity folder mounted: an identity
#                          written into the container's own layer is gone
#                          with the container, silently
#   healthcheck [ARGS...]  exec the read-only binary as `podstage healthcheck
#                          [ARGS...]`: one line per check, exit 1 on any
#                          failure
#   shell [ARGS...]        exec bash [ARGS...]; `shell -c CMD` runs CMD
#   launcher [ARGS...]     the podstage launcher of the running session,
#                          restarted after every exit; the app of the
#                          stream, so its end blacks the stream. Gives up
#                          with exit 1 on the sixth start within 60 s, at
#                          once without the program. Touches nothing of the
#                          session: no runtime dir, no share dir
#
# A mode that needs a program or a mount that is not there prints one error
# line naming it and exits 1. No mode or another one prints the usage and
# exits 2. A refused mode changes nothing. Before a mode runs, the runtime
# dir exists with mode 0700 and the entrypoint's own file in the share dir
# is gone (see below). Nothing of this script goes to stdout.
#
# Inputs:
#   HOME             the sandbox HOME; the host writes its own static binary
#                    to $HOME/.local/share/podstage/bin/podstage at every
#                    start, the copy the app sandbox runs. No program outside
#                    the app sandbox runs that copy
#   PS_EXEC_BIN      the binary the save watcher and the healthcheck run,
#                    default /run/podstage-bin/podstage, where the host binds
#                    its own read-only at every start (the one every `podman
#                    exec` runs too: a copy in the HOME is the session's to
#                    change); set by tests only
#   PS_HOST_HOME     the stream host's HOME, default
#                    /usr/local/lib/podstage-host, a folder the image makes
#                    as root below /usr, where no mount row of a session can
#                    reach; set by tests only
#   PS_DBUS_CONFIG   the config both D-Bus daemons read, default
#                    /usr/local/share/podstage/session-bus.conf; set by
#                    tests only
#   XDG_RUNTIME_DIR  image default /run/user/1000; $TMPDIR/xdg-<uid> (TMPDIR
#                    default /tmp) when that cannot be created
#   PS_SHARE_DIR     the share dir, default /run/podstage, where the host
#                    binds the session's share dir; set by tests only
#   PS_HEAD_DIR      the head's folder, default /run/podstage-head, where
#                    the host mounts the identity and the socket folder;
#                    set by tests only
#   PS_HOST          the stream host, default /usr/local/bin/podstage-host;
#                    set by tests only
#   PS_LAUNCHER      the launcher program, default
#                    /usr/local/bin/podstage-launcher; set by tests only
#   PS_LAUNCHER_RESTART_DELAY
#                    pause before the launcher restarts, default 1; set by
#                    tests only
#   PS_WATCH_RESTART_S
#                    pause before the save watcher restarts, default 5;
#                    set by tests only
#   PS_DBUS_DAEMON   the D-Bus daemon, default dbus-daemon; set by tests only
#   PS_SYSTEM_BUS    the system bus socket, default
#                    /run/dbus/system_bus_socket; set by tests only
set -u

log() { printf '[podstage] %s\n' "$*" >&2; }

usage() {
    log "error: $1"
    cat >&2 <<'USAGE'
usage: podstage-entrypoint MODE [ARGS...]
  stream [ARGS...]       run the save watcher and `podstage-host session`
  head ARGS...           run `podstage-host head`
  caps [ARGS...]         run `podstage-host caps`
  identity ARGS...       run `podstage-host identity`
  healthcheck [ARGS...]  run the read-only binary's `podstage healthcheck`
  shell [ARGS...]        run bash with ARGS
  launcher [ARGS...]     run the launcher, restarted on every exit
USAGE
    exit 2
}

bin=${PS_EXEC_BIN:-/run/podstage-bin/podstage}
share=${PS_SHARE_DIR:-/run/podstage}
head_dir=${PS_HEAD_DIR:-/run/podstage-head}
host=${PS_HOST:-/usr/local/bin/podstage-host}
restart=${PS_WATCH_RESTART_S:-5}
dbus=${PS_DBUS_DAEMON:-dbus-daemon}
bus_config=${PS_DBUS_CONFIG:-/usr/local/share/podstage/session-bus.conf}
system_bus=${PS_SYSTEM_BUS:-/run/dbus/system_bus_socket}
host_home=${PS_HOST_HOME:-/usr/local/lib/podstage-host}

need_bin() {
    if [ ! -x "$bin" ]; then
        log "error: no executable podstage binary at $bin, the host binds it read-only at every start"
        exit 1
    fi
}

need_host() {
    if [ ! -x "$host" ]; then
        log "error: no executable stream host at $host, this image is of another recipe: rebuild it"
        exit 1
    fi
}

need_identity() {
    if [ ! -d "$head_dir/identity" ]; then
        log "error: no identity folder at $head_dir/identity, the host mounts it"
        exit 1
    fi
}

need_socket_folder() {
    if [ ! -d "$head_dir/sock" ]; then
        log "error: no socket folder at $head_dir/sock, the host mounts it"
        exit 1
    fi
}

# Before any setup: the launcher runs inside a running session, whose
# runtime dir and share dir files are live.
run_launcher() {
    launcher=${PS_LAUNCHER:-/usr/local/bin/podstage-launcher}
    delay=${PS_LAUNCHER_RESTART_DELAY:-1}
    if [ ! -x "$launcher" ]; then
        log "error: no executable launcher at $launcher, rebuild the image"
        exit 1
    fi
    starts=""
    first=1
    status=0
    while :; do
        now=$(date +%s)
        kept=""
        n=0
        for t in $starts; do
            if [ $((now - t)) -lt 60 ]; then
                kept="$kept $t"
                n=$((n + 1))
            fi
        done
        if [ "$n" -ge 5 ]; then
            log "the launcher exited ($status) 5 times within 60 s, giving up"
            exit 1
        fi
        if [ "$first" = 0 ]; then
            log "the launcher exited ($status), restarting"
            sleep "$delay"
        fi
        first=0
        starts="$kept $(date +%s)"
        "$launcher" "$@"
        status=$?
    done
}

mode=${1:-}
if [ "$mode" = launcher ]; then
    shift
    run_launcher "$@"
fi
case $mode in
    stream) need_host; need_bin; shift ;;
    head) need_host; need_identity; need_socket_folder; shift ;;
    identity) need_host; need_identity; shift ;;
    caps) need_host; shift ;;
    healthcheck) need_bin; shift ;;
    shell) shift ;;
    "") usage "no mode given" ;;
    *) usage "unknown mode '$mode'" ;;
esac

# Steam, the compositor and audio need a private runtime dir. /run/user may not
# be writable for this user in a rootless container. A mode never runs
# without one: Steam and the audio stack fail later with errors that do not
# name it.
uid=$(id -u)
XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$uid}
if ! mkdir -p "$XDG_RUNTIME_DIR" 2>/dev/null; then
    XDG_RUNTIME_DIR=${TMPDIR:-/tmp}/xdg-$uid
    if ! mkdir -p "$XDG_RUNTIME_DIR" 2>/dev/null; then
        log "error: cannot create a runtime dir, $XDG_RUNTIME_DIR included"
        exit 1
    fi
fi
if ! chmod 700 "$XDG_RUNTIME_DIR" 2>/dev/null; then
    log "error: cannot make the runtime dir $XDG_RUNTIME_DIR private"
    exit 1
fi
export XDG_RUNTIME_DIR

# Several programs write into the share dir. The entrypoint owns one file
# there, app/perf.json, the frame times the monitor shows for the running
# session: the folder outlives the container, so a stale one would be shown
# as this run's. Every other file belongs to another writer and stays:
# session.json (the host, written before the container starts), host.sock,
# stream.json and stats.json (the stream host), app/launch.json (the launch
# helper, judged by its own `since`). Removing one of those breaks the
# session silently. A missing share dir (a plain `podman run`, the head) is
# no error and is not created.
rm -f "$share/app/perf.json"

# The save watcher syncs the sandbox's save files for the whole session, in
# a background loop; the stream host's exit ends the init and with it the
# container and the loop. A watcher that exits is restarted after the
# pause, so a crash costs one pause of syncing, not the rest of the session.
# Its output goes to a file in the runtime dir, the journal stays the
# stream host's.
watch_saves() {
    while :; do
        "$bin" saves watch
        log "saves watch exited with $?, restart in $restart s"
        sleep "$restart"
    done
}

# Steam needs a session D-Bus: without one it crash-loops. Its gamepad UI
# asks the system bus for the network state and stays offline without an
# answer; a private bus at the system bus path answers "no such service",
# which it takes as online. The container has neither bus, so the stream
# mode starts both before the stream host and exports the session bus's
# address, which the stream host hands to the app. A missing daemon or a
# bus that does not come up within its bound is logged, not fatal: the
# stream itself runs without D-Bus. A socket already there is kept.
# Both daemons run outside the app sandbox and read the image's own config,
# never `--session`: the stock session config activates services from
# $XDG_RUNTIME_DIR/dbus-1/services and $HOME/.local/share/dbus-1/services,
# both writable from inside the app sandbox, and the daemon would start the
# program a game names there outside bwrap. With that config a daemon loads
# no file of the HOME, so it keeps the sandbox HOME.
start_bus() {
    "$dbus" --config-file="$bus_config" --address="unix:path=$1" --nofork --nopidfile --syslog-only \
        </dev/null >/dev/null 2>&1 &
    i=0
    while [ ! -S "$1" ] && [ "$i" -lt "$2" ]; do
        sleep 0.1
        i=$((i + 1))
    done
    [ -S "$1" ] || log "no D-Bus at $1 after $(($2 / 10)) s, Steam may crash-loop"
}

start_buses() {
    if ! command -v "$dbus" >/dev/null 2>&1; then
        log "no $dbus, no session D-Bus: Steam may crash-loop"
        return
    fi
    export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
    [ -S "$XDG_RUNTIME_DIR/bus" ] || start_bus "$XDG_RUNTIME_DIR/bus" 30
    if [ -S "$system_bus" ]; then
        :
    elif mkdir -p "${system_bus%/*}" 2>/dev/null; then
        start_bus "$system_bus" 20
    else
        log "cannot create ${system_bus%/*}, no system D-Bus: Steam's gamepad UI may stay offline"
    fi
}

# The stream host runs with a HOME of the image that no session writes,
# and without XDG base folders set, so they lie below that HOME. With the
# sandbox HOME, the Vulkan loader of its probe, compositor and encoder
# would load the driver and layer manifests a game wrote into
# ~/.config/vulkan or ~/.local/share/vulkan, and with them the game's code
# into the stream host, outside the app sandbox, at every start of the
# sandbox; silently. The app gets the sandbox HOME back from the stream
# host's app config (PS_APP_HOME). XDG base folders a caller set reach
# neither the stream host nor the app.
host_env() {
    PS_APP_HOME=$HOME
    HOME=$host_home
    export PS_APP_HOME HOME
    unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME
}

case $mode in
    stream)
        start_buses
        # `exec` redirects for good: a redirection on the call would keep
        # copies of the stream host's stdout and stderr open in the loop.
        (
            exec </dev/null >>"$XDG_RUNTIME_DIR/saves-watch.log" 2>&1
            watch_saves
        ) &
        if [ "$#" -eq 0 ]; then
            set -- --config "$share/session.json"
        fi
        host_env
        exec "$host" session "$@" ;;
    head | caps | identity)
        host_env
        exec "$host" "$mode" "$@" ;;
    healthcheck) exec "$bin" healthcheck "$@" ;;
    shell) exec bash "$@" ;;
esac
