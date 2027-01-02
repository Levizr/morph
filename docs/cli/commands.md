# CLI Commands

Global flags: `morph --version` prints the CLI version; `morph -h` / `morph --help` lists all commands.

## Direct File Morphing (No Project Required)

Translate a single `.ts` file to C++ or Rust instantly:

```bash
morph app.ts              # → app.cpp (default target: C++)
morph app.ts --to cpp     # → app.cpp (intent-based codegen)
morph app.ts --to rust    # → app.rs (experimental)
morph app.ts --to cpp --types strict   # respect TS annotations (default: infer)
```

- Only `.ts` files are accepted (`.tsx`/`.jsx`/`.mx` are rejected — use `morph build` / `morph run` for projects)
- Output: `<basename>.cpp` or `<basename>.rs` with a trailing newline
- `--types infer` (default) ignores annotations and picks the cheapest native type from usage; `--types strict` keeps `number`/`string`/`boolean`/`any` as `Js*` wrappers (see [Native C++ Types](../javascript/native-types.md#how---type-picks-native-vs-wrapper))
- Standalone output includes the minimal shim it needs (`morph::str`, `morph::dev_log`); runtime headers use absolute global paths so the file compiles from any directory
- Top-level statements are wrapped in `int main()` (async entry when top-level `await` is present); side-effectful `static auto x = f()` initializers move into `main` to preserve execution order

## Project Commands

### `morph new` — Scaffold a New Project

```bash
morph new [name]
```

| Option | Description |
|---|---|
| `name` | Project name (use `.` for current directory) |
| `--width` | Window width (default: 800) |
| `--height` | Window height (default: 600) |
| `--title` | Window title (default: project name) |
| `--entry` | Entry file (default: `src/App.mx`) |
| `--ext` | Source extension: `mx` \| `tsx` (default: `mx`) |
| `-y`, `--yes` | Skip interactive wizard, use defaults |

```bash
# Interactive
morph new my-app

# Non-interactive
morph new my-app --width 1024 --height 768 --title "My App" -y

# Into current directory
morph new . --ext tsx
```

### `morph install` — Install Runtime and Packages

```bash
morph install                 # install everything in morph.config.json
morph install morph-icons     # add the latest version and install it
morph i morph-icons@^0.1.0    # explicit version range (i is an alias)
```

Downloads the C++ runtime (matching `morph.config.json` `runtime.version`) from GitHub Releases into the global cache `~/.morph/cache/runtimes/cpp/vX.Y.Z/` and symlinks it into `.morph/runtime/`.

It also resolves every registry dependency in `dependencies` through the [Morph Registry](https://morph.levizr.com/registry), downloads the matching GitHub release archive, verifies its SHA-256 from the registry metadata, and extracts it to `.morph/packages/<name>@<version>/`. Updates `morph.lock`, which pins both the runtime and installed package versions.

Passing one or more package names installs them and adds them to `morph.config.json` `dependencies`. A bare name resolves the latest version and records a caret range (`^<version>`); `name@<version-range>` records that requirement. Local path dependencies already in the config are also installed when they use registry specs and left untouched otherwise.

Run this after `morph new` if you skipped or declined the interactive runtime prompt (for example when using `-y`), after editing `dependencies`, or when switching runtime versions manually. `morph dev` and `morph build` require the matching runtime to be cached and do not download it themselves.

```json
{
  "dependencies": {
    "morph-icons": "^0.1.0"
  }
}
```

```tsx
import { SearchIcon } from 'morph-icons'
```

Local path dependencies (`"../morph-icons"`, `"file:vendor/icons"`) are resolved in place and do not need `morph install`. Set `MORPH_REGISTRY_URL` to override the default registry (`https://morph.levizr.com/registry`). Packages published in the registry are immutable, versioned GitHub release tags with a `morph.pkg.json` manifest.

### `morph update` — Update Runtime or morph

```bash
morph update              # show current versions + available updates
morph update --runtime    # update runtime to latest compatible version
morph update --self       # update morph binary (downloads release tarball)
```

- `--runtime`: fetches the latest runtime version, updates `morph.config.json` + `morph.lock`, re-links the runtime, and prints migration notes (including breaking changes) before asking you to restart `morph dev`
- `--self`: downloads `morph-{os}-{arch}.tar.gz` from the latest GitHub release, verifies it against the release's `checksums.txt` (warns if checksums are unavailable on older releases), and replaces the current binary

### `morph dev` — Start Dev Mode with Hot Reload

```bash
morph dev [--entry src/App.mx]
```

- Requires the runtime to be installed via `morph install` (it links from the global cache when the project points at a different version)
- Builds dev runtime (CMake + g++/clang++)
- Starts file watcher on `src/` + entry dir (100ms debounce)
- On save: re-runs parse → CSS → IR → compiles `logic.<hash>.so` → pushes IR over loopback TCP to `morph_devrt`
- IPC: loopback TCP on `127.0.0.1:39573` (ephemeral fallback on collision)

### `morph build` — Compile Binary

```bash
morph build [--entry src/App.mx] [--output bin/] [--release] [--static] [--upx true|false] [--no-upx] [--types infer|strict] [--upx-version VERSION] [--self-test]
```

Builds come in two profiles. The default **debug** profile writes to `.morph/bin/debug/` and includes the dev-only agent inspection bridge; `--release` builds the shippable binary in `.morph/bin/release/` with no agent code at all (`--release --static` is the static shipping binary). `--static` composes with either profile.

| Option | Description |
|---|---|
| `--entry` | Override entry file |
| `--output` | Output directory (default: config `output`; unspecified config values follow the profile — `.morph/bin/debug`, or `.morph/bin/release` with `--release`) |
| `--release` | Release profile: shippable binary, no dev-only agent bridge |
| `--static` | Statically link GLFW/FreeType/HarfBuzz (needs `.a` archives) |
| `--upx` / `--no-upx` | Override UPX compression (default: config `build.upx`) |
| `--upx-version` | Pin a UPX release (overrides `build.upx_version`) |
| `--types` | Type resolution mode for translated logic: `infer` (default) or `strict` |
| `--self-test` | Compile the headless runtime self-test (`binary --morph-self-test`) |

- Parses `.mx`/`.tsx`/`.ts` → lightningcss → IR → `CppEmitter` (Tera templates) → `.morph/gen/entry.cpp` + `.morph/gen/src/app.cpp`
- Fingerprinting: if `morph.config.json` + entry + runtime hash unchanged → "Up to date — nothing to compile"
- Compiles with the configured C++ toolchain (`build.cxx`, then platform default) using `-std=c++23 -O2 -ffunction-sections -fdata-sections -Wl,--gc-sections`
- Links runtime sources: core, render, reactivity, net, renderers (flash/forge)
- UPX compression is applied when enabled and available

### `morph run` — Build and Run

```bash
morph run [binary] [--entry src/App.mx] [--output bin/] [--release] [--static] [--upx true|false] [--no-upx] [--types infer|strict] [--upx-version VERSION]
```

If `binary` is given, Morph runs it directly. Otherwise it builds the project first (debug profile by default), then launches the resulting binary.

| Option | Description |
|---|---|
| `binary` | Existing binary to run (skips the build step) |
| `--entry` | Override entry file |
| `--output` | Output directory (default: config `output`; unspecified config values follow the profile — `.morph/bin/debug`, or `.morph/bin/release` with `--release`) |
| `--release` | Release profile (see `morph build --release`) |
| `--static` | Statically link GLFW/FreeType/HarfBuzz (needs `.a` archives) |
| `--upx` / `--no-upx` | Override UPX compression (default: config `build.upx`) |
| `--upx-version` | Pin a UPX release (overrides `build.upx_version`) |
| `--types` | Type resolution mode for translated logic: `infer` (default) or `strict` |

### `morph agent` — Drive a Running App (Inspection Bridge)

Debug-profile apps (`morph build`, never `--release`) and `morph dev` serve a token-gated NDJSON protocol on loopback TCP. The app announces itself via `.morph/agent.json` + `.morph/agent.token` in the project dir; the CLI is a thin client over it. Elements are addressed by generational handles (`INDEX:GENERATION`, printed by `tree`/`find`); stale handles fail with `StaleElement` — re-run `find`.

```bash
morph agent start            # debug-build if stale, launch detached, wait ready
morph agent status           # readiness: idle, pending queues, windows, uptime
morph agent tree [--max-depth N] [--role R] [--window W]
morph agent find [--role R] [--name S] [--text S] [--state S] [--window W]
morph agent describe 12:2
morph agent click 12:2 [--button left|right|middle] [--dblclick]
morph agent hover 12:2
morph agent type 7:1 "hello@example.com" [--clear]
morph agent scroll 12:2 [--dx N] [--dy N]
morph agent drag 3:1 9:2 --steps 12
morph agent screenshot 12:2 -o save.png [--highlight] [--padding N]
morph agent screenshot-region --x 0 --y 0 --w 120 --h 80 -o region.png
morph agent highlight 12:2 [-o bounds.png]
morph agent diagnose [--window W]
morph agent audit [--window W]
morph agent wait-idle [--timeout-ms 5000]
morph agent wait-for [--role R] [--name S] [--state S] [--gone] [--timeout-ms N]
morph agent key Enter [--window W]        # also Escape, Tab, Ctrl+S, F5, ...
morph agent drag 3:1 --dx 120 --dy 0 --steps 12   # offset drag (sliders/splitters)
morph agent resize --w 1280 --h 720 [--window W]
morph agent batch ops.json   # [{"op":"click","params":{...}}, ...]; "-" reads stdin
morph agent mcp [--http 127.0.0.1:8765]   # MCP server (stdio, or loopback HTTP)
morph agent stop
```

- Pointer ops accept `--mods shift,ctrl,alt,meta`; `type` accepts `--submit` (Enter after typing) and `--clear`. `click`/`type`/`scroll`/`drag`/`hover`/`describe` accept `--window W` to pin a window.
- **Exit codes** (never regex-match stderr): `2` BadRequest, `11` StaleElement, `12` NotFound, `13` Timeout (incl. `wait-for` expiry), `14` Unauthorized, `15` NotImplemented/UnknownOp, `16` UnsupportedBackend, `17` NotEditable, `18` NotVisible, `21` diagnose/audit found error-severity issues, `1` anything else.
- Input replies carry a one-line delta (`focus #6:1, 1 window(s), 0 issue(s)`) so follow-up `status`/`describe` calls are usually unnecessary.
- **Sessions:** `--session NAME` (`-s`) isolates parallel agents — discovery becomes `.morph/agent-NAME.json/.token` and `start` launches with that session. `tree` also takes `--interactive-only` and `--compact` for big apps.

- Global `--json` prints the raw bridge result instead of formatted output (`morph agent --json tree`).
- `start` reuses an already-answering app; the app's stdout/stderr goes to `.morph/agent-app.log`.
- Input goes through the real dispatch path (focus, capture, `:hover` match a human); after each input op the bridge settles effects/microtasks/tasks and reports `status: idle|pending`.
- Screenshots are PNGs captured pre-swap on the presenting thread (Morph OpenGL and sokol GLCORE; native sokol backends answer `UnsupportedBackend`).
- Security: loopback-only, ephemeral port, per-launch token read from disk by the CLI (never printed). Release binaries contain no bridge code at all. See [Agent Inspection](../future/tooling/agent-inspection.md).
- **MCP:** `morph agent mcp` serves the same ops as MCP tools over stdio (or loopback HTTP with `--http`). It follows the stateless MCP 2026-07-28 spec — no handshake/session, mandatory `server/discover`, per-request `_meta`, `resultType` on results — while answering legacy `initialize` for older clients. HTTP mode binds loopback only, rejects non-localhost `Origin` headers (403), and requires the discovery token as a Bearer credential.

### `morph inspect` — Preview the Semantic Tree

```bash
morph inspect [--entry src/App.mx] [--max-depth 4] [--screenshot preview.png]
```

Starts the app through the agent bridge if it isn't running (debug build if stale), prints its semantic tree, and optionally saves a full-window PNG. A human-friendly snapshot of what `morph agent tree` sees.

### `morph check` — Lint Source Files

```bash
morph check [PATH] [--entry src/App.mx] [--migrate]
```

- `PATH`: file or directory to check (overrides the config entry). When omitted, Morph checks the project entry graph.
- `--entry`: override the entry file when checking a project
- `--migrate`: auto-fix deprecated patterns (stub)
- Lints `.ts` / `.tsx` / `.mx` source files and also checks local imported `.css` files
- Runs framework lint rules, then a build preflight (IR/lowering) so issues that would fail `morph build` are reported by `morph check` too
- Aggregates `LintError` (severity, code, message, suggestion, file, line, col)
- Exit code `0` = clean, `1` = errors — CI-friendly

### `morph doctor` — Verify System Dependencies

```bash
morph doctor [-v/--verbose] [-y/--yes]
```

Checks: `g++`, `cmake`, `make`, `pkg-config` (required; `clang++` reported when present), plus mandatory `GLFW`, `OpenGL`/`X11` (Linux), `FreeType`, `HarfBuzz` — detected via `pkg-config` with header fallbacks. Exit code `1` when anything mandatory is missing. `-y` auto-installs via the native package manager (apt/dnf/pacman/zypper/apk/brew/winget/choco); without `-y`, doctor prompts first.

### `morph cache` — Manage Fetched CSS Cache

```bash
morph cache
```

Shows size of `.morph/cache/` and prompts to clear. Global cache `~/.morph/cache/` is read-only hint.

## Version System

Two independent versions:

- **morph binary** — the CLI tool (e.g., `v0.5.1`)
- **Runtime** — the C++ runtime source (e.g., `v0.5.0`)

### Version Files (Release Triggers)

```json
// versions/runtime/cpp.json
{
  "version": "0.5.0",
  "changelog": "Major runtime update with CSS Grid, window APIs, and expanded JavaScript support.",
  "breaking": true
}
```

Edit the file, push to `main`, GitHub Actions builds automatically. No manual trigger needed.

### Compatibility Matrix

```
morph v0.5.1 + runtime v0.5.0 → ✓ Works
morph v0.5.1 + runtime v0.1.0 → ⚠ Deprecated (update recommended)
morph v0.5.1 + runtime v1.0.0 → ✗ Incompatible (update morph)
```

The current rule rejects a runtime with a different major version, and warns
when the runtime is more than two minor versions behind the compiler. A warning
does not stop `morph dev` or `morph build`; use `morph update --runtime` to move
the project to the current runtime.

### `morph.lock`

Generated by `morph install` (including the prompt during `morph new`) and updated by `morph update --runtime`:

```json
{
  "runtime": { "type": "cpp", "version": "0.5.0", "sha256": "...", "downloaded_at": "..." },
  "packages": [
    { "name": "morph-icons", "version": "0.1.0", "sha256": "...", "tarball_url": "..." }
  ],
  "generated_by": "morph 0.5.1",
  "generated_at": "..."
}
```

Commit this file for reproducible builds.