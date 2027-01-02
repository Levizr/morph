#!/usr/bin/env bash
# Agent bridge gate (Agent Inspection P1-P5): a debug-profile build of
# hello-size must serve the NDJSON loopback protocol (token auth,
# ping/status, structured errors, PNG screenshots) and announce itself
# via .morph/agent.json + a 0600 .morph/agent.token; component-test must
# answer semantic queries (get_tree/find/describe with generational
# handles + StaleElement) and diagnostics (diagnose/audit/status
# readiness); event-test must accept synthetic input
# (type/click/hover/scroll/drag/batch/wait_idle through real dispatch);
# the release binary must contain no agent strings (trace-free rule).
# Without DISPLAY, Xvfb provides the virtual display for headless CI.
#
# Usage: ./tests/runtime/check-agent-bridge.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MORPH="$ROOT/target/debug/morph"
FIXTURE="$ROOT/tests/runtime/size/hello-size"

XVFB_PID=""
if [ -z "${DISPLAY:-}" ]; then
  if command -v Xvfb >/dev/null; then
    # Headless CI path (P4): the apps need a display to reach their main
    # loops; Xvfb provides a virtual one (Mesa llvmpipe renders GL).
    Xvfb :99 -screen 0 1280x1024x24 >/dev/null 2>&1 &
    XVFB_PID=$!
    export DISPLAY=:99
    trap '[ -n "$XVFB_PID" ] && kill $XVFB_PID 2>/dev/null' EXIT
    sleep 2
    echo "agent bridge gate: using Xvfb on :99 (pid $XVFB_PID)"
  else
    echo "agent bridge gate: skipped (no DISPLAY and no Xvfb)"
    exit 0
  fi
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
  [ -n "$XVFB_PID" ] && kill "$XVFB_PID" 2>/dev/null || true
}
trap cleanup EXIT

python3 - "$FIXTURE" <<'PYEOF'
import base64, json, os, socket, stat, struct, sys, time, zlib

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

# --- screenshots (P4): element crop, region, highlight, stale handle ---
def decode_png(b64):
    data = base64.b64decode(b64)
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "bad PNG signature"
    pos = 8; idat = b""; w = h = None
    while pos < len(data):
        ln, typ = struct.unpack(">I4s", data[pos:pos+8]); pos += 8
        chunk = data[pos:pos+ln]; pos += ln + 4
        if typ == b"IHDR": w, h = struct.unpack(">II", chunk[:8])
        elif typ == b"IDAT": idat += chunk
    raw = zlib.decompress(idat)
    stride = 1 + w * 4
    assert len(raw) == h * stride, (len(raw), h * stride)
    return w, h, [raw[y*stride+1:(y+1)*stride] for y in range(h)]

r = rpc(f, {"token": token, "op": "find", "params": {"role": "text", "name": "hello"}})
assert r["ok"] and r["result"]["count"] >= 1, r
elem = [m for m in r["result"]["matches"] if m.get("name") == "hello world"][0]
eh, er = elem["handle"], elem["rect"]

r = rpc(f, {"token": token, "op": "highlight_bounds", "params": {"handle": eh}})
assert r["ok"] and r["result"]["rect"] == {"x": er["x"], "y": er["y"], "w": er["w"], "h": er["h"]}, r

r = rpc(f, {"token": token, "op": "screenshot_element", "params": {"handle": eh}})
assert r["ok"], r
w, h, rows = decode_png(r["result"]["png_base64"])
assert (w, h) == (er["w"], er["h"]), (w, h, er)
assert len(set(b"".join(rows))) > 8, "element capture looks blank"

r = rpc(f, {"token": token, "op": "screenshot_element",
            "params": {"handle": eh, "padding": 4, "highlight": True}})
assert r["ok"], r
w, h, rows = decode_png(r["result"]["png_base64"])
assert (w, h) == (er["w"] + 8, er["h"] + 8), (w, h, er)
assert bytes([255, 0, 255, 255]) in b"".join(rows), "highlight border missing"

r = rpc(f, {"token": token, "op": "screenshot_region",
            "params": {"x": 0, "y": 0, "w": 120, "h": 80}})
assert r["ok"], r
w, h, _rows = decode_png(r["result"]["png_base64"])
assert (w, h) == (120, 80), (w, h)

r = rpc(f, {"token": token, "op": "screenshot_element",
            "params": {"handle": {"index": eh["index"], "generation": eh["generation"] + 99}}})
assert r["error"]["code"] == "StaleElement", r

s.close()
print("agent bridge protocol checks OK")
PYEOF

# --- morph agent CLI (P6): drives the still-running hello-size app above --
echo "== morph agent CLI =="
(cd "$FIXTURE" && "$MORPH" agent start | grep -q "already running")
(cd "$FIXTURE" && "$MORPH" agent status | grep -q "idle:")
(cd "$FIXTURE" && "$MORPH" agent tree | grep -q "hello world")
(cd "$FIXTURE" && "$MORPH" agent find --role text | grep -q "hello world")
(cd "$FIXTURE" && "$MORPH" agent screenshot-region --x 0 --y 0 --w 120 --h 80 -o .morph/cli-shot.png >/dev/null \
  && python3 -c "import struct; d=open('.morph/cli-shot.png','rb').read(); assert d[:8]==b'\x89PNG\r\n\x1a\n'; w,h=struct.unpack('>II',d[16:24]); assert (w,h)==(120,80), (w,h)")
(cd "$FIXTURE" && "$MORPH" agent diagnose | grep -q "issue(s)")
(cd "$FIXTURE" && "$MORPH" agent wait-for --role text | grep -q "matched")
rc=0; (cd "$FIXTURE" && "$MORPH" agent wait-for --role button --timeout-ms 300 >/dev/null 2>&1) || rc=$?
[ "$rc" -eq 13 ] || { echo "wait-for timeout exit=$rc, want 13"; exit 1; }
(cd "$FIXTURE" && "$MORPH" agent key Enter | grep -q "key Enter")
(cd "$FIXTURE" && "$MORPH" agent resize --w 810 --h 610 | grep -q "810x610")
(cd "$FIXTURE" && "$MORPH" agent resize --w 800 --h 600 >/dev/null)
(cd "$FIXTURE" && "$MORPH" agent -s gate2 start | grep -q "listening")
(cd "$FIXTURE" && "$MORPH" agent -s gate2 status | grep -q "pid=")
(cd "$FIXTURE" && "$MORPH" agent -s gate2 stop | grep -q "stopped")
python3 - "$FIXTURE" "$MORPH" <<'PYEOF'
import json, subprocess, sys
fixture, morph = sys.argv[1], sys.argv[2]
p = subprocess.Popen([morph, "agent", "mcp"], cwd=fixture,
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def call(obj):
    p.stdin.write(json.dumps(obj) + "\n"); p.stdin.flush()
    return json.loads(p.stdout.readline())
meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "gate", "version": "0"},
        "io.modelcontextprotocol/clientCapabilities": {}}
r = call({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": meta}})
assert r["result"]["supportedVersions"] == ["2026-07-28"], r
r = call({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
          "params": {"name": "morph_find", "arguments": {"role": "text"}, "_meta": meta}})
assert r["result"]["isError"] is False and r["result"]["structuredContent"]["count"] >= 1, r
p.stdin.close(); p.wait(timeout=10)
print("agent MCP checks OK")
PYEOF
(cd "$FIXTURE" && "$MORPH" agent stop | grep -q "stopped")
echo "agent CLI checks OK"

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

r = rpc({"token": token, "op": "status"})
assert r["ok"] and r["result"]["listening"] is True, r
assert isinstance(r["result"]["idle"], bool) and isinstance(r["result"]["pending"], dict), r
assert r["result"]["windows"] == [0] and r["result"]["uptime_ms"] >= 0, r

r = rpc({"token": token, "op": "diagnose"})
assert r["ok"] and r["result"]["count"] == len(r["result"]["issues"]), r
for issue in r["result"]["issues"]:
    assert issue["code"] and issue["severity"] in ("warning", "error") and issue["message"], issue
    assert "handle" in issue, issue

r = rpc({"token": token, "op": "audit"})
assert r["ok"], r
cov = r["result"]["coverage"]
assert cov["interactive"] >= 4 and cov["labeledInteractive"] >= 4, cov
assert sum(r["result"]["summary"].values()) == r["result"]["count"], r
assert isinstance(r["result"]["ready"], bool), r

s.close()
print("agent semantic checks OK")
PYEOF
kill "$CPID" 2>/dev/null || true
sleep 1
kill -9 "$CPID" 2>/dev/null || true
wait "$CPID" 2>/dev/null || true
rm -f "$CLOG"

# --- synthetic input (P3) on event-test: type/click/hover/scroll/drag/batch -
EFIXTURE="$ROOT/tests/runtime/widgets/event-test"
(cd "$EFIXTURE" && rm -f .morph/bin/debug/* .morph/agent.json .morph/agent.token \
  && "$MORPH" build --no-upx > /dev/null)
EBIN="$(find "$EFIXTURE/.morph/bin/debug" -maxdepth 1 -type f -executable | head -1)"
ELOG="$(mktemp "${TMPDIR:-/tmp}/morph-agent-input.XXXXXX.log")"
(cd "$EFIXTURE" && exec "$EBIN" > "$ELOG" 2>&1) &
EPID=$!
python3 - "$EFIXTURE" <<'PYEOF'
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
assert disc, "event-test discovery files never appeared"
token = open(token_file).read().strip()
s = socket.create_connection(("127.0.0.1", disc["port"]), timeout=20)
f = s.makefile("rwb")
def rpc(obj):
    f.write((json.dumps(obj) + "\n").encode()); f.flush()
    resp = f.readline()
    assert resp, "no response"
    return json.loads(resp)
def op(name, params=None):
    o = {"token": token, "op": name}
    if params is not None: o["params"] = params
    return rpc(o)

r = op("find", {"role": "textbox"})
assert r["ok"] and r["result"]["count"] >= 1, r
box = r["result"]["matches"][0]["handle"]

r = op("type", {"handle": box, "text": "hello"})
assert r["ok"] and r["result"]["typed"] == 5, r
r = op("describe", {"handle": box})
assert r["result"]["value"] == "hello", r
r = op("find", {"text": "input value=hello"})
assert r["result"]["count"] >= 1, r

r = op("type", {"handle": box, "text": "!", "clear": True})
assert r["ok"], r
r = op("describe", {"handle": box})
assert r["result"]["value"] == "!", r

r = op("hover", {"handle": box})
assert r["ok"], r
r = op("describe", {"handle": box})
assert "hovered" in r["result"].get("states", []), r

# Clicking the input bubbles to the pad ancestor's onClick handler.
r = op("click", {"handle": box})
assert r["ok"], r
r = op("find", {"text": "click @"})
assert r["result"]["count"] >= 1, r

r = op("find", {"text": "wheel here"})
gens = [m for m in r["result"]["matches"] if m["role"] == "generic"]
pad2 = min(gens, key=lambda m: m["rect"]["w"] * m["rect"]["h"])
r = op("click", {"handle": pad2["handle"], "dblclick": True})
assert r["ok"], r
r = op("find", {"text": "dblclick off="})
assert r["result"]["count"] >= 1, r

# Scroll dispatch is accepted; handler visibility depends on the app's
# scroll feature (MORPH_FEATURE_SCROLL gates wheel routing), faithful
# to real wheel input in this build — see agent_semantic.cpp.
r = op("scroll", {"handle": pad2["handle"], "dy": -3})
assert r["ok"] and r["result"]["scrolled"]["dy"] == -3, r

r = op("drag", {"from": box, "to": pad2["handle"], "steps": 4})
assert r["ok"] and r["result"]["steps"] == 4, r

r = op("type", {"handle": pad2["handle"], "text": "nope"})
assert r["error"]["code"] == "NotEditable", r

r = op("wait_idle", {"timeout_ms": 2000})
assert r["ok"] and r["result"]["idle"] is True, r

r = op("batch", {"ops": [{"op": "wait_idle", "params": {}},
                          {"op": "describe", "params": {"handle": {"index": box["index"], "generation": box["generation"] + 99}}},
                          {"op": "wait_idle", "params": {}}]})
assert r["ok"] and r["result"]["completed"] == 1 and r["result"]["error"]["index"] == 1, r
assert r["result"]["error"]["code"] == "StaleElement", r

r = op("batch", {"ops": [{"op": "hover", "params": {"handle": box}},
                          {"op": "wait_idle", "params": {}}]})
assert r["result"]["completed"] == 2 and r["result"]["error"] is None, r

s.close()
print("agent input checks OK")
PYEOF
kill "$EPID" 2>/dev/null || true
sleep 1
kill -9 "$EPID" 2>/dev/null || true
wait "$EPID" 2>/dev/null || true
rm -f "$ELOG"

# --- release profile: trace-free -----------------------------------------
(cd "$FIXTURE" && rm -f .morph/bin/release/hello-size* && "$MORPH" build --release --no-upx > /dev/null)
if strings "$FIXTURE/.morph/bin/release/hello-size" | grep -qi 'morph-agent\|agent\.token\|agent_bridge'; then
  echo "AGENT BRIDGE GATE FAILED: agent strings present in the release binary" >&2
  exit 1
fi

echo "agent bridge gate OK"
