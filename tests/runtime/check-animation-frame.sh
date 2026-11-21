#!/usr/bin/env bash
# requestAnimationFrame runtime test (headless): one-shot frame callbacks,
# shared timestamps, next-frame scheduling, and cancellation. Runs with
# exceptions on and off.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/animation-frame-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/animation_frame_test.cpp"

"$CXX" -std=c++23 -O1 -DMORPH_FEATURE_ANIMATION_FRAME \
    -I "$R" \
    "$SRC" "$R/core/animation_frame.cpp" \
    -o "$WORK/animation-frame-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/animation-frame-test"

"$CXX" -std=c++23 -O1 -fno-exceptions -DMORPH_FEATURE_ANIMATION_FRAME \
    -I "$R" \
    "$SRC" "$R/core/animation_frame.cpp" \
    -o "$WORK/animation-frame-test-noexc" \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/animation-frame-test-noexc"

echo "✓ animation-frame: OK"
