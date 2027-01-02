#!/usr/bin/env bash
# RUSTC_WRAPPER of the gate on the build server (tools/gate.sh). The name
# makes the cc crate send its C compiles through it too. bash: sh drops
# variables with a hyphen (CARGO_BIN_EXE_podstage-play) from the environment.
#
# cargo hands CARGO_BUILD_JOBS and CARGO_BUILD_WARNINGS to the compiler and
# sccache hashes every CARGO_ variable: with them, a run with another job count
# misses everything, and so does one outside the gate, which alone denies
# warnings. cargo judges warnings by itself, the compiler never reads it.
unset CARGO_BUILD_JOBS CARGO_BUILD_WARNINGS
# Not cached, as a hit would be wrong without a word:
# clippy, whose lint arguments and clippy.toml are no part of the key, and a
# crate that embeds folders with include_dir!, whose key covers the files'
# contents but not their names.
case ${1##*/} in
    clippy-driver) exec "$@" ;;
esac
# Matched by the extern name: a renamed include_dir dependency would be cached.
case " $* " in
    *" include_dir="*) exec "$@" ;;
esac
exec sccache "$@"
