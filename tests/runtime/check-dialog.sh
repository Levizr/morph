#!/usr/bin/env bash
# morphDialog runtime test (headless): no-backend fallback, native backend
# installation, argument forwarding, cancel behavior, and confirm/message
# results. Runs with exceptions on and off.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/dialog-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/dialog_test.cpp"

"$CXX" -std=c++23 -O1 \
    -I "$R" \
    "$SRC" \
    -o "$WORK/dialog-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/dialog-test"

"$CXX" -std=c++23 -O1 -fno-exceptions \
    -I "$R" \
    "$SRC" \
    -o "$WORK/dialog-test-noexc" \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/dialog-test-noexc"

echo "✓ dialog: OK"
