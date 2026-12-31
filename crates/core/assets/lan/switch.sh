#!/bin/sh
# What the switch of the session LAN runs: it ends after five looks, three
# seconds apart, at a bridge without a port. nic.sh makes the bridge.
empty=0
while [ "$empty" -lt 5 ]; do
    sleep 3
    set -- /sys/class/net/lan/brif/*
    if [ -e "$1" ]; then empty=0; else empty=$((empty + 1)); fi
done
