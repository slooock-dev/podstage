#!/bin/sh
# Puts a session on the session LAN: `lan0` in its network, the other end a
# port of the bridge in the switch's. Runs in podman's user namespace
# (`podman unshare`), which owns both networks.
#
# nic.sh SWITCH_PID SESSION_PID PORT ADDRESS/LENGTH SWITCH_PIDNS SESSION_PIDNS
switch=$1 session=$2 port=$3 address=$4 switch_ns=$5 session_ns=$6

# A pid may name another process by now: both must still be in the pid
# namespace the caller read for the containers.
belong() {
    [ "$(readlink "/proc/$switch/ns/pid")" = "pid:[$switch_ns]" ] &&
        [ "$(readlink "/proc/$session/ns/pid")" = "pid:[$session_ns]" ]
}
s() { nsenter -t "$switch" -n ip "$@"; }
c() { nsenter -t "$session" -n ip "$@"; }

belong || {
    echo "a container ended" >&2
    exit 1
}
trap 's link del "$port" 2>/dev/null' EXIT
set -e
# mcast_snooping 0: no router queries on this bridge, and a snooping one drops
# multicast some minutes later, silently.
s link show lan >/dev/null 2>&1 || s link add lan type bridge mcast_snooping 0
s link set lan addrgenmode none up
s link del "$port" 2>/dev/null || :
s link add "$port" type veth peer name lan0 netns "$session"
s link set "$port" addrgenmode none master lan up
c addr add "$address" brd + dev lan0
# addrgenmode none: no IPv6 address, which the streamer's gate does not know
# as one of this LAN.
c link set lan0 addrgenmode none up
# A game's limited broadcast and its multicast leave over the default route
# otherwise, which is pasta's.
c route add broadcast 255.255.255.255 dev lan0
c route add 224.0.0.0/4 dev lan0
belong
trap - EXIT
