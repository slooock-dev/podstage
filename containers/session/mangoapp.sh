#!/bin/sh
# Installed as `mangoapp`, the name ferriscope starts for Steam's performance
# overlay. The image has no overlay: with frame metrics on, this reads the frame
# times meant for it and writes app/perf.json (podstage perf-probe). ferriscope
# kills it with the session. The path of the binary is the entrypoint's.
[ "${PS_PERF_METRICS:-}" = enabled ] || exit 0
exec "${PS_EXEC_BIN:-/run/podstage-bin/podstage}" perf-probe
