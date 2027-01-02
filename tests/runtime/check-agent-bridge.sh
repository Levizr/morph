#!/usr/bin/env bash
# Agent bridge gate (Agent Inspection P1+P2): a debug-profile build of
# hello-size must serve the NDJSON loopback protocol (token auth,
# ping/status, structured errors) and announce itself via
# .morph/agent.json + a 0600 .morph/agent.token; component-test must
# answer semantic queries (get_tree/find/describe with generational
# handles + StaleElement); the release binary must contain no agent
# strings at all (trace-free rule).
#
# Usage: ./tests/runtime/check-agent-bridge.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MORPH="$ROOT/target/debug/morph"
FIXTURE="$ROOT/tests/runtime/size/hello-size"

if [ -z "${DISPLAY:-}" ]; then
  echo "agent bridge gate: skipped (no DISPLAY; the app needs a window to reach its main loop)"
  exit 0
fi
command -v python3 >/dev/null || { echo "agent bridge gate: skipped (needs python3)"; exit 0; }

(cd "$ROOT" && cargo build -q -p morphc)

# --- debug profile: bridge present and serving ---------------------------
(cd "$FIXTURE" && rm -f .morph/bin/debug/hello-size* .morph/agent.json .morph/agent.token \
  && "$MORPH" build --no-upx > /dev/null)
BIN="$FIXTURE/.morph/bin/debug/hello-size"

LOG="$(mktemp "${TMPDIR:-/tmp}/morph-agent.XXXXXX.log")"
(cd "$FIXTURE" && exec "$BIN" > "$LOG" 2>&1) &
PID=$!
cleanup() {
  kill "$PID" 2>/dev/null || true
  sleep 1
  kill -9 "$PID" 2>/dev/null || true
  wait "$PID" 2>/dev/null || true
  rm -f "$LOG"
}
trap cleanup EXIT

python3 - "$FIXTURE" <<'PYEOF'
import json, os, socket, stat, sys, time

fixture = sys.argv[1]
agent_json = os.path.join(fixture, ".morph/agent.json")
token_file = os.path.join(fixture, ".morph/agent.token")

disc = None
deadline = time.time() + 30
while time.time() < deadline:
    if os.path.exists(agent_json) and os.path.exists(token_file):
        try:
            disc = json.load(open(agent_json))
            break
        except Exception:
            pass
    time.sleep(0.2)
assert disc, "discovery files .morph/agent.json/.morph/agent.token never appeared"

mode = stat.S_IMODE(os.stat(token_file).st_mode)
assert mode == 0o600, f"token file mode {oct(mode)} != 0o600"
token = open(token_file).read().strip()
assert len(token) == 64, f"token length {len(token)} != 64"

def rpc(f, obj):
    line = obj if isinstance(obj, str) else json.dumps(obj)
    f.write((line + "\n").encode())
    f.flush()
    resp = f.readline()
    assert resp, "no response (connection closed)"
    return json.loads(resp)

s = socket.create_connection(("127.0.0.1", disc["port"]), timeout=15)
f = s.makefile("rwb")

r = rpc(f, {"token": "wrong", "op": "ping", "id": 1})
assert r["ok"] is False and r["error"]["code"] == "Unauthorized" and r["id"] == 1, r

r = rpc(f, {"token": token, "op": "ping", "id": 7})
assert r["ok"] and r["result"]["pong"] is True and r["result"]["protocol"] == 1 and r["id"] == 7, r

r = rpc(f, {"token": token, "op": "status", "id": "abc"})
assert r["ok"] and r["result"]["port"] == disc["port"] and r["result"]["pid"] == disc["pid"], r

r = rpc(f, {"token": token, "op": "get_tree"})
assert r["ok"] and r["result"]["windows"] and r["result"]["windows"][0]["root"], r

r = rpc(f, {"token": token, "op": "bogus_op"})
assert r["error"]["code"] == "UnknownOp", r

r = rpc(f, "this is not json")
assert r["error"]["code"] == "BadRequest", r

# Nested params must not shadow top-level token/op (depth-aware scanner).
r = rpc(f, {"token": token, "op": "ping", "params": {"op": "click", "token": "x"}})
assert r["ok"] and r["result"]["pong"] is True, r

s.close()
print("agent bridge protocol checks OK")
PYEOF

# --- semantic ops (P2) on component-test: buttons, handles, staleness -----
CFIXTURE="$ROOT/tests/runtime/app/component-test"
(cd "$CFIXTURE" && rm -f .morph/bin/debug/* .morph/agent.json .morph/agent.token \
  && "$MORPH" build --no-upx > /dev/null)
CBIN="$(find "$CFIXTURE/.morph/bin/debug" -maxdepth 1 -type f -executable | head -1)"
CLOG="$(mktemp "${TMPDIR:-/tmp}/morph-agent-sem.XXXXXX.log")"
(cd "$CFIXTURE" && exec "$CBIN" > "$CLOG" 2>&1) &
CPID=$!
python3 - "$CFIXTURE" <<'PYEOF'
import json, os, socket, sys, time
fixture = sys.argv[1]
agent_json = os.path.join(fixture, ".morph/agent.json")
token_file = os.path.join(fixture, ".morph/agent.token")
disc = None
deadline = time.time() + 30
while time.time() < deadline:
    if os.path.exists(agent_json) and os.path.exists(token_file):
        try:
            disc = json.load(open(agent_json)); break
        except Exception:
            pass
    time.sleep(0.2)
assert disc, "component-test discovery files never appeared"
token = open(token_file).read().strip()
s = socket.create_connection(("127.0.0.1", disc["port"]), timeout=15)
f = s.makefile("rwb")
def rpc(obj):
    f.write((json.dumps(obj) + "\n").encode()); f.flush()
    resp = f.readline()
    assert resp, "no response"
    return json.loads(resp)

r = rpc({"token": token, "op": "find", "params": {"role": "button"}})
assert r["ok"] and r["result"]["count"] >= 4, r
first = r["result"]["matches"][0]
assert first["role"] == "button" and first["rect"]["w"] > 0, first

r = rpc({"token": token, "op": "find", "params": {"name": "cheer"}})
assert r["ok"] and r["result"]["count"] >= 1, r
# Ancestors match on aggregate text too; the button itself must be there.
btns = [m for m in r["result"]["matches"]
        if m["role"] == "button" and "cheer" in m.get("name", "").lower()]
assert btns, r

h = btns[0]["handle"]
r = rpc({"token": token, "op": "describe", "params": {"handle": h}})
assert r["ok"] and r["result"]["role"] == "button", r

r = rpc({"token": token, "op": "describe",
         "params": {"handle": {"index": h["index"], "generation": h["generation"] + 99}}})
assert r["error"]["code"] == "StaleElement", r

r = rpc({"token": token, "op": "describe", "params": {}})
assert r["error"]["code"] == "BadRequest", r

s.close()
print("agent semantic checks OK")
PYEOF
kill "$CPID" 2>/dev/null || true
sleep 1
kill -9 "$CPID" 2>/dev/null || true
wait "$CPID" 2>/dev/null || true
rm -f "$CLOG"

# --- release profile: trace-free -----------------------------------------
(cd "$FIXTURE" && rm -f .morph/bin/release/hello-size* && "$MORPH" build --release --no-upx > /dev/null)
if strings "$FIXTURE/.morph/bin/release/hello-size" | grep -qi 'morph-agent\|agent\.token\|agent_bridge'; then
  echo "AGENT BRIDGE GATE FAILED: agent strings present in the release binary" >&2
  exit 1
fi

echo "agent bridge gate OK"
