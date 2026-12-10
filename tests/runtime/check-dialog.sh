#!/usr/bin/env bash
# morphDialog runtime test (headless): shared filter parsing, no-backend
# fallback, and the platform backend installation path. Linux additionally
# exercises the zenity backend through a fake helper, so the test needs no
# display or user interaction. macOS and Windows only install the backend;
# their native panels require a live desktop session.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/dialog-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/dialog_test.cpp"

EXTRA_SOURCES=()
EXTRA_LIBS=()
case "$(uname -s)" in
    Darwin*)
        CXX="${CXX:-clang++}"
        EXTRA_SOURCES=("$R/core/dialog_macos.mm")
        EXTRA_LIBS=(-framework Cocoa)
        ;;
    MINGW* | MSYS* | CYGWIN*)
        CXX="${CXX:-g++}"
        EXTRA_LIBS=(-lcomdlg32 -luser32)
        ;;
    *)
        CXX="${CXX:-g++-14}"
        ;;
esac

"$CXX" -std=c++23 -O1 \
    -I "$R" \
    "$SRC" ${EXTRA_SOURCES[@]+"${EXTRA_SOURCES[@]}"} \
    -o "$WORK/dialog-test" \
    ${EXTRA_LIBS[@]+"${EXTRA_LIBS[@]}"} \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/dialog-test"

"$CXX" -std=c++23 -O1 -fno-exceptions \
    -I "$R" \
    "$SRC" ${EXTRA_SOURCES[@]+"${EXTRA_SOURCES[@]}"} \
    -o "$WORK/dialog-test-noexc" \
    ${EXTRA_LIBS[@]+"${EXTRA_LIBS[@]}"} \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/dialog-test-noexc"

echo "✓ dialog: OK"
