#!/bin/sh
# In a session that could not join the session LAN: its host name leaves the
# address nothing answers at and becomes another name of the container's own
# line, as podman writes it for a session without a LAN. Written in place:
# the file is a mount.
#
# retract.sh ADDRESS CONTAINER_NAME HOST_NAME
new=$(sed -e "/^$1[[:space:]]/d" -e "s/[[:space:]]$2\$/& $3/" /etc/hosts) &&
    printf '%s\n' "$new" >/etc/hosts
