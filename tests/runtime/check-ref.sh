#!/usr/bin/env bash
# morphRef handle test: generational slot attach/release, stale-handle
# no-ops, scroll metrics/clamping, and ancestor-walking scrollIntoView
# against the real MorphNode layout (headless).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/ref-handle-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
"$CXX" -std=c++23 -O1 \
    -I "$R" \
    -I "$R/vendor" \
    -DMORPH_FEATURE_BORDER \
    -DMORPH_FEATURE_GRADIENT \
    -DMORPH_FEATURE_ANIMATION \
    -DMORPH_FEATURE_TRANSFORM \
    -DMORPH_FEATURE_POSITION \
    -DMORPH_FEATURE_OPACITY \
    -DMORPH_FEATURE_FLEX \
    -DMORPH_FEATURE_SCROLL \
    -DMORPH_FEATURE_CURSOR \
    -DMORPH_FEATURE_ZINDEX \
    -DMORPH_FEATURE_MIN_MAX \
    -DMORPH_FEATURE_REF \
    -DMORPH_FEATURE_INPUT \
    -DMORPH_FEATURE_TEXTAREA \
    -DMORPH_FEATURE_RADIUS \
    "$R/core/tests/ref_handle_test.cpp" \
    "$R/core/node/node.cpp" \
    "$R/core/node/style.cpp" \
    "$R/core/node/animation.cpp" \
    "$R/core/node/layout.cpp" \
    "$R/core/node/events.cpp" \
    "$R/core/node/flatten.cpp" \
    "$R/core/node/paint_order.cpp" \
    -o "$WORK/ref-handle-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    echo "[ref-handle-test] BUILD FAILED"
    exit 1
}
"$WORK/ref-handle-test"
