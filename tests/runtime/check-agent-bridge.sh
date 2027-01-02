#!/usr/bin/env bash
# Agent bridge gate (Agent Inspection P1): a debug-profile build of
# hello-size must serve the NDJSON loopback protocol (token auth,
# ping/status, structured errors) and announce itself via
# .morph/agent.json + a 0600 .morph/agent.token; the release binary must
# contain no agent strings at all (trace-free rule).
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
(cd "$FIXTURE" && "$BIN" > "$LOG" 2>&1) &
PID=$!
cleanup() {
  kill "$PID" 2>/dev/null || true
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
assert r["error"]["code"] == "NotImplemented", r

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

# --- release profile: trace-free -----------------------------------------
(cd "$FIXTURE" && rm -f .morph/bin/release/hello-size* && "$MORPH" build --release --no-upx > /dev/null)
if strings "$FIXTURE/.morph/bin/release/hello-size" | grep -qi 'morph-agent\|agent\.token\|agent_bridge'; then
  echo "AGENT BRIDGE GATE FAILED: agent strings present in the release binary" >&2
  exit 1
fi

echo "agent bridge gate OK"
