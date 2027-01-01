# Quick Start

Build and run a native desktop app in a few minutes.

> First install the `morph` binary and verify your system — see
> [Installation](installation.md) and run `morph doctor`.

## 1. Create a Project

```bash
morph new my-app
cd my-app
```

This scaffolds a project with `src/App.mx`, `style.css`, `morph.config.json`,
and TypeScript declarations. The interactive wizard also offers to download the
C++ runtime for the project (default: yes).

Skip the wizard with flags:

```bash
morph new my-app --width 1024 --height 768 --title "My App" --ext mx -y
```

Because `-y` skips the runtime prompt, run `morph install` inside the new
project before `morph dev` or `morph build`:

```bash
cd my-app
morph install
```

Use `morph new .` to scaffold into the current directory.

## 2. Start Development

```bash
morph dev
```

A native window opens. Edit `src/App.mx` — the window updates instantly without
restarting. On every save, Morph re-runs the pipeline, recompiles your JS logic
to a shared library, and pushes the updated IR to the running window.

`morph dev` and `morph build` require the runtime to be installed first. If you
did not accept the runtime prompt during `morph new`, `morph install` downloads
it into `~/.morph/cache/runtimes/cpp/vX.Y.Z/`, links `.morph/runtime/`, and
writes `morph.lock`.

## 3. Ship

```bash
morph run
```

Builds an optimized native binary and runs it. `morph run` compiles first, then
launches the binary. Press `Ctrl+C` to stop.

You can also build without running:

```bash
morph build                  # compile only (debug profile → .morph/bin/debug/)
morph build --release        # shippable binary (→ .morph/bin/release/)
morph build --release --static # single self-contained binary (bundles GLFW/FreeType)
```

## What Just Happened?

```
src/App.mx  ──morphc──►  native binary (OpenGL + GLFW)
```

Morph compiles your `.mx` file (JSX + CSS + TypeScript) directly to C++ via Oxc
+ lightningcss, then compiles that to a native binary with g++/clang++. There
is no browser, no Node.js, and no interpreter in the final output.

## Next Steps

- [Project Structure](project-structure.md) — Understand what `morph new` generated
- [Configuration](configuration.md) — All `morph.config.json` options
- [CSS Properties](../css/properties.md) — What CSS you can use
- [State & Effects](../javascript/state.md) — Reactivity with `morphState`
