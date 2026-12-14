#!/usr/bin/env bash
# Timer scheduler test (headless): due timers fire earliest-deadline first
# with id tie-breaking, an earlier callback can cancel a later due timer,
# and a zero-delay interval keeps a real period instead of becoming a
# one-shot. Expected behavior matches JavaScript timer queues.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CXX="${CXX:-g++-14}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/task-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

R="$ROOT/runtime/cpp"
"$CXX" -std=c++23 -O1 \
    -I "$R" \
    -DMORPH_FEATURE_TASKS \
    "$R/core/tests/task_test.cpp" \
    "$R/reactivity/task.cpp" \
    -o "$WORK/task-test" \
    2>"$WORK/build.log" || {
    tail -n 20 "$WORK/build.log"
    echo "[task-test] BUILD FAILED"
    exit 1
}
"$WORK/task-test"
