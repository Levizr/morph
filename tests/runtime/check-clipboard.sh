#!/usr/bin/env bash
# morphClipboard runtime test (headless): no-backend degradation, fake
# backend text/HTML write/read, shared HTML-to-text conversion, and platform
# installation. Windows also checks the CF_HTML payload helpers. Runs with
# exceptions on and off.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/clipboard-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
SRC="$R/core/tests/clipboard_test.cpp"

EXTRA_SOURCES=()
EXTRA_LIBS=()
case "$(uname -s)" in
    Darwin*)
        CXX="${CXX:-clang++}"
        EXTRA_SOURCES=("$R/core/clipboard_macos.mm")
        EXTRA_LIBS=(-framework Cocoa)
        ;;
    MINGW* | MSYS* | CYGWIN*)
        CXX="${CXX:-g++}"
        EXTRA_LIBS=(-luser32)
        ;;
    *)
        CXX="${CXX:-g++-14}"
        EXTRA_LIBS=(-lX11 -lwayland-client)
        ;;
esac

"$CXX" -std=c++23 -O1 \
    -I "$R" \
    "$SRC" ${EXTRA_SOURCES[@]+"${EXTRA_SOURCES[@]}"} \
    -o "$WORK/clipboard-test" \
    ${EXTRA_LIBS[@]+"${EXTRA_LIBS[@]}"} \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    exit 1
}
"$WORK/clipboard-test"

"$CXX" -std=c++23 -O1 -fno-exceptions \
    -I "$R" \
    "$SRC" ${EXTRA_SOURCES[@]+"${EXTRA_SOURCES[@]}"} \
    -o "$WORK/clipboard-test-noexc" \
    ${EXTRA_LIBS[@]+"${EXTRA_LIBS[@]}"} \
    2>"$WORK/build-noexc.log" || {
    tail -n 20 "$WORK/build-noexc.log"
    exit 1
}
"$WORK/clipboard-test-noexc"

echo "✓ clipboard: OK"
