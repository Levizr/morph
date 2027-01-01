#!/usr/bin/env bash
# Memory regression gate: hello-size must not grow while idle.
#
# RSS is a poor leak metric for a GL app: Mesa/LLVM and the windowing stack
# contribute tens of MB of shared, file-backed pages that never grow. The
# app's own leak signal is RssAnon (anonymous heap + stacks), so this gate
# samples it after the first frames settle and asserts it stays flat.
#
# Usage: ./tests/runtime/check-memory.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MORPH="$ROOT/target/debug/morph"
FIXTURE="$ROOT/tests/runtime/size/hello-size"

if [ "$(uname -s)" != "Linux" ]; then
  echo "memory gate: skipped (needs /proc; this is $(uname -s))"
  exit 0
fi
if [ -z "${DISPLAY:-}" ]; then
  echo "memory gate: skipped (no DISPLAY; run under X11/Xvfb)"
  exit 0
fi

(cd "$ROOT" && cargo build -q -p morphc)
(cd "$FIXTURE" && rm -f .morph/bin/release/hello-size* && "$MORPH" build --release --no-upx > /dev/null)
BIN="$FIXTURE/.morph/bin/release/hello-size"

LOG="$(mktemp "${TMPDIR:-/tmp}/morph-memory.XXXXXX.log")"
"$BIN" > "$LOG" 2>&1 &
PID=$!
cleanup() {
  kill "$PID" 2>/dev/null || true
  wait "$PID" 2>/dev/null || true
  rm -f "$LOG"
}
trap cleanup EXIT

# Let window creation, shader compilation and the first retained frame settle.
sleep 8
if ! kill -0 "$PID" 2>/dev/null; then
  cat "$LOG"
  echo "memory gate: app exited during warmup" >&2
  exit 1
fi

anon1=$(awk '/^RssAnon:/ {print $2}' "/proc/$PID/status")
rss1=$(awk '/^VmRSS:/ {print $2}' "/proc/$PID/status")
sleep 5
if ! kill -0 "$PID" 2>/dev/null; then
  cat "$LOG"
  echo "memory gate: app exited while idle" >&2
  exit 1
fi
anon2=$(awk '/^RssAnon:/ {print $2}' "/proc/$PID/status")
rss2=$(awk '/^VmRSS:/ {print $2}' "/proc/$PID/status")
growth=$((anon2 - anon1))

echo "hello-size idle: RssAnon ${anon1}K -> ${anon2}K (growth ${growth}K)"
echo "                 VmRSS   ${rss1}K -> ${rss2}K (shared libs included)"
if [ "$growth" -gt 4096 ]; then
  echo "MEMORY GATE FAILED: anonymous memory grew by ${growth}K over 5s idle" >&2
  exit 1
fi
echo "memory gate OK"
