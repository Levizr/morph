# AGENTS.md — working on Morph

Guide for AI agents (and humans) modifying this repository. For using
Morph to build apps, see `llms.txt` and `docs/`.

## What this is

Morph compiles `.mx`/`.tsx`/`.ts` UI source to a native C++ binary.
Rust workspace (`crates/`): `morphc` (CLI) → `morph-parser` →
`morph-ir` → `morph-codegen` (C++ emitter + feature gating) →
`morph-build` (compiler driver, dev server) + `morpher` (TS→C++
translation). The C++ runtime lives in `runtime/cpp/` (core, ui
widgets, renderers flash/forge, gfx/sokol, dev devrt, agent bridge).

## Build and test

```bash
cargo build -p morphc            # CLI at target/debug/morph
cargo test -p morph-config -p morph-codegen -p morphc -p morph-build
cargo test --workspace           # full Rust suite (CI: -j 1)
bash tests/runtime/run-selftests.sh       # 7 fixture self-tests (headless)
bash tests/runtime/check-size.sh          # 150KB lean-binary budget gate
bash tests/runtime/check-agent-bridge.sh  # agent bridge: protocol+semantic+input+screenshots+CLI
```

- `check-agent-bridge.sh` needs a display; without `DISPLAY` it uses
  Xvfb when available (headless CI path).
- Gate scripts build fixture apps with `target/debug/morph`; rebuild
  morphc first after Rust changes.
- `cargo fmt --check` with stable rustfmt disagrees with this repo's
  nightly-formatted tree on untouched files — do not mass-reformat.
  Match surrounding style; do not run `cargo fmt` wholesale.

## Docs layout

- User docs: `docs/` (registry `docs/docs.registry.json` — every page
  needs an entry: title/slug/file/description/keywords/dates).
- Dev internals: `docs/dev/` (registry `docs/dev.registry.json`).
- Design records not yet shipped: `docs/future/` (indexed from
  `docs/future/index.md`). When a future plan lands, update its
  roadmap/current-state and the CHANGELOG in the same commit.
- `CHANGELOG.md`: add entries under `## [Unreleased]`.

## Agent inspection bridge (P0–P5 landed, P6 CLI)

Debug-profile apps (`morph build`) and `morph dev`'s devrt serve a
token-gated NDJSON protocol on 127.0.0.1 (ephemeral port). Discovery:
`.morph/agent.json` `{port,pid,protocol}` + `.morph/agent.token`
(0600) in the project dir. Requests `{token, op, id, params}` execute
on the UI thread (queued from socket threads; `WindowManager::pump`
polls in apps, the dev loop in devrt). Ops: `ping`, `status`
(readiness: idle/pending/windows/uptime), `get_tree`, `find`,
`describe`, `click`, `hover`, `type`, `scroll`, `drag`, `wait_idle`,
`batch`, `screenshot_element`, `screenshot_region`,
`highlight_bounds`, `diagnose`, `audit`. Handles are generational
`{index, generation}` (`"IDX:GEN"` in CLI form); stale handles fail
with `StaleElement`. `morph agent …` is the CLI client; `morph inspect`
previews the tree.

Hard rules:

- **Dev-only by construction.** Agent code compiles only under
  `MORPH_FEATURE_AGENT` (debug profile + devrt). `--release` binaries
  must contain no agent TU, socket, or strings — verified in the gate
  with `strings`. Never add an `agent` key to `morph.config.json`.
- Accessibility is separate and config-selected
  (`accessibility.engine`: `accesskit` now, `morph` reserved).
- Synthetic input must go through `MorphWindow::inject*` (the real
  GLFW callback bodies), never direct handler calls.
- Native dialogs are stubbed while synthetic input dispatches
  (`inputInProgress` guard in `core/dialog.h`).
- Parallel sessions: `MORPH_AGENT_SESSION` (app side) / CLI `--session`
  suffix the discovery files; sanitize names to `[A-Za-z0-9_-]{1,32}`.
- CLI exit codes are a contract (2 BadRequest, 11 StaleElement,
  12 NotFound, 13 Timeout, 14 Unauthorized, 15 NotImplemented,
  16 UnsupportedBackend, 17 NotEditable, 18 NotVisible,
  21 diagnose errors) — keep `agent.rs` mapping in sync with the
  bridge error codes. MCP adapter targets spec 2026-07-28 (stateless,
  `server/discover` mandatory, legacy `initialize` answered); HTTP
  mode is loopback-only, Origin-checked, Bearer-token-gated.

## Conventions

- Commits: conventional subject + detailed body (what/why/verified),
  matching `git log` style. Split unrelated fixes (e.g. test-stack
  fixes) into their own commits.
- Feature gating is compile-time (`MORPH_FEATURE_*` defines from
  `crates/morph-codegen/src/feature_set.rs`); unset features compile
  zero code. Respect the trace-free/lean-binary budgets.
- Generated C++ under `.morph/gen/` is build output — never edit it
  in-tree; change the templates/emitters instead.
