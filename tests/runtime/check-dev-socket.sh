#!/usr/bin/env bash
# Dev IPC framing test: a single recv() can carry several NUL-terminated
# frames. readMessage() must drain buffered frames even when the socket has
# no new data, or a coalesced build-status + IR burst stalls dev mode before
# the window is created.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/dev-socket-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
"$CXX" -std=c++23 -O1 \
    -I "$R/dev" \
    "$R/dev/tests/dev_socket_test.cpp" \
    "$R/dev/dev_socket.cpp" \
    -o "$WORK/dev-socket-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    echo "[dev-socket-test] BUILD FAILED"
    exit 1
}
"$WORK/dev-socket-test"
