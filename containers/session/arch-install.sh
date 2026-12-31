#!/bin/sh
# arch-install <package>...: installs the packages and every update in one
# pacman transaction, from the one server the image's mirrorlist names
# (archive.archlinux.org, the repositories as they were on ARCH_DATE).
#
# pacman drops a file after ten seconds without data and has no second
# server to ask. So the download is a step of its own and runs again; what
# arrived stays in the cache and is not fetched twice. A live mirror is no
# way out: it serves other versions, and the image would be another one,
# silently. Only what pacman reports as a failed transfer runs again: a full
# disk (which it reports as one too), a package the archive lacks or a
# signature that does not hold ends the build at once.
#
# The keyring goes first, so packages signed by new keys verify. The package
# cache is emptied by hand: `pacman -Scc --noconfirm` answers N to its own
# question and keeps every package in the image, silently, and without
# `--noconfirm` it fails on the folder a download step leaves there.
#
# A line that starts with "podstage: " is what `podstage runtime build`
# reports first when the build fails.
set -eu
# The errors are told apart by pacman's own words.
export LC_ALL=C

tries=5
pause=${ARCH_INSTALL_PAUSE:-20}

fetch() {
    pacman -Sy --noconfirm --needed archlinux-keyring &&
        pacman -Suw --noconfirm --needed "$@"
}

# Ends the build with the first error of $errors that matches $1.
stop() {
    line=$(printf '%s\n' "$errors" | sed -n "/$1/{s/^error: //p;q;}")
    echo "podstage: pacman stopped: ${line:-it named no error}" >&2
    exit 1
}

# pacman's errors go through a variable, not a file: the disk may be full.
exec 3>&1
try=1
until errors=$(fetch "$@" 2>&1 >&3); do
    [ -z "$errors" ] || printf '%s\n' "$errors" >&2
    case $errors in
        *"Failure writing output"*) stop "Failure writing output" ;;
        *"failed retrieving file"* | *"failed to synchronize"*) ;;
        *) stop "^error: " ;;
    esac
    if [ "$try" -ge "$tries" ]; then
        echo "podstage: the packages did not arrive from archive.archlinux.org in $tries tries. The image is unchanged; check the network, or build again later." >&2
        exit 1
    fi
    try=$((try + 1))
    echo "arch-install: fetching again in $pause s (try $try of $tries)" >&2
    sleep "$pause"
done

pacman -Su --noconfirm --needed "$@"
rm -rf "${ARCH_INSTALL_CACHE:-/var/cache/pacman/pkg}"/*
