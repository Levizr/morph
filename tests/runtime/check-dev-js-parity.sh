#!/usr/bin/env bash
# Dev/build JS parity: the hot-reloaded dev logic TU must compile and run the
# same JavaScript surface as a production build. The app below exercises Math,
# Number globals, String/Array/Object, JSON, Date, RegExp, Map/Set, URL,
# atob/btoa/structuredClone/crypto, storage, dialogs, clipboard,
# requestAnimationFrame, timers (including a self-cancelling interval), and
# JSX expressions.
#
# Both modes print the same marker lines; the script diffs them. Skips when
# no DISPLAY is available (headless CI) or when MORPH_TEST_DEV_JS=0.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MORPH="$ROOT/target/debug/morph"
WORK="$ROOT/tests/runtime/_dev-js-parity-tmp.$$"

cleanup() {
    if [ -n "${DEV_PID:-}" ]; then
        kill "$DEV_PID" 2>/dev/null || true
        wait "$DEV_PID" 2>/dev/null || true
    fi
    pkill -f "$WORK/.morph/cache" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT

if [ "${MORPH_TEST_DEV_JS:-1}" = "0" ] || [ -z "${DISPLAY:-}" ]; then
    echo "✓ dev-js-parity: skipped (no DISPLAY)"
    exit 0
fi

if [ ! -x "$MORPH" ]; then
    echo "building morph CLI..."
    (cd "$ROOT" && cargo build -p morphc)
fi

mkdir -p "$WORK/src"
cat >"$WORK/morph.config.json" <<'JSON'
{
  "name": "dev-js-parity",
  "entry": "src/App.mx",
  "window": { "width": 480, "height": 320, "title": "dev-js-parity" },
  "dependencies": {},
  "cpp_sources": []
}
JSON
cat >"$WORK/src/App.mx" <<'MX'
import { morphEffect, morphClipboard, morphDialog, morphStorage } from 'morph'

export const windowConfig = { title: "dev-js-parity", width: 480, height: 320 }

export default function App() {
  const checks = () => {
    console.log("MATH", Math.PI.toFixed(4), Math.abs(-5), Math.max(1, 9, 3), Math.min(...[4, 2, 8]), Math.trunc(1.9), Math.sign(-3), Math.log2(8), Math.atan2(1, 1).toFixed(3), Math.hypot(3, 4), Math.round(2.5), Math.floor(2.9), Math.ceil(2.1), Math.pow(2, 10), Math.sqrt(81))
    console.log("NUM", Number("42"), parseInt("42px"), parseFloat("3.14x"), Number.isNaN(0 / 0), Number.isFinite(Infinity), Number.isInteger(4))
    console.log("GLOBALS", isNaN("x"), isFinite("10"), encodeURIComponent("a b"), decodeURIComponent("a%20b"), btoa("hi"), atob("aGk="), structuredClone({ a: 1 }).a, crypto.randomUUID().length, typeof crypto)
    console.log("STR", " Hello ".trim().toUpperCase(), "a,b,c".split(",").length, "abc".padStart(5, "0"), "abcabc".replace("a", "x"), "abc".includes("b"), "abc".slice(1), "ab".repeat(3), "abc".indexOf("b"))
    const doubled = [1, 2, 3].map((x) => x * 2)
    console.log("ARR", doubled.join(","), [1, 2, 3, 4].filter((x) => x % 2 === 0).join(","), [1, 2, 3].reduce((a, b) => a + b, 0), [5, 6, 7].find((x) => x > 5), [1, 2, 3].some((x) => x > 2), [1, 2, 3].every((x) => x > 0), [...[1, 2], 3].join("-"))
    const obj = { a: 1, b: "two" }
    console.log("OBJ", Object.keys(obj).join(","), Object.values(obj).join(","), JSON.stringify(obj), JSON.parse("{\"x\":7}").x)
    const date = new Date("2020-05-06T07:08:09Z")
    console.log("DATE", date.getUTCFullYear(), date.toISOString().slice(0, 10))
    const rx = /ab+c/
    console.log("REGEX", rx.test("abbc"), "a1b2".replace("1", "#"))
    const map = new Map([["a", 1]])
    const set = new Set([1, 2, 2])
    console.log("COLL", map.get("a"), set.size)
    console.log("URL", new URL("https://example.com/path?q=1").searchParams.get("q"))
    console.debug("DEBUG-LINE")
    console.assert(true, "ASSERT-NOPE")
    console.assert(false, "ASSERT-FIRED")
    queueMicrotask(() => console.log("MICROTASK"))
    morphStorage.setItem("js-parity", "stored")
    console.log("STORAGE", morphStorage.getItem("js-parity"))
    console.log("DIALOG", morphDialog.isAvailable())
    console.log("CLIP-WRITE", morphClipboard.writeText("clip-parity"))
    console.log("CLIP-HTML", morphClipboard.hasHtml())
    setTimeout((who, n) => console.log("TIMER-ARGS", who, n), 100, "morph", 7)
    requestAnimationFrame((ts) => {
      console.log("RAF", ts >= 0)
      requestAnimationFrame(() => console.log("RAF-NESTED"))
    })
    const cancelled = requestAnimationFrame(() => console.log("RAF-CANCELLED-RAN"))
    cancelAnimationFrame(cancelled)
    let intervalTicks = 0
    const interval = setInterval(() => {
      intervalTicks++
      console.log("INTERVAL", intervalTicks)
      if (intervalTicks >= 2) {
        clearInterval(interval)
        console.log("INTERVAL-STOPPED")
      }
    }, 40)
    setTimeout(() => {
      console.log("CLIP-READ", morphClipboard.readText())
      console.log("PARITY-END")
    }, 500)
  }

  morphEffect(checks, [])

  return (
    <body>
      <text>{Math.max(2, 5)}</text>
      <text>{new Date("2021-01-02T00:00:00Z").getUTCFullYear()}</text>
      <text>{morphStorage.getItem("js-parity")}</text>
      <text>{morphClipboard.hasHtml() ? "html" : "text"}</text>
    </body>
  )
}
MX

cd "$WORK"
# Force the X11 backend on both sides: under native Wayland the dev host's
# clipboard init differs from a production build, which makes the CLIP-*
# markers incomparable. X11 behaves identically in both modes.
export MORPH_GLFW_X11=1
"$MORPH" build --release --no-upx >build.log 2>&1 || {
    tail -n 25 build.log
    echo "✗ dev-js-parity: build failed"
    exit 1
}
BIN="$(find .morph/bin/release -maxdepth 1 -type f -executable | head -1)"
timeout 6 stdbuf -oL -eL "$BIN" >build.out 2>&1 || true

DISPLAY="$DISPLAY" timeout 300 stdbuf -oL -eL "$MORPH" dev >dev.log 2>&1 &
DEV_PID=$!

for _ in $(seq 1 600); do
    if grep -q '^PARITY-END' dev.log 2>/dev/null; then
        break
    fi
    if ! kill -0 "$DEV_PID" 2>/dev/null; then
        break
    fi
    sleep 0.5
done

kill "$DEV_PID" 2>/dev/null || true
wait "$DEV_PID" 2>/dev/null || true
DEV_PID=""

if ! grep -q '^PARITY-END' dev.log; then
    tail -n 30 dev.log
    echo "✗ dev-js-parity: dev run never completed its checks"
    exit 1
fi

markers() {
    grep -E '^(MATH|NUM|GLOBALS|STR|ARR|OBJ|DATE|REGEX|COLL|URL|DEBUG-LINE|MICROTASK|STORAGE|DIALOG|CLIP-WRITE|CLIP-HTML|TIMER-ARGS|RAF|RAF-NESTED|INTERVAL-STOPPED|INTERVAL|CLIP-READ) ' "$1" \
        | sed -E 's/^CLIP-READ .*/CLIP-READ <text>/' | sort
}
markers build.out >build.markers
markers dev.log >dev.markers

if ! diff -u build.markers dev.markers; then
    echo "✗ dev-js-parity: dev and build produced different results"
    exit 1
fi
if grep -q '^RAF-CANCELLED-RAN' dev.log; then
    echo "✗ dev-js-parity: cancelAnimationFrame did not cancel in dev"
    exit 1
fi
if [ "$(grep -c '^INTERVAL-STOPPED' dev.log || true)" -ne 1 ]; then
    echo "✗ dev-js-parity: clearInterval did not stop the interval in dev"
    exit 1
fi
if ! grep -q 'Assertion failed: ASSERT-FIRED' dev.log; then
    echo "✗ dev-js-parity: console.assert did not reach stderr in dev"
    exit 1
fi

echo "✓ dev-js-parity: OK"
