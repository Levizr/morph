#!/usr/bin/env bash
# Live X11 clipboard backend test. Runs the owner on a separate X connection
# and reads through the backend's conversion path. Skips when no DISPLAY is
# available (headless CI) or when MORPH_TEST_X11=0.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/clipboard-x11-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

if [ "${MORPH_TEST_X11:-1}" = "0" ] || [ -z "${DISPLAY:-}" ]; then
    echo "✓ clipboard-x11: skipped (no DISPLAY)"
    exit 0
fi

CXX="${CXX:-g++-14}"
R="$ROOT/runtime/cpp"

"$CXX" -std=c++23 -O1 -pthread \
    -I "$R" \
    "$R/core/tests/clipboard_x11_test.cpp" \
    -o "$WORK/clipboard-x11-test" \
    -lX11 \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/clipboard-x11-test"

echo "✓ clipboard-x11: OK"
