#!/usr/bin/env bash
# morphStorage runtime test: empty/missing files, roundtrips, insertion
# order, string coercion, process-restart reload, corrupt-file recovery,
# the 1 MiB cap, save-failure rollback, and binary-safe values.
# Runs with exceptions on and off: shipped apps default to -fno-exceptions.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/storage-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/storage_test.cpp"

"$CXX" -std=c++23 -O1 \
    -I "$R" \
    -I "$R/vendor" \
    "$SRC" \
    -o "$WORK/storage-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/storage-test"

"$CXX" -std=c++23 -O1 -fno-exceptions \
    -I "$R" \
    -I "$R/vendor" \
    "$SRC" \
    -o "$WORK/storage-test-noexc" \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/storage-test-noexc"

echo "✓ storage: OK"
