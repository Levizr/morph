# Multiple Graphics APIs — sokol backends + Morph's own OpenGL

**Status:** future · **Priority:** high

> **Note:** This is a future plan, not a commitment. The syntax and API shown
> here are proposals — they can be completely different when actually
> implemented.

Morph renders through **OpenGL 3.3** today, via Morph's own `GLRenderer`.
The future is **multiple graphics backends in one binary, chosen by a
config fallback chain**:

- **`opengl`** — Morph's own OpenGL implementation (`GLRenderer`), unchanged.
  Selecting only OpenGL compiles exactly today's renderer path — no sokol
  translation unit, no new defines, no behavior change.
- **`metal` / `directx11` / `webgpu` / `vulkan`** — provided by **sokol_gfx**
  (one sokol backend per binary, compile-time selected), with Morph-written
  per-platform glue on top.

Flash/Forge (the rendering *strategy* axis, `renderer` config) and the
graphics *backend* axis are independent: `flash`/`forge` keep working
exactly as today on the OpenGL backend.

## Why sokol

sokol_gfx is a single-header, zlib-licensed C wrapper over OpenGL 3.3 /
GLES3, Metal, D3D11, WebGPU, and (experimental) Vulkan. Facts that shape
the design:

- **Exactly one sokol backend per binary.** The backend is a compile-time
  define and every backend exports the same `sg_*` symbols. Multi-backend
  fallback therefore lives in Morph's layer: one binary combines Morph's
  own OpenGL implementation + at most one sokol backend (the first sokol
  entry in the chain supported on the target OS).
- **sokol creates no windows or contexts.** `sokol_app.h` is single-window;
  Morph is multi-window GLFW. Morph writes its own glue: `GLFW_NO_API`
  windows for sokol backends, `sg_environment` + one swapchain view per
  window from GLFW native handles (NSWindow/CAMetalLayer, HWND, X11/Wayland
  surface). OpenGL windows keep today's GL hints and context creation.
- **Shaders** cross-compile with `sokol-shdc` (GLSL → GL/HLSL/MSL/WGSL).
  Morph needs a handful of simple UI shaders (solid/SDF quad, textured
  quad, text). Whether shdc binaries ship in the toolchain or generated
  headers are committed per sokol pin is an open decision (see below).
- **License:** zlib/libpng (Andre Weissflog). Permissive: modify and
  redistribute freely, keep the notice, and plainly mark any altered
  source. Policy: vendor a **pristine pinned** sokol; all Morph
  customization lives in Morph's own `gfx/` wrapper code. Editing sokol
  itself is a last resort and, if ever needed, lands as a small marked
  patch listed in `vendor/sokol/PATCHES.md`.
- **Floors are old on purpose:** GL 3.3 core, D3D11 feature level 11_0,
  baseline Metal, ES 3.0/WebGL2. Every current GPU driver runs these
  unchanged (APIs are backward-compatible); the floors cover essentially
  all hardware from ~2012+. Vulkan in sokol targets 1.3 and is
  experimental; WebGPU is a living spec (Chrome/Edge/Firefox/Safari by
  late 2026, with remaining Firefox gaps on Linux/Intel Mac).

## Selection (config)

```jsonc
// morph.config.json — unset "graphics" means ["opengl"] (today's build path)
"graphics": { "fallback": ["directx11", "opengl"] }  // Windows app
"graphics": { "fallback": ["metal", "opengl"] }      // macOS app
"graphics": { "fallback": ["opengl"] }               // Morph's own OpenGL only
"graphics": { "fallback": ["auto"] }                 // macOS→[metal,opengl],
                                                     // Windows→[directx11,opengl],
                                                     // Linux→[opengl]
```

- Names: `opengl` (Morph own), `metal`, `directx11`, `webgpu`, `vulkan`
  (sokol), `auto`. `d3d11` is accepted as an alias of `directx11`.
- Validation mirrors the `renderer` key: unknown/duplicate entries warn
  and drop; an entry unavailable on the target OS warns and skips at
  build time; an empty resolved chain is a hard error.
- The sokol backend compiled in is the first chain entry that is a sokol
  backend supported on the target OS. Morph's own OpenGL is compiled
  whenever `opengl` appears anywhere in the chain — so
  `["opengl", "directx11"]` tries OpenGL first and sokol simply rides
  along unused (documented binary-size cost).
- **Runtime resolution happens once, before the first window** (sokol's
  device is process-global). The first entry that successfully creates
  its surface + device wins for the app's lifetime; the choice is logged
  once (`graphics backend: directx11 (sokol)`). If sokol init fails
  mid-probe, the `GLFW_NO_API` window is destroyed and creation retries
  with GL hints — the user sees nothing. All windows in a process use
  the same backend.
- Window management is backend-independent: GLFW still owns every window,
  so placement APIs (maximize/minimize/fullscreen/…), focus, and input
  routing are unchanged on every backend. Resize recreates the sokol
  swapchain view (OpenGL path untouched).

## What maps where

| Chain name | Implementation | API floor | Platforms |
|---|---|---|---|
| `opengl` | Morph's own `GLRenderer` | OpenGL 3.3 core | all |
| `metal` | sokol_gfx | baseline Metal | macOS |
| `directx11` | sokol_gfx | D3D11 FL 11_0 | Windows |
| `webgpu` | sokol_gfx | WebGPU core | web first (native deferred) |
| `vulkan` | sokol_gfx (experimental) | Vulkan 1.3 | Linux/Windows |

Layout (Phase 1 landed the `gfx/` + `vendor/sokol/` parts; window wiring
is Phase 2):

```
runtime/cpp/
├── render/gl_renderer.*        # Morph's own OpenGL — untouched
├── renderers/flash|forge/      # strategy axis — untouched on OpenGL
├── gfx/                        # NEW: sokol integration
│   ├── sokol_renderer.*        # Renderer implementation over sokol_gfx
│   ├── sokol_present.cpp       # swapchain passes + present (flash-style)
│   ├── texture_registry.*      # Morph texture handles (see Viewport)
│   └── glue_metal.mm           # NSWindow/CAMetalLayer surface glue
└── vendor/sokol/               # pinned pristine sokol_gfx.h + LICENSE
```

`crates/morph-config` gains the `graphics` field; `feature_set` maps it
to `MORPH_GFX_SOKOL` + the backend define (the forge-feature pattern);
`morph-build` gates the sokol TUs and per-backend link libraries
(Metal frameworks, `d3d11`/`dxgi`) on that define. With `graphics`
unset, the compile/link line is identical to today.

## Renderer strategy on sokol backends

- **v1 sokol = flash-style full redraw** through a `SokolRenderer`
  implementing the existing `Renderer` interface. Flash and Forge on the
  OpenGL backend are byte-for-byte the current code paths.
- **Forge-on-sokol shipped (F1):** forge commits plan damage exactly as
  on GL (the commit path is GL-free planning); present rasterizes into a
  retained sokol surface image (fullscreen clear or per-damage-rect
  scissor passes replacing the GL stencil mask) and blits it to the
  window pass. Verified on GLCORE (pixel-compared vs GL forge), Vulkan
  (Lavapipe) and D3D11 (Wine+DXVK, cross-built app). F1 limits: no
  mover-layer capture and no scroll-shift blits yet (shifts fall back
  to full-container damage, mirroring the GL missing-scratch path);
  the layer pool stays GL-only and untouched on this path. TilePool
  was already backend-neutral bookkeeping.
- **WebGPU does not by itself ship web apps.** sokol_gfx removes the
  *graphics* blocker; a web target still needs an Emscripten platform
  layer replacing GLFW (windowing/input/filesystem/timers). That is a
  separate project: WebGL2 (`SOKOL_GLES3`) first, WebGPU second
  (`--use-port=emdawnwebgpu`).

## `<viewport>` on every backend

`<viewport>` (see [Viewport](../windows/viewport.md)) sits *above* this
layer: Morph's own texture API (`app::viewport::createTexture` /
`uploadPixels` / …) resolves through a backend-neutral registry —
`GLuint` on Morph's OpenGL, `sg_image` on sokol. Users generate pixels
with any API, in any process; only RGBA bytes (or, optionally, a wrapped
same-backend texture) cross into Morph. Swapping the graphics chain
rebuilds the app on another backend with **zero user-source changes**.

The driver form goes further: one viewport owns its whole scene (input,
physics, drawing) in one C++ driver instance. Events are methods of
that class (`onMouseDown`, `onMouseMove`, `onMouseUp`, `onUpdate`, … —
the hook set mirrors the node event surface, so future node events
arrive as new no-op hooks), and JSX event props on the same element
also fire alongside them. Drawing goes through a Morph-owned
graphics wrapper: built-in 2D helpers (`ctx.fillRect`) for simple
content, and full control (`ctx.beginPass`, pipelines, buffers,
shaders — cross-compiled with sokol-shdc) for real engines. Resource
handles are Morph-owned integers resolved per backend underneath, so
driver code is identical on Morph's OpenGL and on sokol.

## Phases (each with an exit gate)

0. **Spike** (throwaway, not merged): multiple sokol swapchains on one
   device — 2+ windows, resize, present (Metal first, D3D11 next).
   *Gate: multi-window + resize clean, or the design changes.*
1. **Config + build plumbing, zero behavior change:** ✅ **Done.**
   `graphics.fallback` config with validation/resolution
   (`morph-config::GraphicsConfig`), feature defines
   (`MORPH_GFX_SOKOL` + per-backend), TU gating (sokol TUs enter the
   compile line only when a sokol backend is selected), vendored pinned
   sokol (`runtime/cpp/vendor/sokol/`, commit `5dbd803`), backend link
   libraries gated the same way, and the Morph `gfx/` layer
   (`SokolRenderer` skeleton over sokol_gfx: lifecycle + batched
   solid/textured quads, not yet window-wired).
   *Trace-free gate verified:* an app built with `["opengl"]` (the
   default) compiles/links exactly as before — `strings`/`nm`/`ldd` on
   the binary show zero sokol artifacts; flipping the chain to
   `["vulkan","opengl"]` compiles the sokol TUs, links libvulkan, and
   logs the compiled backend at window creation, with window rendering
   still Morph OpenGL.
2. **SokolRenderer parity** on sokol's OpenGL backend (Linux dev harness,
   internal only): ✅ **Done for the GLCORE parity backend.** Select
   `"glcore"` (alias `"sokol-opengl"`) as chain head — windows present
   through `SokolRenderer` on the shared GLFW GL context via the
   render-thread presenter (job kind 3, exactly like flash; forge-on-
   sokol logs an explicit fallback to flash-on-sokol). Text mirrors
   GLRenderer's FreeType advances,
   font-natural `lineHeightPx`, and per-glyph rounding; gradients are
   strip approximations; shadows are layered rounded rects (no blur
   SDF yet); rounded corners are polygon fans (no SDF AA yet).
   Screenshot diff vs Morph OpenGL on a probe app (text/cards/gradient/
   shadow/scroll): mean abs diff 0.77/255 per channel — interior, text,
   borders, and gradient sample-match; remaining diffs concentrate in
   shadow falloff and corner AA. Re-verified after the render-thread
   presenter + deferred-upload rework: OpenGL-only binaries still carry
   zero sokol trace, and glcore presents cleanly (sokol validation +
   GL-error drain + `sg_reset_state_cache` for the shared context).
   The sokol present now runs on the presenter thread (kind 3) like
   flash — main-thread commit coordination (suspension gate, frame-
   buffer backpressure) is shared, not bypassed.
3. **Native backends:** ✅ **Glue landed for all three** (`runtime/cpp/gfx/
   glue_vulkan.cpp`, `glue_metal.mm`, `glue_d3d11.cpp` behind
   `native_surface.h`): process device + per-window swapchain surfaces,
   `GLFW_NO_API` windows, acquire/present wired through the presenter
   (job kind 3 shared with GLCORE). Renderer code unchanged except
   deferred texture records (thread-safe create at record, materialize
   at present) and generated SPIR-V shaders for Vulkan.
   **Vulkan verified end-to-end on this machine** (Lavapipe software
   device): correct pixels, validation-clean except a benign
   bufferDeviceAddress note. Key requirements discovered: descriptor
   buffers + synchronization2 + dynamic rendering features must be
   *queried and enabled* (clean OpenGL fallback when absent); the
   swapchain format must match the environment default (probed from
   the first surface); acquire signals `present_complete`, sokol's
   submit waits it and signals `render_finished`, present waits that.
   **D3D11 verified under Wine 10 + DXVK** (this machine's Intel HD 2000
   caps OpenGL at 3.3, so WineD3D cannot offer FL 11.0; DXVK→Lavapipe
   was used instead): glue device/swapchain/clear/present and a full
   sokol triangle with Morph's exact HLSL solid pipeline both produced
   exact pixels; the BGRA8 backbuffer declared as RGBA8 is harmless in
   practice (sokol renders into the provided RTV, DXGI presents by
   texture format). The spike caught two real glue bugs, both fixed:
   `createNativeEnvironment` was defined with 2 params in the D3D11 and
   Metal TUs (an overload the 3-arg caller never links), and swapchain
   factory acquisition now uses canonical `CreateDXGIFactory1` instead
   of walking device→adapter→parent. Metal glue shares the signature
   fix but remains **uncompiled/unverified** (no macOS host) — first
   run there is bring-up. Spike harness lives in
   `temp/mingw-spike/spike/` (gitignored; LLVM-MinGW cross build +
   DXVK DLLs in the Wine prefix, overrides `d3d11=n;dxgi=n`).
   **Full Morph app cross-builds for Windows** (`MORPH_BUILD_TARGET=windows`
   + `MORPH_GPP=<mingw-clang++>` or `MORPH_TOOLCHAIN_BIN=...`, with
   `--static`): morph-build/morph-config resolve chains and link lines
   for the *target*, static_deps cross-builds GLFW/FreeType(/HarfBuzz)
   via generated CMake toolchain (incl. windres) / Meson cross files,
   and the link static-links libc++ + unwind (the trailing
   `-Wl,-Bdynamic` around archives otherwise flips both to DLLs).
   Verified end-to-end: a real Morph app cross-built here runs under
   Wine+DXVK on the directx11 chain with correct pixels (text
   pixel-identical to the native build). Bugs this surfaced, all fixed:
   sokol's D3D11 std140 upload transposes mat4 uniforms (upload the
   transpose on D3D11 only — identity-proj spikes hide it); GLRenderer
   FreeType now lazy-inits (native backends never run its GL init);
   `str(long long)` overload collapses with `str(int64_t)` under LLP64;
   `vector<JsValue>` used before complete in `js_array.h`; `localtime_r`
   → `localtime_s` on Windows; D3D11/Metal glue needed
   `GLFW_EXPOSE_NATIVE_*` + `glfw3.h` before `glfw3native.h`. Cross
   exes are console-subsystem (Morph `main()`), imports limited to
   Windows system DLLs. Native WebGPU remains deferred.
4. **`<viewport>`** end-to-end (driver + texture forms) on both the
   OpenGL and sokol paths. ✅ **Done (GLCORE parity backend):** driver
   form records ops at commit time (`ctx.fillRect`/`fillTexture`) or
   uploads pixels into `ctx.texture`; texture form displays registry
   textures with fit modes; input = driver class methods with JSX props
   alongside, implicit pointer capture, keyboard focus on click. Same
   user source verified on `["opengl"]` and `["glcore","opengl"]` by
   config change alone (screenshots match). *Gate met.*
5. **Forge-on-sokol** ✅ **F1 done:** retained surface over sokol
   passes (damage scissor instead of stencil; mover capture + scroll
   shifts are the remaining F2/F3 fast paths, falling back to damage
   repaints). *Gate met on GLCORE/Vulkan/D3D11 screenshots.*
6. **Web** (separate project): Emscripten platform layer. *Gate: a
   Morph app running in a browser via WebGL2.*

## Current state

| Building block | State |
|---|---|
| Morph's own OpenGL renderer (`flash`/`forge`) | ✅ Shipped |
| `graphics` fallback-chain config | ✅ Phase 1 done: parse/resolve/validate + build gating (`morph-config`, feature defines, morph-build TU/lib gating). Runtime selection arrives with the renderer wiring below |
| sokol vendoring + `SokolRenderer` | ✅ Vendored pinned pristine (`5dbd803`); `SokolRenderer` in `runtime/cpp/gfx/` (batched solid/textured quads, FreeType text mirroring GLRenderer, gradient strips, layered shadows) — presents windows when a sokol backend heads the chain; flash full-redraw + forge retained-surface presents both work on GLCORE/Vulkan/D3D11 |
| Metal / D3D11 / WebGPU / Vulkan backends | ⚠️ Glue shipped for Metal/D3D11/Vulkan; **Vulkan verified** (Lavapipe), **D3D11 verified under Wine+DXVK incl. a full cross-built Morph app** (`MORPH_BUILD_TARGET=windows`), Metal uncompiled/unverified pending a macOS run; WebGPU deferred |
| `<viewport>` texture registry | ✅ Shipped (see Viewport doc) — driver + texture forms on Morph OpenGL and sokol GLCORE |

## Open decisions

- **Shader toolchain:** vendor `sokol-shdc` binaries per platform
  (generated at `morph build` time) vs commit generated headers per
  sokol pin. Recommendation: vendored shdc.
- **sokol pin policy:** pinned pristine commit; upgrades re-run the
  parity suite. Edits to sokol itself only as documented patches.
- **Dev-mode backend switching:** dev builds may compile both Morph
  OpenGL and the sokol backend and switch at startup probe time;
  production resolves the chain the same way (first success wins).
