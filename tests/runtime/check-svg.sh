#!/usr/bin/env bash
# Phase-0 SVG runtime (headless): rasterization, viewBox fitting, fill rules,
# stroke expansion, currentColor, opacity, and SvgNode texture caching.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/svg-test.XXXXXX")"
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
    -DMORPH_FEATURE_RADIUS \
    -DMORPH_FEATURE_SVG \
    -DMORPH_FEATURE_SVG_PATH \
    -DMORPH_FEATURE_SVG_ARC \
    -DMORPH_FEATURE_SVG_STROKE \
    -DMORPH_FEATURE_SVG_USE \
    "$R/core/tests/svg_test.cpp" \
    "$R/core/node/node.cpp" \
    "$R/core/node/style.cpp" \
    "$R/core/node/animation.cpp" \
    "$R/core/node/layout.cpp" \
    "$R/core/node/events.cpp" \
    "$R/core/node/flatten.cpp" \
    "$R/core/node/paint_order.cpp" \
    -o "$WORK/svg-test" \
    2>"$WORK/build.log" || {
    tail -n 30 "$WORK/build.log"
    echo "[svg-test] BUILD FAILED"
    exit 1
}
"$WORK/svg-test"
