# What Are the New morph Commands?

The Rust rewrite (`morph`) introduces a cleaner CLI with direct file morphing and a simplified command structure.

## Direct File Morphing (No Project Required)

```bash
morph app.ts              # → app.cpp (default target: C++)
morph app.ts --to cpp     # → app.cpp
morph app.ts --to rust    # → app.rs (experimental)
morph app.ts --to cpp     # → app.cpp (intent-based codegen)
```

- Only `.ts` / `.js` files allowed (`.tsx`/`.jsx`/`.mx` rejected — use `morph build` for projects)
- Output: `<basename>.cpp` or `<basename>.rs` with trailing newline
- Standalone: includes minimal shim (`morph::str`, `morph::dev_log`)
- Top-level statements wrapped in `int main()`

## Project Commands

| Command | Description |
|---|---|
| `morph new [name]` | Scaffold a new `.mx` or `.tsx` project |
| `morph install` | Download runtime sources from GitHub |
| `morph update [--runtime/--self]` | Update runtime or morph binary |
| `morph dev [--entry]` | Start dev mode with hot reload |
| `morph build [--static/--no-upx/--output]` | Compile production binary |
| `morph run [binary] [--static]` | Build and run |
| `morph check [PATH] [--migrate]` | Lint source files and run the build's IR preflight |
| `morph doctor [-v/-y]` | Verify system dependencies |
| `morph cache` | Manage fetched CSS cache |

### New Command Details

**`morph new`** (replaces `morph init`)

```bash
morph new my-app
morph new my-app --width 1024 --height 768 --title "My App" --ext mx -y
morph new . --ext tsx    # scaffold into current directory
```

**`morph install`** — Downloads C++ runtime matching `morph.config.json` `runtime.version` into `~/.morph/cache/runtimes/cpp/vX.Y.Z/` and symlinks to `.morph/runtime/`. Creates/updates `morph.lock`. Run it after `morph new` if you declined the prompt or used `-y`, before `morph dev` or `morph build`.

**`morph update`**

```bash
morph update              # show current + available versions
morph update --runtime    # upgrade runtime (downloads from GitHub Releases)
morph update --self       # upgrade morph (verifies checksums.txt, replaces binary)
```

**`morph dev`** — 100ms debounce, loopback TCP IPC (port 39573, ephemeral fallback on collision), `morph_devrt` hot reload.

**`morph build`** — Fingerprinting incremental builds, UPX/static flags, feature detection.

**`morph check`** — Lints the file set, resolves the module graph, runs cross-file checks, then (when checking the project entry) builds the same IR as `morph build` without generating or compiling C++. Checking a single component file stays lint-only. Exit code 0 = clean (warnings only don't fail), 1 = any lint, graph, or IR-preflight error (CI-friendly).

**`morph doctor`** — Reports required tools (g++, cmake, make, pkg-config), mandatory graphics/text libs (GLFW, FreeType, HarfBuzz), and project state. `-v` shows verbose version info. Missing packages can be auto-installed via `-y` (no prompt) or an interactive prompt.

## Version System

Two independent versions:
- **morph binary** — the CLI tool (e.g., `v0.5.1`)
- **Runtime** — the C++ runtime source (e.g., `v0.5.0`)

```bash
morph --version
# morph 0.5.1 (CLI)
# Runtime: cpp v0.5.0 (from morph.lock)
```

## Migration from Python `morph`

| Python `morph` | Rust `morph` |
|---|---|
| `morph init` | `morph new` |
| `morph translate file.ts` | `morph file.ts --to cpp` |
| `pip install levizr-morph` | `cargo install morphc` |
| Python runtime + pip deps | Single Rust binary, C++ runtime downloaded by `morph install` |

See the [Migration Guide](../guides/migration.md) for full details.