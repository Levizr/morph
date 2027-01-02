# Agent Inspection — Making Morph Apps First-Class for AI Agents

**Status:** future (design + foundations) · **Priority:** high ·
**Depends on:** `morph dev` dev runtime (shipped), [Test Runner](test-runner.md),
[Time-Travel Debugger](time-travel.md), [Accessibility](../platform/accessibility.md)
(accessibility-engine half)

> **Note:** This is a future plan, not a commitment. The APIs shown here are
> proposals — they can differ when actually implemented.

## TL;DR

- **Agent bridge: dev-only for now.** It ships in debug/dev builds only:
  `morph build` (debug app) and `morph dev` (devrt). Release binaries
  (`morph build --release`, `morph build --release --static`) contain **no
  agent code at all** — no listener, no socket, no tree serialization.
- **The future:** once the security model is verified, the same bridge will
  ship in release apps, so an end user's own AI agent can operate their own
  app directly — semantically, not by clicking coordinates.
- **Accessibility is separate and config-selected** (see
  [Accessibility engines](#accessibility-engines-config-selected)): an app
  picks its screen-reader engine in `morph.config.json`, today
  `"accesskit"`, tomorrow Morph's own `"morph"` accessibility engine.
  Unlike the agent bridge, accessibility is an end-user feature and ships
  in release builds when the app configures it.
- The core runtime exposes a small, transport-agnostic **inspection
  protocol**. MCP, CLIs, and test runners are thin external adapters on top.
  Nothing LLM-specific lives inside Morph.

## Build profiles: where agent features live

| Command | Output | Agent features |
|---|---|---|
| `morph dev` | `morph_devrt` (`.morph/bin/debug/`) | ✅ always (hot reload + agent) |
| `morph build` | debug app (`.morph/bin/debug/<app>`) | ✅ always |
| `morph build --release` | dynamic release (`.morph/bin/release/<app>`) | ❌ none — no TU, no socket, no strings |
| `morph build --release --static` | static release (single `.exe` on Windows) | ❌ none |

There is **no `agent` key in `morph.config.json`** — deliberately. Whether an
app is inspectable is a property of *how it was built*, exactly like the
existing `--self-test` body (compiled into debug-style builds, a stub in
shipped binaries). A per-app config flag would be one stray edit away from
shipping a socket listener to end users; a build profile cannot be enabled
by accident at runtime.

## Why this exists (the useful part)

Today a coding agent working on a Morph app is effectively blind:

- It can read source, but not *see* the running UI — layout bugs, clipped
  text, wrong states are invisible until a human screenshots and pastes.
- The only workaround is coordinate clicking from screenshots: fragile,
  DPI-dependent, and useless for assertions ("did the button disable?").
- Automated UI tests need the same abilities (find element, click, assert
  state) — and shouldn't need an LLM stack to get them.

Agent inspection fixes all three with one surface:

1. **Semantic tree** — the running UI as data: role, label, value, rect,
   states (hovered/focused/pressed/disabled/checked/clipped/occluded).
2. **Element-targeted input** — click/hover/type/scroll/drag *by element
   handle*, through the real hit-test + event dispatch path, so behavior
   (focus, capture, `:hover` styles) matches a human exactly.
3. **Cropped capture** — `screenshot_element` / `screenshot_region` return
   just the element, on every graphics backend (Morph OpenGL or sokol).
4. **Diagnostics** — overlapping nodes, clipped text, zero-size containers,
   duplicate ids, missing labels — from the same tree.

An agent fixing a layout bug can now loop: `find` → `screenshot` → `click` →
`wait_idle` → `screenshot` → `diagnose`, with zero human in between. A
non-AI CI test drives the identical API through the CLI.

This also helps the humans debugging Morph itself: verifying renderer
changes (forge damage, sokol backends, `<viewport>`) becomes "screenshot
this element and compare" instead of scraping whole X11 windows.

## The design split (why it's built this way)

```
LLM coding agent ──MCP tools──▶ morph-agent-mcp (external binary, stdio)
                                    │ reads .morph/agent.json + token
Scripts / CI ───────CLI─────────▶ morph agent …  (subcommand of morph)
                                    │ NDJSON, 127.0.0.1 only, per-launch token
App (debug/devrt) ◀─────────────────┘   agent_bridge TU — commands queue to the UI thread
```

- **Internal protocol first, MCP second.** The in-app protocol is plain
  JSON request/response (`get_tree`, `click`, `screenshot_element`, …).
  The MCP 2026 adapter is a separate binary that translates tool calls —
  keeping MCP churn (stateless core, `server/discover`, JSON Schema
  2020-12, `resultType: "input_required"`) out of the renderer entirely.
- **Zero overhead when off.** Release builds exclude the bridge TU at
  compile time (same discipline as the trace-free OpenGL/sokol gating):
  verified with `strings`/`nm` — no socket symbols, no listener, no cost.
- **Generational handles.** Elements are addressed as `{index, generation}`
  (the same slot-table pattern `morphRef` uses), never raw pointers.
  After a hot reload or re-render, stale handles fail with a structured
  `StaleElement` error that tells the agent to re-`find` — self-correcting
  instead of a crash or a wrong-element click.
- **Low-token by design.** `get_tree` supports `max_depth` and
  role/label/state filters; decorative wrapper nodes are pruned. Agents
  query subtrees instead of ingesting whole windows.

## Accessibility engines (config-selected)

Screen-reader support is *not* part of the dev-only agent bridge — it is an
end-user feature an app selects in config, parallel to `graphics.fallback`:

```jsonc
{ "accessibility": { "engine": "accesskit" } }
```

| `engine` | Meaning |
|---|---|
| unset / `"none"` | No accessibility engine compiled in (default; zero cost) |
| `"accesskit"` | [AccessKit](https://accesskit.dev/) bindings — Windows UIA, macOS AX, Linux AT-SPI |
| `"morph"` | **Reserved:** Morph's own accessibility engine (`morph-accessibility`) — same config name today, own implementation tomorrow |

Why an engine knob instead of hard-wiring AccessKit:

- **No app changes when the engine changes.** Swapping AccessKit for
  Morph's own engine later is a config edit, not a rewrite — the semantic
  mapping (role/label/state/rect) is shared either way.
- **AccessKit is the fast path now.** It already speaks all three desktop
  platform APIs; Morph gets real screen readers without writing three
  platform bridges. The in-house engine can then be built for control
  (binary size, behavior) rather than urgency.
- **Zero cost when unset.** Like the graphics chain, selecting no engine
  compiles no accessibility code into the binary at all.

`"morph"` is accepted by config parsing today but resolves to *no engine*
(with a build warning) until the in-house engine lands — the name is
reserved so apps can adopt it by changing one string.

## What an agent's session looks like

```jsonc
// → morph_agent_find { "role": "button", "label": "Save" }
{ "matches": [ { "handle": {"index": 12, "generation": 2}, "role": "button",
                 "label": "Save", "rect": {"x": 420, "y": 64, "w": 88, "h": 32} } ] }

// → morph_agent_screenshot { "handle": {"index": 12, "generation": 2} }
// (MCP: inline PNG image block, cropped to the element + optional outline)

// → morph_agent_click { "handle": {"index": 12, "generation": 2} }
{ "ok": true, "status": "idle" }
```

The same operations from a terminal/CI (one JSON object per command):

```bash
morph agent start                          # debug-build if stale, launch, wait ready
morph agent tree --max-depth 3 --role button
morph agent click 12:2
morph agent type 7:1 "hello@example.com" --clear
morph agent drag 3:1 9:2 --steps 12
morph agent screenshot 12:2 -o save.png --highlight
morph agent batch ops.json                 # chained ops; stops at first failure
morph agent diagnose
morph agent stop
```

On startup a debug/dev binary announces itself (`[morph-agent] listening
127.0.0.1:<port>`) and writes `.morph/agent.json` + a per-launch token file
(0600). The CLI/MCP layer reads the token; **the model never sees it**, so
text rendered inside the app cannot exfiltrate it via prompt injection.

## App-as-tools (later phase, same bridge)

Apps may declare typed semantic actions once (e.g. `saveDraft`,
`deleteProject`); in debug builds they appear as tools alongside the
built-ins, annotated with MCP safety hints (`readOnlyHint`,
`idempotentHint`, `destructiveHint`). Sensitive actions are governed by a
per-action policy (`allow` / `confirm` / `human-only`): a gated action
returns `input_required` first, and only proceeds with an explicit approval
token. This is also the shape end-user agents will eventually use.

## Security: dev-only now, release later — on purpose

Shipping an inspection/input bridge inside release apps is pointing a
loaded API at the user's machine. We will not do it until verified:

**Why not now**

- A listener in a shipped app is a local attack surface: any local process
  (or malicious page reaching loopback) could read the screen tree, take
  screenshots, or drive clicks — vastly more powerful than the app itself.
- App *content* is untrusted input to an agent (prompt injection): a
  poisoned document/chat/email rendered in the app must never be able to
  steer the user's agent into destructive actions.
- Destructive app actions need a consent UX owned by the app/user, not
  just a flag in a config file.

**What exists in dev builds**

- Loopback only (`127.0.0.1`), ephemeral port, per-launch random token.
- Commands execute on the UI thread through the normal dispatch path;
  no direct state/memory access from the socket thread.
- Inputs validated, outputs size-capped; native OS dialogs
  (`morphDialog`) report "blocked in agent mode" instead of deadlocking
  a headless session.
- Release binaries: bridge not compiled in at all (verifiable in the binary).

**Release-app criteria (all required before end-user agents)**

1. Threat model + review of token/consent design; independent check of the
   disabled-in-release guarantee on every platform build.
2. In-app consent: the *user* enables agent access per app (visible,
   revocable), with per-action scopes declared by the developer
   (read-only by default; destructive = confirm/human-only).
3. Sensitive-value redaction in the tree/screenshots (password fields,
   tokens) and an audit log of agent actions.
4. Rate limiting + output sanitization (prompt-injection hygiene).

When those hold, `--release` binaries gain the same bridge — off until the
user turns it on — and end-user AI agents operate apps semantically, with
the user's consent, instead of through fragile screen scraping.

## Roadmap (phased, each phase independently useful)

| Phase | Contents |
|---|---|
| P0 | This doc; build-profile gating (`morph build` debug+agent, `--release` clean) |
| P1 | Loopback transport + token, discovery file, protocol skeleton — **landed** (`runtime/cpp/agent/agent_bridge.cpp`, `ping`/`status`, structured errors; `tests/runtime/check-agent-bridge.sh`) |
| P2 | Semantic tree, generational handles, `find` queries, state exposure — **landed** (`runtime/cpp/agent/agent_semantic.cpp`; `get_tree`/`find`/`describe`, `{index, generation}` handles, `StaleElement`) |
| P3 | Synthetic input (click/hover/type/scroll/drag), `batch`, `wait_idle`, dialog stub — **landed** (`MorphWindow::inject*` = the GLFW callbacks' real dispatch path; dialogs blocked during synthetic dispatch) |
| P4 | Cropped screenshot (Morph OpenGL + sokol GLCORE; native sokol pending a readback API), `highlight_bounds`; headless CI via Xvfb — **landed** |
| P5 | `diagnose` + `audit` checks, readiness/`status` signal — **landed** |
| P6 | `morph agent` CLI + `morph inspect` preview; `AGENTS.md` / `llms.txt` dev docs; parser-error sweep — **landed** |
| P7 | App-declared actions + safety hints/policies; MCP 2026 adapter |
| P8 | Accessibility engines: `accesskit` binding, then Morph's own `morph` engine |

Backend-neutral capture is a requirement, not a stretch goal: the existing
screenshot hook is GL-readback based and skips sokol native backends, so the
capture phase generalizes it (sub-rect readback, alignment 1, vertical
flip; RGBA everywhere, `GL_BGRA` only where it matches the framebuffer).

## FAQ

**Why not put MCP directly in the runtime?**
MCP evolves independently (the 2026 core is stateless, schema-driven,
handle-based). Embedding it would bloat every binary and churn the
renderer. The internal protocol is stable; the adapter translates.

**Why not just screenshots + coordinate clicks?**
Coordinates break on resize/DPI/scroll and can't assert state. Handles +
real dispatch are deterministic and self-describing.

**Why no per-app config opt-in for the agent bridge?**
Safety by construction: inspectability follows the build profile. A config
key is one edit away from shipping a listener to end users; `morph build
--release` *cannot* include the bridge.

**Then why is accessibility config-selected?**
Different risk class: screen-reader support is a passive, user-facing
feature the app developer deliberately ships (like choosing a graphics
backend). It exposes no input/control surface beyond platform-standard
accessibility actions, and the engine knob lets apps move from AccessKit
to Morph's own engine without code changes.

**Does the agent bridge slow down debug apps?**
The listener is idle until queried; snapshots walk the tree on demand.
Release apps pay exactly zero (code absent).

**Can plain test suites use it without an LLM?**
Yes — `morph agent …` CLI + the same NDJSON protocol. That's a design
requirement, not a side effect.

**Windows/macOS?**
Loopback TCP + ephemeral port + token file: portable across all three
desktop OSes without Unix sockets or named pipes. AccessKit likewise
covers Windows/macOS/Linux.

**Headless CI?**
v1: hidden window under Xvfb (Mesa llvmpipe). Display-less EGL/OSMesa is
a later optimization; the windowless C++ unit tests already cover
layout-level checks without any display.

**Will end-user agents replace the UI someday?**
No — the semantic tree mirrors the UI; `role`/`label` derivation and
app-declared actions make agents *operate* the real app, which is more
reliable (and auditable) than agents inventing their own interface.

## Current state

Foundations exist: the `morph dev` loopback socket, the human inspector's
tree walk, the `MORPH_SCREENSHOT` readback hook, `morphRef`'s generational
slot table, and the `graphics.fallback`-style config pattern the
accessibility engine mirrors.

**P0 has landed:** build-profile gating is implemented — `morph build`
defaults to the debug profile (`.morph/bin/debug/`, defines
`MORPH_FEATURE_AGENT`) and `--release` builds the clean shipping binary
(`.morph/bin/release/`, no agent define); `morph dev`'s devrt always
carries `MORPH_FEATURE_AGENT`. The accessibility half of P0 also landed:
`accessibility.engine` in `morph.config.json` (`accesskit` defined in any
profile, `morph` reserved with a build warning, unset = nothing).

**P1 has landed:** the bridge TU (`runtime/cpp/agent/agent_bridge.cpp`,
compiled only under `MORPH_FEATURE_AGENT`) serves NDJSON over loopback TCP
on an ephemeral port. Startup writes `.morph/agent.json`
(`{port, pid, protocol}`) and `.morph/agent.token` (0600 on POSIX) next to
the project; requests carry `{token, op, id}` and every authenticated
request is queued to the UI thread (`WindowManager::pump` polls it; in
devrt the dev main loop does) and answered there. The skeleton serves
`ping`/`status`; roadmap ops answer `NotImplemented`, unknown ops
`UnknownOp`, bad tokens `Unauthorized`, malformed lines `BadRequest`.
Verified trace-free: a release binary contains no agent strings and is
byte-size identical to a pre-bridge build.

**P2 has landed:** `agent_semantic.cpp` walks the live tree on the UI
thread for `get_tree` (role/name/text/value/rect/states per node,
`max_depth`, decorative-wrapper pruning, size caps), `find`
(role/name/text/state/window filters), and `describe`. Elements carry
generational handles `{index, generation}` from a slot table; root
replacement (hot reload/navigation) bumps every generation, and stale
handles fail with `StaleElement`. Widget facts (role/name/value —
passwords redacted — disabled) come from a single `MorphNode::agentInfo()`
virtual; ARIA attributes are not lowered into the runtime tree yet, so
names derive from widget hooks and text content.

**P3 has landed:** synthetic input by handle — `click` (with `button`/
`dblclick`), `hover`, `type` (real focus-through-press, Ctrl+A+Backspace
for `clear`, per-codepoint char events; non-textbox targets fail with
`NotEditable`), `scroll` (wheel deltas at the element center), and
`drag` (`from`/`to` handles, interpolated moves under pointer capture).
Injection reuses the exact GLFW callback code paths: the mouse-button,
key, and scroll callbacks were refactored into `MorphWindow::inject*`
methods taking coordinates, so focus/capture/`:hover`/`:active`/click
semantics match a human exactly. Input ops settle synchronously-drainable
work (effects/microtasks/due tasks/animation frames) before answering
and report `status: idle|pending`; `wait_idle` runs the same settle loop
and reports per-queue pending flags. `batch` runs ops sequentially and
stops at the first failure with per-op results. While synthetic input is
being dispatched, native dialog calls (`morphDialog`) return the
documented no-backend result instead of opening a modal dialog that
would deadlock a headless session.

**P4 has landed:** `screenshot_element` (by handle, optional `padding`
and `highlight` border), `screenshot_region` (explicit rect), and
`highlight_bounds` (bounds only, or `capture:true` for a highlighted
PNG). Capture rides the present path: a one-shot sub-rect readback
(`MorphWindow::serviceCapture`, beside the `MORPH_SCREENSHOT` hook at
every GL present site) runs pre-swap on the presenting thread with
alignment-1 `GL_RGBA` reads and a row flip to top-down; the bridge
forces a fresh frame on the UI thread (dirty-mark + commit + post) and
waits on a condition variable. Transparent drawable alpha is forced
opaque. PNGs are encoded in-agent (stored DEFLATE blocks, no zlib
dependency) and returned base64 in the NDJSON result. Verified on
Morph OpenGL and sokol GLCORE. Native sokol backends (Metal/D3D11/
Vulkan) answer `UnsupportedBackend` — the vendored sokol_gfx has no
image-readback API, so that path waits on one. The gate
(`check-agent-bridge.sh`) now runs headless: without `DISPLAY` it
starts Xvfb when available (the bridge is exercised end-to-end under
Mesa llvmpipe).

**P5 has landed:** `diagnose` reports tree issues with handles and
rects — `missing-label` (interactive element, no accessible name),
`zero-size-container`, `clipped-text`, `duplicate-id` (error severity),
and `overlapping-nodes` (partial sibling overlaps; containment and
zero-size pairs excluded) — capped with a `truncated` flag. `audit`
adds per-code summary counts, coverage (nodes / interactive / labeled /
windows), and a `ready` readiness signal. `status` now also reports
`idle`, per-queue `pending` flags, window ids, and `uptime_ms`.

**P6 has landed:** the `morph agent` CLI (`start`/`stop`/`status`/
`tree`/`find`/`describe`/`click`/`hover`/`type`/`scroll`/`drag`/`key`/
`resize`/`wait-for`/`screenshot`/`screenshot-region`/`highlight`/
`diagnose`/`audit`/`wait-idle`/`batch` incl. stdin `-`, global `--json`,
distinct exit codes per error class, `--session` isolation via suffixed
discovery files + `MORPH_AGENT_SESSION` for parallel agents),
`morph inspect` preview, and this repo's `AGENTS.md`/`llms.txt`. Bridge
additions riding along: `key` (named keys + Ctrl/Shift/Alt/Meta specs,
printable chars also fire char events), `resize`, `wait_for` predicates
with `--gone`, modifier masks on pointer ops, `--submit` on type,
offset drags, full-window region defaults, post-action deltas
(focus/windows/issues in every input reply), and a stateless MCP
adapter (`morph agent mcp`, stdio or loopback HTTP) aligned to MCP
2026-07-28: no handshake, mandatory `server/discover`, per-request
`_meta`, `resultType` on results, `ttlMs`/`cacheScope` on list results,
legacy `initialize` answered for older clients; HTTP mode binds
loopback only, rejects non-localhost `Origin` with 403, and requires
the discovery token as a Bearer credential. App-declared actions with
safety policies (P7) remain future work. Nothing agent-side ships in
release builds until the security criteria above are met.
