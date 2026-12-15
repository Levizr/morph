<div align="center">

<br/>

```
███╗   ███╗ ██████╗ ██████╗ ██████╗ ██╗  ██╗
████╗ █████║██╔═══██╗██╔══██╗██╔══██╗██║  ██║
██╔████╔██║██║   ██║██████╔╝██████╔╝███████║
██║╚██╔╝██║██║   ██║██╔══██╗██╔═══╝ ██╔══██║
██║ ╚═╝ ██║╚██████╔╝██║  ██║██║     ██║  ██║
╚═╝     ╚═╝ ╚═════╝ ╚═╝  ╚═╝╚═╝     ╚═╝  ╚═╝
```

**Build native OpenGL Applications with HTML, CSS, and JavaScript.**

No browser. No Electron. No WebView. Just a lightweight native binary.

<br/>

[![License](https://img.shields.io/badge/license-Apache-7c6af5?style=flat-square?logo=apache)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.85+-f74c00?style=flat-square&logo=rust&logoColor=white)](https://rust-lang.org)
[![C++](https://img.shields.io/badge/C++-23-4da6ff?style=flat-square&logo=cplusplus&logoColor=white)](https://isocpp.org)
[![OpenGL](https://img.shields.io/badge/OpenGL-3.3-f06449?style=flat-square)](https://opengl.org)
[![Version](https://img.shields.io/badge/version-0.5.1-7c6af5?style=flat-square)]()
[![Sponsor](https://img.shields.io/badge/Sponsor-morph.levizr.com-3395ff?style=flat-square&logo=razorpay)](https://morph.levizr.com/sponsor)

<br/>

</div>

---

## What is Morph?

Morph is a UI framework that compiles `.mx` files (JSX-like syntax with TypeScript and CSS) directly into native OpenGL binaries. You write familiar web-style code — Morph produces a tiny, standalone native binary with zero browser overhead. A whole hello-world app ships as a single self-contained **162KB** file: smaller than the stock photo on most landing pages.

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

---

## Who is Morph for?

- **Web developers** who want to build native desktop apps without learning C++ or Qt
- **Desktop app developers** who want the speed of native rendering with the productivity of HTML/CSS
- **Hobbyists and tinkerers** who want to build small, fast tools and widgets
- **Anyone** tired of shipping Electron apps that bundle an entire browser

---

## Why Morph?

| | Electron | Qt | Morph |
|---|---|---|---|
| Write UI in | HTML/CSS/JS | C++ / QML | TS/JSX/CSS |
| Runtime | Chromium (~150MB) | Qt libs | **Zero** |
| Binary size | ~80MB+ | ~20MB+ | **162KB\*** |

\* Self-contained hello-world (a full app with routing, windows, state
and native code is still ~330KB).

Your hello-world — renderer, layout, fonts — in **162KB**,
self-contained, zero dependencies. And it barely grows: a kitchen-sink
app with routing, windows, reactive state and native code still ships
around **330KB**. For perspective:

| What | Size | Can it render your UI? |
|---|---|---|
| Morph hello-world (this framework) | **162KB** | ✅ yes, all of it |
| Tauri hello-world | ~1.5MB | ✅ (needs your OS webview) |
| Flutter hello-world | ~13.5MB | ✅ |
| One 1080p stock photo | ~300KB | ❌ it's a picture of a dog |
| Electron hello-world | ~95MB | ✅ (**586× bigger.** It ships a whole browser. For "hello".) |

Dial-up could download your Morph app before the modem finished its
scream. An Electron "hello world" needs a loading bar. We measured it —
see [App disk size: benchmarks](docs/guides/app-size.md). Every number
there is `ls -la`, not marketing math.
| Native OpenGL access | ✗ | ✓ | ✓ |
| Hot reload | ✓ | ✗ | ✓ |
| Custom C++ nodes | ✗ | ✓ | ✓ |

---

## When should I use Morph?

Morph is a great fit when you need:

- A lightweight desktop app with a native feel
- A UI tool, dashboard, or widget that starts fast and uses minimal resources
- A project where you want HTML/CSS for layout but don't want the overhead of a browser engine
- A learning project to explore how compilers, renderers, and UI frameworks work under the hood

Morph may **not** be the right choice yet if you need a battle-tested production framework — it's still in early development (v0.5.1).

---

## Quick Start

**1. Install**
```bash
curl -fsSL https://morph.levizr.com/install.sh | sh
morph doctor          # verify system dependencies
```

The installer resolves the highest `vX.Y.Z` compiler release and verifies the
archive against release `checksums.txt` before installing.

Or via Cargo:
```bash
cargo install morphc
morph doctor          # verify system dependencies
```

Prebuilt binaries are published for Linux (x64/arm64), macOS (arm64), and Windows (x64) on the [Releases page](https://github.com/Levizr/morph/releases). On **Intel Macs** there is no prebuilt binary — install with `cargo install morphc` instead.

**2. Create a project**
```bash
morph new my-app
cd my-app
morph install         # downloads the C++ runtime (or accept the prompt in morph new)
```

**3. Start dev mode**
```bash
morph dev
```

A native window opens. Edit `src/App.mx` — the window updates instantly without restarting.

**4. Build for production**
```bash
morph run           # builds and runs the production binary
morph run --static  # link everything into a single self-contained file
```

For full details, see the [Getting Started guide](docs/getting-started/quick-start.md).

---

## Where is Morph being used?

Check out the included examples under `examples/`:

| Example | What it shows |
|---|---|
| **llama-chat** | Local llama.cpp chat, threaded streaming tokens, native C++ interop |
| **ipchecker** | Async networking with `await fetch()`, error handling |
| **login** | Forms, input handling, screen transitions |
| **dynamic** | Dynamic classes, template literals, Tailwind integration |
| **dynamic-styles** | Reactive inline styles and class bindings |
| **bench** | Startup benchmark: first-frame `BENCH_OUT` signal and a click counter |

```bash
cd examples/llama-chat
morph run
```

| | |
|---|---|
| ![llama-chat screenshot 1](examples/apps/llama-chat/screenshots/screenshot-1.png) | ![llama-chat screenshot 2](examples/apps/llama-chat/screenshots/screenshot-2.png) |
| ![llama-chat screenshot 3](examples/apps/llama-chat/screenshots/screenshot-3.png) | ![llama-chat screenshot 4](examples/apps/llama-chat/screenshots/screenshot-4.png) |

---

## How it works

Morph is a **compiler**, not an interpreter. Your source files never ship — only the compiled binary does.

You write `.mx` files using JSX-like syntax and CSS. Morph's **Rust-based compiler** parses your code, builds an intermediate representation (IR), and generates C++ code. That C++ is compiled into a native binary using OpenGL for rendering — no browser, no runtime dependencies, no garbage collector.

In **dev mode**, the compiler sends updates over a loopback socket to a pre-built renderer (`morph_devrt`), so changes appear instantly. In **build mode**, it produces a standalone binary.

To dive deeper, see:
- [Architecture overview](docs/concepts/architecture.md)
- [How it works (detailed)](docs/concepts/how-it-works.md)
- [Dev mode vs Build mode](docs/concepts/dev-mode.md)
- [Changelog](CHANGELOG.md)

---

## Current Status (v0.5.1)

Morph is in **early development** and actively being built. Here's where things stand:

**Working:** fully Rust-native CLI (`morph`), CSS parsing, Tailwind, flexbox and CSS Grid, browser-grade positioned layout, two-axis scrolling, gradients/shadows/outlines, responsive media queries, image rendering, event system, hover/active states, CSS transitions and animations, transforms, DevTools (docked/windowed panels, inspect overlays, Elements/Rendering/Logs/Network), reactive state (`morphState`), effects, async/await, coroutine task scheduler, `fetch()` API, expanded JavaScript runtime (Date, RegExp, Map/Set, JSON, URL), TypeScript-to-C++ translator (Oxc + `morpher`), native C++ interop, multi-window routing and navigation, platform APIs (storage, clipboard, dialogs), dual renderers (Flash and Forge), compositor thread, and dev-mode hot reload over loopback IPC.

**Needs help — great places to contribute:**

| Area | Difficulty | What's needed |
|---|---|---|
| **CSS cascade and selectors** | Medium | Full rule merging plus sibling/attribute/structural selectors |
| **TS→C++ translator** | Medium | Broaden supported JS surface area |
| **Keyed list reconciliation** | Medium | Harden insert/remove/reorder edge cases |
| **Runtime tests** | Easy | Increase coverage for layout, translator, runtime |

For a full breakdown, see the [development guide](help/development.md) or browse the [docs](docs/).

---

## Roadmap (v0.5)

- [ ] Full CSS cascade and broader selector coverage
- [ ] Broader TS→C++ translator coverage
- [ ] `margin` collapse and remaining CSS properties
- [ ] Harden keyed list reconciliation and semantic linting

See the full [roadmap](docs/roadmap/under-construction.md) and [future proposals](docs/future/index.md) for what's beyond v0.5.

---

## Project Structure

```
my-app/
├── src/
│   ├── App.mx            ← entry point (JSX + CSS + JS)
│   └── components/       ← per-component CSS
├── cpp/                  ← optional custom C++ nodes
├── assets/               ← fonts, textures, etc.
├── morph.config.json     ← project config
└── .morph/
    ├── gen/              ← generated C++ (entry.cpp, src/app.cpp + headers)
    └── bin/release/
        └── app           ← compiled binary
```

See [Project Structure](docs/getting-started/project-structure.md) and [Configuration](docs/getting-started/configuration.md) for details.

---

## System Requirements

| | Linux | macOS | Windows |
|---|---|---|---|
| Rust | 1.85+ | 1.85+ | 1.85+ |
| Compiler | g++ 14+ (C++23) | clang++ 13+ | MSVC / MinGW |
| OpenGL | 3.3+ | 3.3+ | 3.3+ |
| GLFW | `apt install libglfw3-dev` | `brew install glfw` | bundled |
| FreeType / HarfBuzz | `libfreetype-dev` `libharfbuzz-dev` | `brew install freetype harfbuzz` | bundled |

Run `morph doctor` after installing to verify your environment.

---

## Contributing

Contributions are very welcome — whether it's code, docs, bug reports, or ideas.

**Easiest ways to get started:**

1. Pick up one of the [needs-help areas](#current-status-v051) listed above
2. Check for [open issues](https://github.com/levizr/morph/issues) labeled `good first issue`
3. Improve documentation — the [docs](docs/) are always growing
4. Report bugs or suggest features by opening an issue

**Setup for contributors:**

```bash
git clone https://github.com/levizr/morph
cd morph
cargo build --workspace
target/debug/morph doctor
```

Please read the [Contributing Guide](CONTRIBUTING.md) before submitting a pull request. We ask that you:

- Open an issue first for large features so we can align on design
- Keep PRs focused — one feature or fix per PR
- Add or update tests when possible
- Run `cargo test --workspace` before submitting

---

## Community

Morph is built by a small, enthusiastic team and we'd love to hear from you.

- **Bug reports & feature ideas** — [Open an issue](https://github.com/levizr/morph/issues)
- **Questions** — Open a discussion or issue — we're happy to help
- **Show what you built** — Share your Morph projects, we'd love to see them

Every contribution matters, no matter how small. A typo fix or a bug report is just as valuable as a new feature.

---

## Sponsor

Morph is free and independent. If it saves you megabytes, help keep it alive:

**👉 https://morph.levizr.com/sponsor**

See [SPONSORS.md](SPONSORS.md) for where your support goes.

---

## Code of Conduct

This project follows the [Contributor Covenant Code of Conduct](https://www.contributor-covenant.org/version/2/1/code_of_conduct/). By participating, you agree to uphold its standards of fostering an open and inclusive environment. Please read it before contributing.

See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

---

## License

Apache — see [LICENSE](LICENSE).

---

<div align="center">
<br/>
Built with Rust and C++ &nbsp;·&nbsp; Rendered with OpenGL &nbsp;·&nbsp; No browser required
<br/><br/>
</div>
