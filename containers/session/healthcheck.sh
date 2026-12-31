#!/bin/sh
# Probe report for `podstage healthcheck`, installed as
# podstage-healthcheck: the Vulkan devices, then the probes of what the
# stream host needs. One line per item, fields separated by a tab.
#
# The Vulkan report runs vulkaninfo once and prints one line per physical
# device:
#
#   device  INDEX  TYPE  ENCODE  NAME
#
#   TYPE    discrete, integrated, virtual, cpu or other
#   ENCODE  the codecs the device encodes with Vulkan Video, from h264, h265
#           and av1, comma-separated; "none" without a queue family with
#           QUEUE_VIDEO_ENCODE_BIT_KHR or without a codec extension
#   NAME    the rest of the line, may be empty and may hold spaces; a reader
#           splits a line into at most five fields
#
# or, when there is no device, one line
#
#   error  TEXT
#
# bwrap failed (TEXT is its message), vulkaninfo failed (TEXT ends with its
# last stderr line) or listed no device.
#
# The probes follow, each line once, after the device lines or the error:
#
#   kcmp     STATUS  TEXT   kcmp(2) under this container's seccomp profile;
#                           the stream host validates its frame import
#                           cache with it. ok; warn when the kernel lacks
#                           it or seccomp blocks it (the cache compares
#                           inode numbers instead); fail on another errno
#                           or a probe that cannot run; info on another
#                           architecture than x86_64, whose kcmp number
#                           the probe does not guess
#   sandbox  STATUS  TEXT   bwrap in bwrap, as every app of a stream runs in
#                           one and Steam's games start a second inside: ok
#                           or fail with bwrap's message
#   audio    STATUS  TEXT   pipewire with its Pulse module, and wireplumber,
#                           which the stream host starts for each session, run
#                           for a second in a temporary runtime folder with
#                           D-Bus disabled: ok, or fail with what is missing
#                           and the daemon's last output line
#   encoder  INTERFACE  CAPS
#                           the stream host's own encode probe, through the
#                           one interface it encodes with: INTERFACE is
#                           vulkan-video and CAPS the host-v3 Capabilities
#                           line `podstage-host caps` printed; or
#                           INTERFACE is error and CAPS the reason (no
#                           stream host, its exit status and last stderr
#                           line)
#
# STATUS is ok, warn, fail or info, as in the healthcheck's own lines. Exit
# 0 with at least one device, else 1: the probes never change the exit
# status, their lines carry their verdict. The caller bounds the run time.
#
# vulkaninfo and the stream host's probe run inside bwrap with the display
# nodes masked: /dev/dri is a tmpfs that holds only the render nodes, and
# /dev/null covers /dev/nvidia-modeset. A display pass (VK_KHR_display)
# opens the card nodes and wakes monitors the host has switched off.
# Nothing in the output or the exit status shows that wake, so no test
# notices when the masks go: keep them. There is no unmasked fallback. A
# machine without /dev/dri runs both under bwrap without those masks.
#
# PS_ROOT is prepended to the device paths this script looks at, PS_HOST
# replaces /usr/local/bin/podstage-host; both are set by tests only. bwrap
# is always given the real paths.
#
# These lines are the contract with the binary. vulkaninfo's own text is
# read only here, in the image that ships it, so a new vulkan-tools changes
# this script and not the binary.
set -u

tmp=$(mktemp -d) || { printf 'error\tcannot create a temp folder\n'; exit 1; }
trap 'rm -rf "$tmp"' EXIT

root=${PS_ROOT:-}
host=${PS_HOST:-/usr/local/bin/podstage-host}

# The last non-empty line of a file.
last_line() { awk 'NF { line = $0 } END { print line }' "$1"; }

# The bwrap arguments that mask the display nodes, as "$@".
set -- --dev-bind / /
if [ -d "$root/dev/dri" ]; then
    set -- "$@" --tmpfs /dev/dri
    for node in "$root"/dev/dri/renderD*; do
        [ -e "$node" ] || continue
        node=/dev/dri/${node##*/}
        set -- "$@" --dev-bind "$node" "$node"
    done
fi
if [ -e "$root/dev/nvidia-modeset" ]; then
    set -- "$@" --dev-bind /dev/null /dev/nvidia-modeset
fi

have_bwrap() { command -v bwrap >/dev/null 2>&1; }

# The device lines, or one error line; status 1 without a device.
vulkan_report() {
    if ! have_bwrap; then
        printf 'error\tno bwrap on PATH\n'
        return 1
    fi
    bwrap "$@" --die-with-parent -- vulkaninfo >"$tmp/out" 2>"$tmp/err"
    rc=$?
    if [ "$rc" -ne 0 ]; then
        # bwrap's own failures are the lines it prefixes with "bwrap: "; the
        # exit status of a vulkaninfo it started is vulkaninfo's.
        own=$(awk '/^bwrap: / { line = $0 } END { print line }' "$tmp/err")
        if [ -n "$own" ]; then
            printf 'error\t%s\n' "$own"
            return 1
        fi
        printf 'error\tvulkaninfo exited with %s: %s\n' "$rc" "$(last_line "$tmp/err")"
        return 1
    fi

    # Device sections start at "GPU<n>:" in column 0, after the instance,
    # layer and group sections, whose device lines have other forms. Within
    # a section the first deviceType and deviceName belong to the device;
    # later ones (layered API properties) are nested deeper and skipped.
    awk '
    function value(line) {
        sub(/^[^=]*=[ \t]*/, "", line)
        sub(/[ \t\r]+$/, "", line)
        return line
    }
    function flush(    enc) {
        if (idx == "") return
        enc = ""
        if (queue) {
            if (h264) enc = "h264"
            if (h265) enc = enc (enc == "" ? "" : ",") "h265"
            if (av1) enc = enc (enc == "" ? "" : ",") "av1"
        }
        printf "device\t%s\t%s\t%s\t%s\n", idx, (type == "" ? "other" : type),
            (enc == "" ? "none" : enc), name
        count++
    }
    /^GPU[0-9]+:[ \t\r]*$/ {
        flush()
        idx = $0
        sub(/^GPU/, "", idx)
        sub(/:.*/, "", idx)
        type = ""; name = ""; queue = 0; h264 = 0; h265 = 0; av1 = 0
        next
    }
    idx == "" { next }
    type == "" && /^[ \t]*deviceType[ \t]*=/ {
        t = value($0)
        if (t ~ /DISCRETE/) type = "discrete"
        else if (t ~ /INTEGRATED/) type = "integrated"
        else if (t ~ /VIRTUAL/) type = "virtual"
        else if (t ~ /CPU/) type = "cpu"
        else type = "other"
    }
    name == "" && /^[ \t]*deviceName[ \t]*=/ { name = value($0) }
    /^[ \t]*queueFlags[ \t]*=.*QUEUE_VIDEO_ENCODE_BIT_KHR/ { queue = 1 }
    /^[ \t]*VK_KHR_video_encode_h264[ \t]*:/ { h264 = 1 }
    /^[ \t]*VK_KHR_video_encode_h265[ \t]*:/ { h265 = 1 }
    /^[ \t]*VK_KHR_video_encode_av1[ \t]*:/ { av1 = 1 }
    END {
        flush()
        if (count == 0) print "error\tvulkaninfo listed no device"
        exit (count == 0)
    }
    ' "$tmp/out"
}

# kcmp(KCMP_FILE) on two descriptors of one file: 0 when the call answers.
# 312 is kcmp on x86_64. python3 is in the image for umu-run.
KCMP_PROBE='
import ctypes, os
libc = ctypes.CDLL(None, use_errno=True)
fd = os.open("/dev/null", os.O_RDONLY)
dup = os.dup(fd)
pid = ctypes.c_long(os.getpid())
args = (pid, pid, ctypes.c_long(0), ctypes.c_long(fd), ctypes.c_long(dup))
r = libc.syscall(ctypes.c_long(312), *args)
print("ok" if r == 0 else "errno %d" % ctypes.get_errno())
'
FALLBACK='the frame import cache compares inode numbers instead'

kcmp_probe() {
    arch=$(uname -m)
    if [ "$arch" != x86_64 ]; then
        printf 'kcmp\tinfo\tnot checked on %s\n' "$arch"
        return
    fi
    answer=$(python3 -I -c "$KCMP_PROBE" 2>"$tmp/kcmp.err")
    case $answer in
        ok) printf 'kcmp\tok\tkcmp(2) answers\n' ;;
        "errno 38") printf 'kcmp\twarn\tthe kernel has no kcmp(2) (CONFIG_CHECKPOINT_RESTORE), %s\n' "$FALLBACK" ;;
        "errno 1") printf 'kcmp\twarn\tkcmp(2) is blocked by seccomp, %s\n' "$FALLBACK" ;;
        "errno "*) printf 'kcmp\tfail\tkcmp(2) fails with %s\n' "$answer" ;;
        "") printf 'kcmp\tfail\tthe kcmp probe did not run: %s\n' "$(last_line "$tmp/kcmp.err")" ;;
        *) printf 'kcmp\tfail\tthe kcmp probe answered %s\n' "$(printf '%s' "$answer" | head -n 1)" ;;
    esac
}

sandbox_probe() {
    if ! have_bwrap; then
        printf 'sandbox\tfail\tno bwrap on PATH\n'
        return
    fi
    if bwrap --unshare-user --unshare-pid --bind / / --dev /dev --proc /proc -- \
        bwrap --unshare-user --dev-bind / / -- true \
        </dev/null >/dev/null 2>"$tmp/nest.err"; then
        printf 'sandbox\tok\tbwrap nests a sandbox in a sandbox\n'
    else
        printf 'sandbox\tfail\tbwrap cannot nest a sandbox, a stream cannot start its app: %s\n' \
            "$(last_line "$tmp/nest.err")"
    fi
}

# The sound daemons with the settings of a session's: a runtime folder of
# their own, no D-Bus, the Pulse module, and WirePlumber without device
# monitors and without its parts that need a session bus (its default
# profile can fail on an image whose sessions have sound). The settings are
# drop-ins of the probe's folder over the image's own configs; config and
# state are that folder, so nothing of the sandbox HOME is read or written.
# The Pulse address is the session's: without one the module in the daemon
# binds pulse/native-pipewire-0, and the probe fails on every image.
# Both daemons are killed before the line is printed.
audio_dropins() {
    mkdir -p "$1/pipewire/pipewire.conf.d" "$1/wireplumber/wireplumber.conf.d" || return 1
    cat >"$1/pipewire/pipewire.conf.d/99-podstage-probe.conf" <<'CONF'
context.modules = [
    { name = libpipewire-module-protocol-pulse }
]
pulse.properties = {
    server.address = [ "unix:native" ]
}
CONF
    cat >"$1/wireplumber/wireplumber.conf.d/99-podstage-probe.conf" <<'CONF'
wireplumber.profiles = {
  main = {
    monitor.alsa = disabled
    monitor.alsa-midi = disabled
    monitor.bluez = disabled
    monitor.bluez-midi = disabled
    monitor.bluez.seat-monitoring = disabled
    monitor.v4l2 = disabled
    monitor.libcamera = disabled
    support.dbus = disabled
    support.reserve-device = disabled
    support.logind = disabled
    support.portal-permissionstore = disabled
  }
}
CONF
}

audio_probe() {
    for daemon in pipewire wireplumber; do
        if ! command -v "$daemon" >/dev/null 2>&1; then
            printf 'audio\tfail\tno %s on PATH\n' "$daemon"
            return
        fi
    done
    dir=$tmp/audio
    if ! mkdir -m 700 "$dir" || ! audio_dropins "$dir"; then
        printf 'audio\tfail\tcannot write the probe config in %s\n' "$dir"
        return
    fi
    set -- env XDG_RUNTIME_DIR="$dir" PIPEWIRE_RUNTIME_DIR="$dir" \
        XDG_CONFIG_HOME="$dir" XDG_STATE_HOME="$dir" \
        DBUS_SESSION_BUS_ADDRESS=disabled: PIPEWIRE_LOG_SYSTEMD=false
    "$@" pipewire </dev/null >"$tmp/pipewire.log" 2>&1 &
    pipewire_pid=$!
    # WirePlumber exits when it finds no server: wait for the socket.
    tries=0
    while [ ! -S "$dir/pipewire-0" ] && [ "$tries" -lt 50 ] &&
        kill -0 "$pipewire_pid" 2>/dev/null; do
        sleep 0.1
        tries=$((tries + 1))
    done
    wireplumber_pid=
    failed=
    why='does not start with D-Bus disabled'
    if [ -S "$dir/pipewire-0" ]; then
        "$@" wireplumber </dev/null >"$tmp/wireplumber.log" 2>&1 &
        wireplumber_pid=$!
        sleep 1
        kill -0 "$wireplumber_pid" 2>/dev/null || failed=wireplumber
        if ! kill -0 "$pipewire_pid" 2>/dev/null; then
            failed=pipewire
        elif [ -z "$failed" ] && [ ! -S "$dir/pulse/native" ]; then
            failed=pipewire
            why='gives no Pulse socket'
        fi
    else
        failed=pipewire
    fi
    for pid in $pipewire_pid $wireplumber_pid; do
        kill -s KILL "$pid" 2>/dev/null
        wait "$pid" 2>/dev/null
    done
    if [ -z "$failed" ]; then
        printf 'audio\tok\tpipewire and wireplumber start with D-Bus disabled\n'
    else
        printf 'audio\tfail\t%s %s, a stream has no sound: %s\n' \
            "$failed" "$why" "$(last_line "$tmp/$failed.log")"
    fi
}

encoder_line() {
    if [ ! -x "$host" ]; then
        printf 'encoder\terror\tno stream host at %s\n' "$host"
        return
    fi
    if ! have_bwrap; then
        printf 'encoder\terror\tno bwrap on PATH\n'
        return
    fi
    bwrap "$@" --die-with-parent -- "$host" caps >"$tmp/caps" 2>"$tmp/caps.err"
    rc=$?
    caps=$(head -n 1 "$tmp/caps")
    if [ "$rc" -eq 0 ] && [ -n "$caps" ]; then
        printf 'encoder\tvulkan-video\t%s\n' "$caps"
        return
    fi
    own=$(awk '/^bwrap: / { line = $0 } END { print line }' "$tmp/caps.err")
    if [ -n "$own" ]; then
        printf 'encoder\terror\t%s\n' "$own"
    else
        printf 'encoder\terror\t%s caps exited with %s: %s\n' \
            "${host##*/}" "$rc" "$(last_line "$tmp/caps.err")"
    fi
}

vulkan_report "$@"
status=$?
kcmp_probe
sandbox_probe
audio_probe
encoder_line "$@"
exit "$status"
