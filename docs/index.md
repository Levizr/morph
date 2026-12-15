# Morph

Build native desktop applications with HTML, CSS, and JavaScript. No browser, no Electron, no WebView — just a lightweight native binary.

```
morph new my-app
cd my-app
morph install
morph dev
```

Write familiar `.mx` files (JSX + CSS + TypeScript). Morph compiles them directly to native OpenGL binaries with zero runtime overhead.

```tsx
// src/App.mx
import { morphState } from 'morph'
import "./style.css"

export const windowConfig = { title: "My App", width: 800, height: 600 }

export default function App() {
  const [count, setCount] = morphState(0)
  return (
    <body>
      <div className="app">
        <h1 style="color: #e0e0e0;">Hello from Morph</h1>
        <button className="btn" onClick={() => setCount(count + 1)}>
          Clicked {count} times
        </button>
      </div>
    </body>
  )
}
```

```bash
morph dev      # live window, hot reload
morph run      # optimized native binary
```

## Why Morph?

| | Electron | Qt | Morph |
|---|---|---|---|
| Write UI in | HTML/CSS/JS | C++ / QML | TS/JSX/CSS |
| Runtime | Chromium (~150MB) | Qt libs | **Zero** |
| Binary size | ~80MB+ | ~20MB+ | **162KB\*** |
| Native OpenGL | ✗ | ✓ | ✓ |
| Hot reload | ✓ | ✗ | ✓ |

\* Self-contained hello-world; a full app with routing, windows, state
and native code is still ~330KB. Measured, not estimated —
see [App disk size: benchmarks](guides/app-size.md).

Your hello-world — renderer, layout, fonts — in **162KB**, zero
dependencies. A kitchen-sink app with routing, windows, reactive state
and native code still ships around **330KB**. For perspective:

| What | Size | Can it render your UI? |
|---|---|---|
| Morph hello-world | **162KB** | ✅ yes, all of it |
| Tauri hello-world | ~1.5MB | ✅ (needs your OS webview) |
| Flutter hello-world | ~13.5MB | ✅ |
| One 1080p stock photo | ~300KB | ❌ it's a picture of a dog |
| Electron hello-world | ~95MB | ✅ (**586× bigger.** It ships a whole browser. For "hello".) |

Dial-up could download your Morph app before the modem finished its
scream. An Electron "hello world" needs a loading bar.

## Key Features

- **`.mx` files** — JSX-like syntax with TypeScript/JavaScript and CSS in a single file
- **CSS** — Flexbox, transitions, animations, transforms, Tailwind utilities
- **Reactive state** — `morphState` and `morphEffect` for component reactivity
- **Async networking** — `fetch()` with coroutines, runs on worker threads
- **C++ interop** — Import user `.cpp` files directly into your JSX
- **DevTools** — Built-in element inspector, rendering profiler, network log
- **Tiny binaries** — Feature-based dead code elimination, optional UPX compression
- **Intent-based codegen** — escape analysis, proven-range natives, and JS-semantics helpers, zero GC

## Next Steps

- [Installation](getting-started/installation.md) — Set up your system
- [Quick Start](getting-started/quick-start.md) — Build your first app in 2 minutes
- [Configuration](getting-started/configuration.md) — All `morph.config.json` options
- [Architecture](concepts/architecture.md) — How the compiler and runtime work
- [Intent-Based Codegen](guides/intent-based-codegen.md) — Memory management without GC
- [Deployment](guides/deployment.md) — Ship AppImage, DMG, MSI, and sign releases
- [Debugging](guides/debugging.md) — GDB, DevTools, profiling, sanitizers