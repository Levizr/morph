#!/usr/bin/env bash
# JS global helpers test: isNaN/isFinite coercion, URI encode/decode,
# atob/btoa, structuredClone aliases/cycles, UUID shape, and microtasks.
# Expected values are pinned in runtime/cpp/core/tests/js_globals_test.cpp
# and were verified against node v24. Runs with exceptions on and off.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/js-globals-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/js_globals_test.cpp"

"$CXX" -std=c++23 -O1 \
    -I "$R" \
    -I "$R/vendor" \
    "$SRC" \
    -o "$WORK/js-globals-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/js-globals-test"

"$CXX" -std=c++23 -O1 -fno-exceptions \
    -I "$R" \
    -I "$R/vendor" \
    "$SRC" \
    -o "$WORK/js-globals-test-noexc" \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/js-globals-test-noexc"

echo "✓ js globals: OK"
