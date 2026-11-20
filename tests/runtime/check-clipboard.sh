#!/usr/bin/env bash
# morphClipboard runtime test (headless): no-backend degradation, fake
# backend write/read, empty/multiline/unicode text, failure reporting, and
# backend replacement. Runs with exceptions on and off.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/clipboard-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/clipboard_test.cpp"

"$CXX" -std=c++23 -O1 \
    -I "$R" \
    "$SRC" \
    -o "$WORK/clipboard-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/clipboard-test"

"$CXX" -std=c++23 -O1 -fno-exceptions \
    -I "$R" \
    "$SRC" \
    -o "$WORK/clipboard-test-noexc" \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/clipboard-test-noexc"

echo "✓ clipboard: OK"
