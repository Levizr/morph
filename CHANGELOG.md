# Changelog

All notable changes to Morph are recorded here. The project follows semantic
versioning for the compiler (`morphc`) and the C++ runtime independently.

## [Unreleased]

### Added

- **Layouts, route groups, and component children.** `layout.mx` files wrap every route in their subtree (outermost layout → innermost layout → page), with the page passed as the compile-time `children` slot. Any component can declare the same slot — `function Wrap({ children }: { children: MorphChildren })` — render `{children}`/`{props.children}`, gate it (`{signedIn ? children : <Login />}`), and forward it through wrappers; the caller's JSX keeps the caller's bindings. Parenthesized route-group folders (`src/(public)/…`) are omitted from route ids while staying real folders for layouts and namespaces. CSS is now subtree-scoped (layout layers first, then the page's own), so a page stylesheet never reaches sibling routes. Layout state persists across navigation like Next.js: shared layout segments stay mounted (state, effects, and DOM intact) while the page remounts or restores from the page cache; divergent layouts below the shared prefix unmount, and each window keeps its own layout stack. In dev hot reload the whole tree still reloads, so layout state resets there.
- **Build profiles and the agent inspection bridge (P0/P1 foundations).** `morph build` defaults to a debug profile (`.morph/bin/debug/`, includes the dev-only agent bridge) and `morph build --release` builds the shippable binary with no agent code at all; `accessibility.engine` (`accesskit`/`morph` reserved/unset) selects the screen-reader engine in `morph.config.json`. Debug apps and `morph dev` serve a token-gated NDJSON inspection protocol over loopback TCP (`.morph/agent.json` + 0600 `.morph/agent.token`; `ping`/`status`, a semantic tree — `get_tree`/`find`/`describe` with generational element handles — synthetic input by handle: `click`/`hover`/`type`/`scroll`/`drag` through the real dispatch path, `batch`, `wait_idle`, cropped PNG screenshots (`screenshot_element`/`screenshot_region`/`highlight_bounds`, Morph OpenGL + sokol GLCORE), and diagnostics (`diagnose`/`audit` plus a readiness-rich `status`)). The `morph agent` CLI drives it all from the terminal (including `key`, `resize`, `wait-for`, offset drags, modifier keys, `--session` isolation, stdin batch, distinct exit codes, and a stateless MCP 2026-07-28 server over stdio/loopback HTTP) — see [Agent Inspection](docs/future/tooling/agent-inspection.md).

### Fixed

- **No more bogus `mx-window-missing` warnings.** `windowConfig` is optional —
  window defaults come from `morph.config.json`. The unsupported `<morph-window>`
  element is now reported as an unknown tag (`mx-tag`), and the lint cache
  namespace was bumped so old warnings do not survive an upgrade.

## [0.5.1] - 2026-12-15

Patch release for `morphc`; the C++ runtime remains at 0.5.0.

### Fixed

- **Baseline x86-64 prebuilt binaries.** The release workflow now builds the
  shipped Linux and Windows x64 binaries with an explicit baseline x86-64
  target (`RUSTFLAGS=-C target-cpu=x86-64`, plus
  `CFLAGS/CXXFLAGS=-march=x86-64 -mtune=generic` on Linux), preventing
  AVX2/BMI instructions from `ring`'s bundled C code on newer runners. This
  fixes `Illegal instruction` crashes from `morph update` (`--self`,
  `--runtime`) on CPUs without AVX2/BMI1.
- **Update status and lookup failures.** `morph update` no longer prints
  `vunknown` or false "up to date" / update-available notices. Running outside
  a project now reports that no `morph.config.json` was found, failed GitHub
  lookups show the error and manual guidance instead of assuming the current
  version is latest, and `morph update --self` exits non-zero when lookup or
  download fails.
- **Self-update replaces the running binary safely.** `morph update --self`
  now stages the downloaded binary next to the current executable and swaps it
  in with a rename (moving the old binary aside on Windows), instead of copying
  over the running executable. This avoids `Text file busy` errors on Linux.
- **Slow downloads complete.** `morph update --self`, `morph update --runtime`,
  and `morph install` now use a connect timeout plus a 30-minute total timeout
  for release tarballs instead of a 60-second total timeout, avoiding
  `error decoding response body: operation timed out` on slow connections.
- **Release lookups include a full page.** Both morphc and runtime update
  checks read `?per_page=100` releases and pick the highest matching semver
  tag.

## [0.5.0] - 2026-12-15

Morph 0.5.0 is the first release since v0.1.0. It includes 262 commits and is a
substantial upgrade across the compiler, C++ runtime, CSS engine, JavaScript
support, cross-platform APIs, and developer tooling.

> **Upgrading from v0.1.0?** Run `morph update --self`, then
> `morph update --runtime` inside each project. See
> [Upgrading from v0.1](#upgrading-from-v01) for the full sequence and recovery
> steps.

### Highlights

- **Multi-window apps, routes, and page caching.** Window ownership (`parent`,
  `modal`, `role`), `new Window`, `useWindow`, `navigate`, route mounts,
  browser-style `<a href>` navigation, and configurable page caching.
- **A much larger JavaScript/TypeScript surface.** Classes, enums, modules,
  re-exports, destructuring, rest/spread, async/await, `Promise` helpers, Date,
  RegExp, Map/Set, JSON, Math, URL, UTF-16 strings, and browser-aligned edge
  cases.
- **Full CSS Grid.** Explicit and implicit tracks, placement, named areas,
  `minmax()`/`fr`/`auto` sizing, gaps, alignment, keyframes, and hover
  transitions.
- **More of the CSS layout engine.** Flex reverse/wrap variants, `flex-basis`,
  `align-self`, browser-grade positioning, two-axis scrolling, gradients,
  shadows, outlines, typography, and responsive media queries.
- **A production-ready Forge renderer.** Retained layers, scroll shifting,
  damage tracking, and renderer selection in production builds.
- **Lean native builds.** `-Oz`, LTO, subsystem-based feature flags, opt-in
  self-tests, and UPX LZMA compression produce smaller binaries.
- **Better DevTools.** Docked/windowed panels, Elements/Rendering/Logs/Network
  tabs, build controls, and browser-style inspect overlays with box-model
  values and layout flow lines.
- **Cross-platform platform APIs.** `morphStorage`, `morphClipboard`,
  `morphDialog`, `requestAnimationFrame`, native macOS/Windows dialogs, and
  rich-text clipboard support.
- **Version-aware runtime installation.** Runtime sources are pinned by exact
  version, validated with `manifest.json`, cached per project, and upgraded
  with `morph update --runtime`.

### Added

#### Compiler and language

- TypeScript/JavaScript lowering for classes, enums, namespaces, re-exports,
  aliases, destructuring, rest parameters, spread tails, tagged templates,
  `typeof`, `instanceof`, `void`, `delete`, unsigned shifts, and
  `import.meta.env`.
- Native Date, RegExp, Map, Set, Math, JSON, URL, and expanded array/string
  helpers.
- Promise statics, statement-level `fetch().then()`/`.catch()`, trailing timer
  arguments, and browser-style timer/effect ordering.
- `morphStorage`, `morphClipboard`, `morphDialog`, and
  `requestAnimationFrame`.
- Strict import gates for platform APIs, undefined symbols, unsupported
  operators, invalid component children, and unsupported syntax.
- `navigation.cache`, `window.parent`, `window.modal`, `window.role`, and
  `build.upx_flags` configuration options.

#### Layout and CSS

- Full CSS Grid: explicit tracks, implicit tracks, line names, areas,
  `repeat()`, `minmax()`, `fit-content()`, content sizing, placement,
  alignment, gaps, animation, and hover transitions.
- Flex `row-reverse`, `column-reverse`, `wrap-reverse`, `flex-basis`, and
  `align-self`.
- Browser-grade position solving with the full CSS unit set.
- Two-axis scrolling, browser-default page scrolling, overlay scrollbars,
  smooth wheel scrolling, and `scrollbar-*` properties.
- Linear, radial, conic, and repeating gradients, including border-image
  gradients.
- Outset/inset and multi-layer box shadows, outlines, typography, and
  responsive `@media` variants.
- Chrome-parity borders, dotted/dashed arcs, and per-corner border radii.
- Image `src` reloads through `reloadKey`.

#### Platform and UI

- Window registry, per-window frames, route manifests, mount contexts,
  page caching, and window ownership.
- `new Window`, `useWindow`, `navigate`, and `<a href>` navigation.
- `textarea`, `list`, `select`, `label`, `br`, and `hr` elements.
- `morphRef` scroll handles and textarea scrolling.
- Native macOS and Windows dialog backends.
- Rich-text HTML clipboard support.
- Window ownership options: parent, modal, role, close policy, follow, and
  floating behavior.

#### Rendering and developer tools

- Forge mover layers, tile-pool improvements, scroll shifting, retained
  layers, and production renderer selection.
- Dockable DevTools panel (right, bottom, and windowed) with responsive
  layout.
- DevTools Elements, Rendering, Logs, Network, and Build controls.
- Browser-style inspect overlays: margin/border/padding/content rings,
  computed box-model values, `W × H` content size, flex/grid flow lines,
  transform-aware geometry, and a fixed 272×272 box-model diagram.
- Inspect overlay support for CSS transforms, scroll offsets, dark/light
  backgrounds, and grid content-box alignment.

### Changed

- `.morph` layout is now `gen/`, `build/<profile>/`, `bin/<profile>/`, and
  `cache/`. Generated C++ is split into `entry.cpp` and `src/app.cpp`.
- Generated native headers now live under `morph/api.h`, `morph/state.h`, and
  `morph/routes.h`; the generated module root is `app` instead of
  `morph_mods`.
- `morphShared` and `morphEvent` use module-path identity instead of string
  keys.
- `CSS.load(...)` is deprecated; use `import "./file.css"`.
- Release builds default to `-Oz`, LTO, stripping, and no exceptions/RTTI,
  with per-app opt-in exceptions.
- UPX now defaults to LZMA compression.
- `morph doctor` treats GLFW, FreeType, HarfBuzz, OpenGL/X11, and a C++23
  compiler as mandatory.
- Release/codegen fingerprints now include the runtime tree, config, entry,
  imports, routes, local CSS, remote CSS, and TypeScript sources.

### Fixed

- Grid row and column gaps.
- Flex clamp, wrap gap, auto-margin, sticky positioning, and inline layout
  parity with Chrome.
- Dev/build CSS and JavaScript parity, including timers, globals, and
  scheduler behavior.
- Self-referencing timer handles in closures.
- Exact parse errors during `morph check` and dev reload.
- JavaScript semantics for UTF-16 strings, hole-aware arrays, insertion-order
  object keys, and timer/effect ordering.
- Scrollbar drag outside the window, single-fire release, focus handling,
  repeated gradients, nested scissor clipping, and font-weight mapping.
- Grid track overlay alignment with the content box.
- Many additional layout, event, rendering, and codegen regressions covered by
  the expanded conformance/fixture suite.

### Breaking changes and migration

1. **Project layout changed.** Regenerate `.morph/` output and update any
   scripts that referenced the old flat output paths.
2. **Platform APIs require explicit imports.** Replace bare `morphStorage`,
   `morphClipboard`, and `morphDialog` usage with imports from `morph`.
3. **`morphShared`/`morphEvent` string keys were removed.** Use module-path
   identities and the namespaced API.
4. **Native C++ interop changed.** Use the generated `morph/api.h` include
   contract, the `app` module root, and namespace-qualified bindings.
5. **CSS imports changed.** Replace `CSS.load(...)` with
   `import "./file.css"`.
6. **Check/build gates are stricter.** Undefined symbols, missing imports,
   unsupported syntax, missing stylesheets, and invalid inline styles are now
   errors.
7. **Doctor requirements are stricter.** Install GLFW, FreeType, HarfBuzz,
   OpenGL/X11, CMake, pkg-config, make, and g++ 14+/clang++ 17+.
8. **Release build flags changed.** Apps that rely on C++ exceptions or RTTI
   must opt in.
9. **Runtime versions are exact.** A project pinned to `0.1.0` remains on
   `0.1.0`; it is not silently replaced by the new runtime.

### Upgrading from v0.1

```bash
# 1. Upgrade the compiler
morph update --self
# or re-run the installer with a pinned version:
MORPH_VERSION=0.5.0 sh -c 'curl -fsSL https://morph.levizr.com/install.sh | sh'

morph --version   # should report 0.5.0

# 2. Upgrade the project runtime
cd my-app
morph update
morph update --runtime

# 3. Restart dev mode so the runtime hash and logic libraries refresh
morph dev

# 4. Force a clean production rebuild if the fingerprint says "up to date"
rm -f .morph/bin/release/* .morph/cache/*.fingerprint
morph build --no-upx
```

Projects that stay on runtime `0.1.0` continue to work with a deprecation
warning, but they do not receive the new runtime APIs, headers, or renderer
fixes. If a cached runtime is stale or broken:

```bash
rm -rf ~/.morph/cache/runtimes/cpp/v0.1.0
morph install
```

### Release scope

- Commit range: `v0.1.0..v0.5.0`
- 262 commits, 2026-09-14 through 2026-12-15
- 117 features, 67 fixes, 57 documentation changes, 12 tests
- C++ runtime: 196 files changed, 54,459 insertions, 2,392 deletions
- Rust workspace crates published to crates.io: `morph-config`, `morph-parser`,
  `morpher`, `morph-ir`, `morph-codegen`, `morph-build`, `morph-cache`, and
  `morphc`

## [0.1.0] - 2026-09-14

The first Rust-native `morphc` release. It replaced the Python toolchain with a
Rust CLI, introduced the C++ runtime and dev-runtime flow, and shipped the
initial installer, build pipeline, DevTools panel, and runtime version files.

## [0.0.6] - 2026-08-13

### Added
- **Flexbox `flex-wrap`** — multi-line flex layout (Python + C++) with line wrapping, per-line flex-grow/shrink distribution, and `justify-content: space-between` / `space-around` handling across wrapped lines
- **Flex shorthand parsing** — `flex: 1` → `grow: 1 shrink: 1 basis: 0%`, `flex: none` → `0 0 auto`, `flex: auto` → `1 1 auto`; individual `flex-grow` / `flex-shrink` / `flex-basis` properties
- **`display: inline` fix + whitespace preservation** — text nodes default to inline; JSX whitespace-only nodes preserved as a single space for inter-element spacing (no more aggressive stripping); inline measure pass with line-breaking simulation; `estimate_text_width` treats `\n`/`\t`/`\r` as zero-width
- **Z-index + paint order** — `z-index` CSS property with negative / block / inline / auto / positive stacking layers per CSS 2.1 Appendix E; `MorphNode::paintOrder()` drives both rendering order and hit-testing; `MORPH_FEATURE_ZINDEX` gate; Tailwind `z-*` + negative z-index utilities
- **Ancestor-hover rules and transitions** — `AncestorHoverRule` / `AncestorHoverTransition` structs let `.parent:hover .child` rules apply and transition styles on descendants; selector parser gains ancestor-hover syntax; inherited color fixes on `MorphButton` / `MorphText`
- **Compositor thread architecture** — `Compositor` runs the render loop on a dedicated thread that owns the GL context exclusively; main thread handles events/style/layout/paint, flattens a lock-free `RenderFrame` (flat nodes + display-list `DrawOp`s + `AnimationState`s), and atomically swaps frame pointers; compositor interpolates compositor-safe animations (X/Y offset, opacity, bg color, text color, border-radius) at vsync and pushes completion events back through a lock-free SPSC queue; idle waits on `g_framePending` instead of spinning
- **Flash / Forge dual renderers** — `flash` (lightweight direct renderer = previous full-clear path) and `forge` (hybrid retained tile compositor). Production resolves the renderer at compile time (`constexpr` `if`, unselected renderer fully eliminated, zero dead code); dev compiles both (`MORPH_FEATURE_DEV_RENDERER_SWITCH`) and hot-switches at runtime via the DevTools Rendering tab. Config key: `"renderer": "flash" | "forge"`.
- **Forge damage tracking** — `DamageSet` accumulates dirty rectangles from a live prev-frame geometry map (old + new positions for moved nodes), pre-layout paint dirt, running non-geometry compositor animations, and scroll/content-height changes; fullscreen damage forced on first frame, running X/Y compositor anims, or node-count changes; retained FBO surface (`ensureSurface`) with scissored color clears + depth/stencil reset per damage rect; only nodes touching damage re-rastered; full-surface `glBlitFramebuffer` present; idle frames blit only; conservative 1px expansion past rounded-clip boundaries; stale prev-rect pruning
- **Core JavaScript runtime types** — `JsValue` variant type (undefined, null, boolean, number, string, array, object, function) with `typeof_()`, truthiness, JS `==`/`!=` semantics, property/array access, `toString()`, implicit `std::string` coercion, and `std::formatter`; `JsNumber` (int64 / double / big-string variants + arithmetic + `as_int()`/`as_double()`/`as_string()`); `JsString` (toUpperCase, toLowerCase, trim, charAt, indexOf, substring, slice, replace, split + `+` concatenation overloads); `JsArray` (push/pop/index, shared-ptr storage); `JsObject` (map-backed, has/keys/index); `JsBoolean`, `JsUndefined`, `JsNull`
- **TypeScript → C++ compiler** — `TSAstBuilder` builds a TS AST from tree-sitter; `TSToCppTranslator` emits C++ with automatic `#include` detection; new `morph translate <file.ts>` CLI command outputs `.cpp`. Supports: variable declarations, functions + arrow functions, classes & interfaces (inheritance, `super`, `this`, constructors, methods, property definitions), `if`/`while`/`for`/`do-while`/`switch`/`try-catch`/`throw`, template literals, ternary/sequence/update/assignment expressions, array/object literals, `new`, member access, `await`, TS type annotations (`int`, `int32/64`, `uint*`, `float`, `double`, `bool`, `string`, `number`, `boolean`, `any`, generics, unions, contextual `MouseEvent`→`MorphEvent*`, `Element`→`MorphNode*`, `Promise`→`auto`); state-variable awareness for event handlers; every project template ships a `node_modules/morph` TypeScript module with `.d.ts` definitions (`morphState`, `morphEffect`, `CSS.load`, `WindowConfig`, global `JSX` namespace) for editor autocomplete
- **Reactivity system** — `Signal<T>` with thread-local `EffectContext` auto-subscription (reads during an effect subscribe automatically), mutex-guarded subscriber lists, `notify_all()`; `create_effect()`, `run_pending_effects()`, `destroy_all_effects()`, effect cleanup functions; `fmt_double()` renders `8` / `2.5` / `Error` (never `nan`/`inf`); `str()` overloads for reactive text
- **`morphState` / `morphEffect`** — compiler-level support: `const [get, set] = morphState(0)` maps to a `Signal` getter/setter pair with typed init detection (bool/string/double/int); `morphEffect(fn, deps)` becomes `morph::create_effect` with auto-subscription (empty deps → run once)
- **Coroutine task scheduler** — `morph::Task` (eager coroutine, `suspend_never` start, `suspend_always` final, scheduler-owned frame), `co_await next_frame` resumes on the next `process_tasks()` tick, `schedule_coroutine()`, and JS-compatible `setTimeout` / `setInterval` / `clearTimeout` timers
- **Async HTTP `fetch()`** — `morph::net` namespace: `await fetch(url)` runs a blocking HTTP GET on a worker thread and resumes the awaiting coroutine; `Response` mirrors the JS API (`status`, `headers`, `ok()`, `text()`); `morph::Result<T>` promise-like coroutine return type rethrows exceptions from `await_resume`; errors surface as JS `Error` objects with `.name`/`.message`; URL parsing with default ports, custom ports, and path handling
- **Dev-mode `logic.so`** — component JS logic is compiled to a content-hash-addressed shared library (`logic.<hash>.so`) loaded via `dlopen`; `morph_logic_init`/`morph_logic_cleanup`/`morph_logic_rewire` symbols let hot reload re-wire signals/effects in place (file-scope signal statics and effect signatures survive tree swaps); `NodeRegistry` + `SignalStore` keep node/state references across reloads; stale `.so` cleanup keeps the last 3
- **Dev file watcher hardening** — `_wait_settle()` waits for file content to stop changing (editors truncate-then-rewrite); content-hash skip for unchanged files; retry-once on mid-write parse failure; spinner + real-time stdout/stderr streaming with buffered output during rebuilds
- **`morph doctor` overhaul** — checks OS info, toolchain (Python 3.10+, g++ C++23, cmake, make, pkg-config), graphics (GLFW, OpenGL, X11), text (FreeType, HarfBuzz); per-package-manager install maps (apt/dnf/pacman/zypper/apk/brew/winget/choco) with `-y` auto-install; `-v` for detailed version info
- **`morph build --static`** — statically links GLFW/FreeType/HarfBuzz into a single self-contained binary (needs the `.a` dev archives); `--output` directory override
- **DevTools Logs tab** — thread-safe ring buffer (`dev_log.h`) of `info`/`ok`/`warn`/`error` entries with relative timestamps; clear button
- **DevTools Network tab** — request log of every `fetch()` call: summary (total / ok / err / bytes), per-request status dot + code, method, URL, duration, body size; pending requests live-update; detail view with GENERAL / RESPONSE HEADERS / REQUEST HEADERS / BODY preview cards; raw request head captured from the actual socket; 100-entry ring buffer with thread-safe snapshot for the UI thread
- **Docked DevTools panel** — the panel occupies the right side of the window; app layout is constrained to the remaining content area (`contentWidth()` accounts for the docked strip) so the panel never covers app elements; drag-resize handle; clamped minimum content width
- **Examples** — `examples/calculator` (reactive-state calculator with typed functions and conditional JSX) and `examples/ipchecker` (async `fetch` to `api.ipify.org` with loading/error states)
- **`input` element** — `MorphInput` widget (`runtime/ui/input.h`) with the `MORPH_FEATURE_INPUT` gate
- **PyPI publishing workflow** — GitHub Actions release workflow (`.github/workflows/python-publish.yml`) builds the sdist/wheel and publishes `levizr-morph` to PyPI via trusted publishing on every GitHub release
- **`tree-sitter-typescript`** — JS/TSX parsing swapped from `tree-sitter-javascript` to `tree-sitter-typescript` (TS grammar, superset of JS) so `.mx` / `.tsx` files parse with full TypeScript syntax
- **CSS transition build-mode fix** — `cmd_build.py` `_deser_node()` now passes `transition_duration` and `transition_easing` when reconstructing IRNode objects from the JSON pipeline output. Previously these fields were silently dropped, causing build mode to always produce zero-duration (no transition) nodes even when CSS `transition` was specified.

### Fixed
- **Stencil buffer management** — border-radius clipping stencil state now managed correctly across frames in `GLRenderer` (ancestor-hover work)
- **Inherited color on hover** — `MorphButton` / `MorphText` respect parent-inherited `color` styles during hover/transition (text color walks the parent chain)
- **Logic `.so` load/unload** — dev runtime verifies a genuinely-unloaded library via `dlopen(..., RTLD_NOLOAD)` before proceeding; retries `dlclose`
- **`JsNumber` display** — `fmt_double()` strips trailing zeros and prints `"Error"` for non-finite values instead of leaking `nan`/`inf` into the UI

### Known Issues
- **Forge renderer (in progress at 0.0.6)** — the `forge` retained-FBO renderer shipped beta with known issues around damage-rect edges, scroll-shift, and some compositor-animation paths; those have since been fixed (see `docs/future/rendering/forge-tile-pool.md`). **Flash remains the recommended/default renderer; forge is opt-in.** Forge can be toggled live in dev from the DevTools Rendering tab for testing.

### Changed
- **Code structure refactor** — `runtime/core/node.cpp` split into `node/node.cpp`, `layout.cpp`, `style.cpp`, `events.cpp`, `flatten.cpp`, `paint_order.cpp`; widget classes extracted to `runtime/ui/` (`rect.h`, `text.h`, `button.h`, `image.h`, `input.h`, `radius.h`, `viewport_node.h`, `viewport_driver.h`); `glad.c` moved under `runtime/vendor/glad/`; shared shader sources relocated to `runtime/shaders/`
- **Text rendering & styling** — `morph_text.h` uses effective font size/weight (`_effFontSize()`, `_effFontWeight()`) for alignment, `wrapParagraph`, and `contentWidth`; center/right alignment calculations fixed
- **IR deserializer** — parses ancestor-hover rules, active styles, reactive style maps, and node registry references from JSON IR
- **Selector engine** — `morph/style/selector.py` supports descendant, child (`>`), adjacent (`+`), sibling (`~`) combinators, tag/class/id/universal compounds, `:pseudo`, specificity computation, and ancestor-hover syntax
- **Renderer dispatch** — `commitFrame`/`renderFrame` branch on `activeRenderMode()`; production uses `constexpr` mode (no runtime branch), dev uses a relaxed atomic read for the live toggle
- **Window compositor integration** — `MorphWindow` gains `startCompositor()`/`stopCompositor()`, `commitFrame()`, `renderFrame()`, `drawFrameNodes(damageClip)`, and `RepaintHookFn` (`g_repaintHook`) for DevTools repaint highlighting
- **Default `<body>` margin → padding** — `_UA_DEFAULTS["body"]` switched from `margin: 8px` to `padding: 8px`. In browsers the margin creates white gaps around the window edges because the body background doesn't paint into margin space. Since Morph has zero backward-compat constraints, padding is the better default: the body background fills edge-to-edge, and internal spacing still works. Users can override with any CSS rule (e.g. `body { margin: 8px; padding: 0; }`).
- **Window clear color matches body** — `MorphWindow::render()` now reads `m_root->style.bgColor` and sets `glClearColor` before each `clear()` call, falling back to `(1,1,1,1)` when the body is transparent. Eliminates the color-mismatch glitch visible during window resize.

### How CSS Transitions Work
Transitions animate style changes when `:hover` activates. Configured via standard CSS on any element:

```css
.card {
  transition: all 0.3s ease-in-out;
}
/* or individually: */
.swatch {
  transition-duration: 0.2s;
  transition-timing-function: ease;
}
```

**Pipeline:**
1. Python IR builder parses `transition`, `transition-duration`, `transition-timing-function` from CSS merged cascade and stores them as `IRNode.transition_duration` / `transition_easing`.
2. In dev mode, the C++ deserializer reads these fields from JSON IR and sets `m_transitionDuration` / `m_transitionEasing` on the node.
3. In build mode, the C++ codegen emits `node->m_transitionDuration = 0.2f;` / `node->m_transitionEasing = Easing::EaseInOut;` for each node.
4. At runtime, `onHover()` allocates a `HoverTransition` struct (heap pointer `m_hoverTransition`, null when idle) capturing current style as start and the target (`hoverStyle` on enter, `m_baseStyle` on leave).
5. `updateHoverTransition(dt)` runs each frame: advances `elapsed`, applies easing function, calls `interpolateStyles(startStyle, targetStyle, t, &out)`.
6. `interpolateStyles()` lerps all numeric/color properties (`bgColor`, `color`, `margin`, `padding`, `border`, `borderRadius`, `fontSize`, `gap`, `width`/`height`, position offsets, scrollbar props). String/bool properties (`display`, `position`, `flexDirection`, `fontWeight`, `overflow`, `textAlign`, `boxSizing`, `borderStyle`, `cursor`, `marginAuto`) snap to target immediately. Width/height lerp only when both start and target are explicit (≥ 0).
7. `HoverTransition` is deleted on completion. Mid-transition direction changes (hover leave during entry) capture current interpolated style as new start for smooth reversal.
8. Easing: `Easing::Linear`, `EaseIn`, `EaseOut`, `EaseInOut` (extensible enum). Duration 0 disables transitions (backward-compatible snap behavior).

Key design decisions:
- Heap-allocated `HoverTransition` only during active transition — zero memory overhead when idle.
- Transitions run per-node: parent and child can transition independently.
- String/display properties snap instantly because changing layout mode mid-animation produces undefined intermediate states.
- `updateHoverTransition()` runs before `updateAnimations()` in `update()` — explicit animations win if both target the same property.

## [0.0.5] - 2026-05-27
### Changed
- Restructured project layout for PyPI: runtime/, templates/, bin/ moved into morph/ package
- Source-hash based auto-rebuild for dev runtime binary on source change
- Modernized dev mode logs with per-step timing (parse, walk, build IR, layout, serialize)
- Auto-exit dev mode when GLFW window is closed
- Suppressed GLFW stderr noise from dev runtime
- Updated CLI commands (dev, doctor) for better UX and diagnostics
- `MorphNode::layout()` now clears `LayoutDirty`/`StyleDirty` at end — prevents redundant re-layout from `layoutIfNeeded` on nodes already positioned by parent (flex, inline, absolute)

### Added
- morph doctor: system dependency checks (FreeType, X11, GLFW, bundled vendor files)
- .devrt_source_hash tracking for incremental dev runtime rebuilds
- MANIFEST.in for proper PyPI package data inclusion
- Package metadata: readme, license, project URLs
- **CSS transition support** — `transition-duration` / `transition-timing-function` CSS properties and `transition` shorthand; `HoverTransition` system on `MorphNode` with start/target style interpolation; `interpolateStyles()` lerps all numeric/color properties (bgColor, color, margin, padding, border, borderRadius, fontSize, gap, width/height, etc.) while snapping string properties (display, position, flex-direction, etc.) instantly; Easing enum with Linear, EaseIn, EaseOut, EaseInOut; configurable per-element via CSS transition properties; 4 easing functions with extensible enum for future additions
- **Dirty incremental rendering system** — `DirtyFlag` enum (LayoutDirty, StyleDirty, PaintDirty, ScrollDirty, SubtreeDirty); `markDirty()` propagates flags up the tree for correct ancestor invalidation; `layoutIfNeeded()` only processes dirty/subtree-dirty nodes, skipping clean ones; `recordPaintTree()` selectively re-records display lists only for paint-dirty nodes; `executeDisplayList()` replays cached `m_displayList` for all nodes each frame; compile-time `MORPH_FEATURE_DIRTY_RENDERING` gate auto-enabled when scroll, hover, event, or cursor features are detected
- **`DirtyStats` struct** — tracks `layoutCount`, `paintCount`, `fullTreeCount`, `skippedCount` per frame for diagnostics
- **DevTools Rendering tab** — new second tab (F12, tabs: Elements / Rendering) showing frame number, total nodes, layout count/skipped/percentage, repainted count/cache hit, layout/paint savings percentages with green/red color coding
- **CSS `:hover` pseudo-class support** — class-based hover rules from CSS files `.className:hover` resolved at runtime; snap-style swap on mouse enter/leave with `hoverStyle` pointer and `m_baseStyle` snapshot for restoration; supports color, background-color, margin, padding, border, border-radius, font-size, gap, justify-content, align-items, width, height
- **`m_computedMargin[4]`** — separate field on `MorphNode` stores resolved margin values after each `layout()` call, keeping `style.margin[]` declared values intact for flex positioning code; used by DevTools inspector overlay + panel for correct display

### Fixed
- CMake output path for dev runtime binary after project restructure
- setuptools PEP 639 metadata compatibility (pinned setuptools <70)
- **Inspector margin panel showing 0** — root cause was `layoutIfNeeded` calling a third `layout()` on children with `parentW = childW = 204px` (child's own width instead of container width), causing auto-margin resolution with zero available horizontal space; fixed by clearing dirty flags at end of `layout()`

## [0.0.4] - 2026-05-26
### Added
- **DevTools panel** — Press `F12` to toggle; element inspect via `F2` or click button; box-model overlay with non-overlapping colored rings (margin/orange, border/yellow, padding/green, content/blue)
- **Element info panel** — Shows tag name badge, size, position, margin/padding (T/R/B/L), display, overflow, box-sizing, color/background with hex swatches, font-size, font-weight, text-align
- **Color swatches** — Small colored squares next to color and background values; opaque colors shown as hex (`#334155`), semi-transparent as `rgba(R,G,B,A)`
- **Mouse callback support** — Click "Inspect Element" button to toggle inspect mode
- **`MorphNode::type` field** — Stores element tag name ("div", "button", etc.) displayed in DevTools badge
- **`<img>` tag support** — Full image pipeline: `ImageNode` with lazy texture load, intrinsic aspect-ratio layout, `stb_image` decoder (PNG, JPEG, WebP, GIF, BMP, TGA, PSD, HDR, PNM, PIC), per-texture-ID batched rendering (unlimited images), `border-radius` stencil clipping on images
- **Image texture cache** — Shared GPU textures keyed by `src` path, zero duplicate memory
- **`width`/`height` HTML attributes on `<img>`** — Converted to CSS with correct cascade priority (inline > attributes > Tailwind > CSS rules > UA defaults)
- **`border` CSS shorthand** — `border: "2px solid #fff"` expanded to individual `border-width`/`border-style`/`border-color` in `builder.py`
- **Global border ring batch** — Borders now render via a separate `m_borderBatch` (flushed last, on top of everything). SDF shader supports `borderOnly` mode: renders just the ring (no fill) with proper rounded inner/outer corners. Every element (`div`, `button`, `img`, etc.) uses the same `drawBorderRing` path for consistent rendering.
- **`drawBorderRing` API** — New method on `Renderer` base class; takes position, radius, border-width, border-color. Used by `RectNode`, `ButtonNode`, and `ImageNode`.
- **Border on `<img/>`** — Images now get borders via the global SDF ring pipeline, not widget-specific quad hacks. Border ring is on top of the image texture (correct z-order).

### Fixed
- **Empty div rendering** — Auto-height formula initialized `maxBottom = 0` instead of `cy`; empty divs with padding had zero height. Fixed at `runtime/core/node.cpp:124`.
- **Overlay color blending** — Changed from overlapping filled quads to non-overlapping rings, each box fills only its exclusive area with no alpha bleed
- **DevTools panel layout** — Consistent 2-column alignment (label at `px+14`, value at `px+85`); swatch at far right; no text/swatch overlap
- **Radius clamp in shader** — `border-radius > 100px` caused no rendering due to SDF degeneration; clamped to `[0.001, 100.0]` in the SDF shader to prevent artifacts

## [0.0.3] - 2026-05-26

### Added
- **`morph_devrt` binary** — Pre-compiled C++ dev mode renderer at `morph/bin/morph_devrt`; GLFW window + Unix socket IPC + hot reload
- **Dev mode auto-build** — `morph dev` builds `morph_devrt` via CMake when binary is missing
- **Unix socket server** — `DevSocket` in C++ accepts IR JSON from Python side, swaps node tree without restarting window
- **JSON DOM parser** — Minimal recursive-descent JSON parser for dev runtime (`runtime/dev/json_parser.h`)
- **IR deserializer** — JSON → `MorphNode` tree with full style inheritance cascade (`runtime/dev/ir_deserializer.h`)
- **Hot reload** — Node tree swaps mid-frame; `glfwPollEvents()` loop checks socket between frames
- **Window config hot reload** — `MorphWindow::setTitle()` and `setSize()` methods; title updates on save
- **Box-sizing support** — `box-sizing: content-box` / `border-box` CSS property in layout engine
- **Border rendering** — `border-width`, `border-color`, `border-style` with SDF-based shader drawing
- **`position` property** — Parsing and codegen for `position`, `left`, `right`, `top`, `bottom`
- **Style inheritance in dev mode** — Deserializer applies `color`, `font-size`, `font-weight`, `text-align` cascade matching codegen output, ensuring pixel-identical dev/build rendering

### Fixed
- **Style inheritance in dev deserializer** — Raw IR values now resolve against parent style (color, font-size, font-weight, text-align), matching codegen in `node_emitter.py`
- **Height not reflecting in dev window** — Width/height from IR were parsed but never applied to GLFW window; fixed via `setSize()` (title only in hot reload to preserve dev flow)

### Changed
- **Dev socket protocol** — Null-terminated JSON messages over Unix domain socket at `/tmp/morph_dev.sock`
- **Dev mode pipeline** — `cmd_dev.py` launches `morph_devrt` subprocess, connects IPC client, sends IR on file change
- **`.mx` file watch** — Watcher now detects `.mx` changes; path resolved from `config.entry` instead of hardcoded `src/`

## [0.0.2] - 2026-05-22

### Added
- **cursor support** — `cursor: pointer` (hand) and `cursor: text` (I-beam) via GLFW standard cursors; `hitTest()` on `MorphNode` for deep node lookup under cursor
- **`textAlign` support** — `text-align: left|center|right` parsed, inherited, emitted; `TextNode` draw centers text within container width
- **`maxWidth` support** — `max-width` CSS property constrains child width in layout; affects text wrapping
- **Individual margin/padding sides** — `margin-top`, `margin-right`, `margin-bottom`, `margin-left`, `padding-top`, `padding-right`, `padding-left`, `padding-bottom` all parsed and merged into main margin/padding tuples
- **Flexbox content-based sizing** — `contentWidth()` virtual method on `MorphNode` for measuring intrinsic width; non-stretch flex children (`center`, `flex-end`) shrink to content size
- **Viewport culling** — children outside visible scroll area are skipped during draw and event dispatch; `overflow: auto/scroll` containers without explicit height clamp to parent height

### Fixed
- **`TextAlign::Center` rendering** — broken formula `penX -= totalW * 0.5f` centered on left edge, causing text to hang outside containers; now computed in `morph_text.h` using `x + (w - tw) * 0.5`
- **Flexbox row margin bug** — was using `mt+mb` (vertical margins) instead of `ml+mr` for total main size, preventing `justifyContent` from ever triggering
- **Flexbox child re-layout dimensions** — rows now pass `childMain` (content width) as parent width for re-layout (was using child's height)
- **`justifyContent`/`alignItems` on auto-sized containers** — guarded with `mainSize > totalMain + gapTotal` / `crossSize > crossDim` to prevent negative offsets
- **Spurious `flexDirection` on text nodes** — only emit `flexDirection` when `display == "flex"`
- **Scroll handling in dispatchEvent** — scroll/wheel only handled when cursor within container bounds; not-in-bounds falls through to children for nested scroll containers
- **Scrollbar Click/MouseDown conflict** — scrollbar consumes both events to prevent button onClick firing behind scrollbar
- **Feature guard `#define` placement** — was after `#include` in template, causing all `#ifdef` guards to fail silently; moved before includes

### Changed
- **Scroll offset system** — replaced mutable `child->y -= scrollY` hack with `Renderer::pushScrollOffset`/`popScrollOffset` stack; all draw calls automatically apply accumulated scroll offset
- **Two-pass flexbox layout** — pass 1 measures children at temp `(0,0)`, pass 2 re-calls `layout()` at final position so grandchildren correctly repositioned after `justifyContent`/`alignItems` adjustments
- **`drawRoundedRect` clamps radius** to `min(w,h)*0.5` to prevent SDF artifacts from values exceeding half-dimension
- **Binary size reduced ~19%** — template app from 137KB to 111KB (with all features) due to `-ffunction-sections -fdata-sections -Wl,--gc-sections`

### Infrastructure
- Feature-based conditional compilation — `FeatureSet` scans IR for `text`, `button`, `scroll`, `radius`, `bold`, `position`, `flex` and emits `#define MORPH_FEATURE_*` guards
- Dead code elimination via linker GC; FreeType only linked when `needs_freetype()` is true
- All runtime headers guard FreeType, scroll dispatch, `drawRoundedRect`, text shaders with `#ifdef MORPH_FEATURE_*`
