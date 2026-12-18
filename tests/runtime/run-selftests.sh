#!/usr/bin/env bash
# Runtime self-tests: rebuild each fixture from scratch and run its
# headless `--morph-self-test` (no display needed — assertions execute
# before GLFW init). Exit non-zero on any failure.
#
# Usage: ./tests/runtime/run-selftests.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MORPH="$ROOT/target/debug/morph"
if [ ! -x "$MORPH" ]; then
  echo "building morph CLI..."
  (cd "$ROOT" && cargo build -p morphc)
fi

pass=0
fail=0
for fixture in tests/runtime/app/component-test tests/runtime/app/native-interop tests/runtime/app/window-test tests/runtime/app/route-test tests/runtime/render/gradient-test tests/runtime/css/feature-test tests/runtime/reactivity/list-state-test; do
  name="$(basename "$fixture")"
  echo "=== $name ==="
  (cd "$ROOT/$fixture" && rm -f .morph/bin/release/"$name"* && "$MORPH" build --no-upx --self-test > /dev/null)
  bin="$(cd "$ROOT/$fixture" && find .morph/bin/release -maxdepth 1 -type f -executable | head -1)"
  out="$(cd "$ROOT/$fixture" && "$bin" --morph-self-test)"
  echo "$out"
  if echo "$out" | grep -q "0 failures"; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "SELF-TEST FAILED: $name"
  fi
done
echo "=== $pass passed, $fail failed ==="
[ "$fail" -eq 0 ]
