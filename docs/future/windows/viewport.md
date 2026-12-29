# `<viewport>` + `<canvas>` — Custom Drawing

**Status:** implemented (driver + texture forms, Morph OpenGL and
sokol GLCORE parity backend) · **Priority:** high · **Depends on:**
[Graphics APIs](../rendering/graphics-apis.md) (backend-neutral texture path)

> **Note:** This is a future plan, not a commitment. The syntax and API shown
> here are proposals — they can be completely different when actually
> implemented. Supersedes the scaffold notes below where they disagree
> (the old table referenced the Python-era codebase and a driver
> signature the node never implemented).

## The split

Two elements, one shared device per window (no per-viewport contexts —
context switches are expensive and resource sharing would break window
isolation):

- **`<viewport>`** — the C++ escape hatch. One tag, two binding forms
  (exactly one of `driver` or `texture` per element):

  - **`driver={MyDriver}`** (recommended default) — the node owns one
    driver-class instance per element; the instance owns its state and
    its output texture. This is the form the original design described.
  - **`texture={handle}`** — the node is a passive display surface. Your
    native code owns the texture handle and keeps feeding it pixels
    (camera, video decoder, shared-memory feed from another process, a
    third-party engine's readback — any API, any process). Morph only
    ever sees RGBA bytes.

  Both forms are composited as a textured quad into the UI (stable under
  damage tracking and Forge tiles — inline drawing would break
  batching), and both work on every graphics backend: Morph's own
  OpenGL and the sokol backends alike. See
  [Graphics APIs](../rendering/graphics-apis.md) for the backend/fallback design;
  [ownership](#who-handles-a-viewport) below for how the two forms
  differ.

- **`<canvas>`** — retained 2D commands from `.mx` (`fillRect`, `arc`,
  `drawImage`, text). Records into the node; the renderer executes.
  Repaint reuses dirty flags — no new loop. No raw-context escape hatch
  (breaks the retained model and context isolation — rejected the way
  suspend/resume was rejected for the page cache: tax the cold path,
  never the hot one).

## Who handles a viewport

The binding prop declares the handler:

```
<viewport driver={PlotDriver} .../>   →  node OWNS one PlotDriver instance,
                                          which owns its state + its texture

<viewport texture={camTex} .../>      →  node just DISPLAYS a texture,
                                          YOUR native code owns and feeds it
```

Each `driver={...}` element gets its **own instance** (codegen emits
`new ViewportNode(new PlotDriver())` per element) — its own state, its
own `params`, its own output texture. Nothing is shared unless the
class deliberately uses a `static`. Lifecycle per instance: `onInit`
at mount → `onUpdate`/`onDraw` while ticked or invalidated → `onResize`
on layout change → destructor at unmount destroys its texture/GL
objects.

**Events: driver class methods and JSX props work side by side.** The
hook set mirrors the node event surface: pointer, keyboard, scroll, and
lifecycle events are delivered to the driver instance that owns the
scene. JSX event props on the same `<viewport>` element (`onMouseDown`,
`onMouseUp`, `onClick`, `onScroll`, …) are **also allowed and fire for
the same event** — you can `console.log("clicked")` in JSX while the
driver's `onMouseDown` does physics in C++. Both run: the driver method
first (it receives the full `ViewportContext`), then the JSX prop (for
app-level reactions — logging, state updates, calling imported native
functions). The driver can swallow an event by setting `ctx.handled =
true`; the JSX prop is then skipped. When a new event is added to
nodes, a matching `onX(…, ViewportContext&)` hook is added to
`MorphViewportDriver` (default no-op) and the same prop works on
`<viewport>` — every driver can override it immediately without
breaking existing drivers. `ctx` is always the last argument so future
arguments can grow in front of it without breaking overrides. JSX props
also carry `params` (read-only configuration).

```tsx
<viewport driver={SquaresDriver} width={800} height={600}
          onMouseDown={() => console.log("pressed")} />

<viewport driver={PlotDriver} width={600} height={400} color="#ff0000" showGrid={true} />
```

## C++ syntax (all directions)

### Driver form

**Define** — a driver class in a co-located `.cpp` (compiled via the
existing `cpp_sources` config / direct import), one include:

```cpp
// src/plot_view.cpp
#include "morph/api.h"
#include "morph/viewport_driver.h"

struct PlotDriver : MorphViewportDriver {
    std::vector<float> points;                      // ordinary C++ state
    app::viewport::TextureHandle tex = 0;           // owned by THIS instance

    void onInit(ViewportContext& ctx) override {
        tex = app::viewport::createTexture(ctx.w, ctx.h);
    }

    void onDraw(ViewportContext& ctx) override {
        // Produce pixels however you like (own engine, sim, decoder…)
        // then hand Morph the bytes. Morph uploads them in the
        // background — the active backend (own OpenGL or sokol) is
        // invisible here.
        app::viewport::uploadPixels(tex, pixels.data(), (size_t)ctx.w * 4);
    }

    void onResize(int w, int h, ViewportContext& ctx) override {
        app::viewport::destroyTexture(tex);
        tex = app::viewport::createTexture(w, h);
    }

    void onMouseDown(int btn, ViewportContext& ctx) override {
        if (nearPoint(ctx.mouseX, ctx.mouseY)) dragging = true;
    }
};
```

The full hook surface (all default no-ops except `onDraw`):

```cpp
class MorphViewportDriver {
public:
    virtual ~MorphViewportDriver() = default;

    // lifecycle
    virtual void onInit(ViewportContext& ctx) {}               // mount: create resources
    virtual void onResize(int w, int h, ViewportContext& ctx) {}
    virtual void onUpdate(float dt, ViewportContext& ctx) {}   // per-frame tick (physics, sim)
    virtual void onDraw(ViewportContext& ctx) = 0;             // dirty frame: emit draws

    // input — mirrors the node event surface
    virtual void onMouseDown(int btn, ViewportContext& ctx) {}
    virtual void onMouseMove(float localX, float localY, ViewportContext& ctx) {}
    virtual void onMouseUp(int btn, ViewportContext& ctx) {}
    virtual void onMouseEnter(ViewportContext& ctx) {}
    virtual void onMouseLeave(ViewportContext& ctx) {}
    virtual void onScroll(float delta, ViewportContext& ctx) {}
    virtual void onKeyDown(int key, ViewportContext& ctx) {}
    virtual void onKeyUp(int key, ViewportContext& ctx) {}
};
```

Only `onDraw` is mandatory. Override only what you need. Input rules:
**implicit pointer capture** — `onMouseDown` inside the rect captures
pointer delivery for this driver until `onMouseUp`, so moves and the
release keep arriving even when the cursor leaves the rect (dragging
never "falls off"); `ctx.mouseX/mouseY` stay viewport-local and valid
during a capture. A viewport takes keyboard focus on click, so
`onKeyDown`/`onKeyUp` follow focus. `ctx.requestRedraw()` marks the
viewport dirty for the next frame; call it again from `onUpdate` to
keep animating. `onUpdate` runs before `onDraw` on ticked frames —
advance your simulation there, draw the result in `onDraw`.

`ViewportContext` carries `x/y/w/h`, `deltaTime`, viewport-local
`mouseX/mouseY`, `hovered`/`captured`/`focused`, a read-only `params`
view (see below), and its `texture` handle. Drivers render *work*
(their own entities, physics, clamping rules) however they like; the
viewport is a screen, not a physics boundary: the runtime clips all
recorded drawing to the viewport rect (`overflow: hidden`), but
whether entities may leave the rect is the driver's own logic.

**Drawing model (record-at-commit):** `onDraw` runs on the commit
thread during paint record and *records* ops (`ctx.fillRect`,
`ctx.fillTexture`) — no GL calls. The presenter rasters them on Morph
OpenGL or a sokol backend, so the same driver source runs unchanged on
both. Pixel-producing drivers upload RGBA bytes into `ctx.texture`
instead; the node composites the texture. (The original raw-FBO escape
hatch is not offered: with a presenter-owned context it cannot be made
sound, and the record/upload paths cover scenes and feeds alike.)
Drivers destroy their textures in their destructor (runs on
unmount/window close — no leaks by construction).

**One viewport owns its whole scene.** Entities, physics, and input
live inside the one driver instance — two draggable squares colliding
with each other are one `onUpdate` AABB resolve, not cross-node
coordination. Simple cases use the built-in 2D helpers
(`ctx.fillRect`, `ctx.fillTexture` — Morph's own SDF shaders compiled
per backend); real engines use the full pipeline path
(`beginPass`/`setPipeline`/`drawIndexed` over `app::graphics::*`
resource handles). See the [native API](#native-texture-api-appviewport)
rules and [Graphics APIs](../rendering/graphics-apis.md).

```cpp
struct SquaresDriver : MorphViewportDriver {
    struct Body { float x, y, w = 120, h = 120, vx = 0, vy = 0; };
    Body bodies[2] = {{120, 120}, {420, 220}};
    int drag = -1; float grabX = 0, grabY = 0;

    void onMouseDown(int, ViewportContext& ctx) override {
        for (int i = 1; i >= 0; --i)                       // top-most first
            if (inBox(bodies[i], ctx.mouseX, ctx.mouseY)) {
                drag = i; grabX = ctx.mouseX - bodies[i].x; grabY = ctx.mouseY - bodies[i].y;
                return;                                     // captured until onMouseUp
            }
    }
    void onMouseMove(float, float, ViewportContext& ctx) override {
        if (drag < 0) return;
        bodies[drag].x = ctx.mouseX - grabX;
        bodies[drag].y = ctx.mouseY - grabY;
        resolveCollisions(bodies[0], bodies[1]);          // push the other one out
        ctx.requestRedraw();
    }
    void onMouseUp(int, ViewportContext&) override { drag = -1; }

    void onUpdate(float dt, ViewportContext& ctx) override {
        integrate(bodies, dt);                            // momentum, gravity, bounce
        resolveCollisions(bodies[0], bodies[1]);
    }
    void onDraw(ViewportContext& ctx) override {
        ctx.fillRect(0, 0, ctx.w, ctx.h, 0x14171fff);     // background
        for (auto& b : bodies) ctx.fillRect(b.x, b.y, b.w, b.h, 0x5aa9ffff);
    }
};
```

**Bind** — import the class, not string props. Two viewports importing
the same class get two instances with different params:

```tsx
import { PlotDriver } from './plot_view.cpp'

export default function App() {
  return (
    <body>
      <viewport driver={PlotDriver} width={600} height={400} id="chart1" color="#ff0000" />
      <viewport driver={PlotDriver} width={600} height={400} id="chart2" color="#0000ff" />
    </body>
  )
}
```

Typo-proof at build (unknown export = today's import error), no new
machinery. Tag `viewport` (lowercase, route-style).

**Control, JSX → driver** — plain props become per-frame params
(UI-speed configuration; per-frame data lives in C++):

```tsx
<viewport driver={PlotDriver} width={600} height={400} color="#ff0000" showGrid={true} />
```

```cpp
std::string color = ctx.params.get("color").as_string();  // read-only, never parsed
```

### Texture form

**Create + feed** — native code (premain, effect, timer, worker…)
creates the texture and keeps uploading. Handles are opaque integers
from Morph's registry; the active backend is resolved inside Morph.

```cpp
#include "morph/api.h"

static app::viewport::TextureHandle cam1 = 0;   // created once, cached

int cameraTexture() {                            // imported into .mx below
    if (!cam1) cam1 = app::viewport::createTexture(1280, 720);
    return (int)cam1;
}

void feedCameraFrame() {                         // camera / pipe / decoder…
    auto rgba = grabNextFrame();
    app::viewport::uploadPixels(cameraTexture(), rgba.data(), 1280 * 4);
}
```

**Cross the handle into `.mx`** — handles are created in C++, so the
value crosses once through an existing interop path (never per frame —
uploads stay native-side):

- **Imported getter** (least machinery): the function above is imported
  and called in the prop expression —
  `<viewport texture={cameraTexture()} ... />`. Creation is lazy and
  cached in C++.
- **State written once**: a `morphState(0)` local (0 = "no texture
  yet") set from an effect with an imported factory, or directly from
  native code via the generated `app::<ns>::set...` wrappers in
  `morph/api.h` / `morph/state.h` (the same crossing `app::windows::*`
  uses). Two cameras = two state vars / two factory functions.

```tsx
import { cameraTexture } from './camera.cpp'

<viewport texture={cameraTexture()} width={1280} height={720} id="camera" fit="contain" />
```

**Props (texture form)** — known set only; unknown props are lint
errors (same closed-set discipline as window members):

| Prop | Meaning |
|---|---|
| `texture` | handle integer (from a getter call or state) |
| `width` / `height` | layout box; CSS `style` size overrides them |
| `id` | address for `app::viewport::*` control |
| `fit` | `stretch` (default) \| `contain` \| `cover` letterboxing |

The texture form is passive: pointer/keyboard input rides the normal
Morph node events like any element. Rich viewport-local input
(coordinates, capture semantics) stays the driver form's job.

### Control (both forms)

**Control, C++ → viewport** — push state, request redraw (no immediate
blocking draws — drawing happens on the compositor's frame):

```cpp
app::viewport::invalidate(wid, "chart1");        // mark dirty → onDraw next frame
app::viewport::setVisible(wid, "chart1", false); // skip draw, keep state
```

For the texture form, `uploadPixels` itself bumps the texture
generation and dirties just the viewport rect — no JSX re-render and
no explicit invalidate needed per frame.

**Control, viewport → app** — results travel on the existing event
channels (no new bus):

```cpp
morph::channel("app::events::pointPicked").emit(JsValue(pickedIndex));
```

```tsx
morphEvent("pointPicked", (i) => setSelected(i))
```

## Native texture API (`app::viewport::*`)

```cpp
#include "morph/api.h"

namespace app::viewport {
using TextureHandle = int64_t;                 // opaque, backend-free
TextureHandle createTexture(int w, int h);     // RGBA8
bool uploadPixels(TextureHandle, const void* rgba, size_t strideBytes);
bool uploadPixelsSub(TextureHandle, int x, int y, int w, int h,
                     const void* rgba, size_t strideBytes);
void destroyTexture(TextureHandle);
void invalidate(WID wid, const char* id);
void setVisible(WID wid, const char* id, bool visible);
}
```

Rules:

- The registry maps a handle to a `GLuint` (Morph OpenGL) or an
  `sg_image` (sokol) behind the scenes — user code never sees backend
  types. Stale/destroyed handles fail safe (draw nothing, upload
  returns `false`) instead of corrupting another texture.
- v1 thread rule: uploads run on the render/main thread (typically
  from `onDraw`, an effect, or a timer callback). Off-thread uploads
  queue into a staging copy applied at frame start (later phase).
- Optional zero-copy: `wrapNativeTexture(...)` accepts a native
  texture (GL/Metal/D3D11/WebGPU) **only** when it matches the active
  backend; otherwise returns 0. Never required — the byte path is the
  contract. Cross-API GPU texture import is not offered.
- Flash and Forge alike: viewport rects are never retained-layer or
  tile citizens. A texture generation bump (or driver invalidate)
  damages exactly the viewport rect; recorded driver ops composite
  above the retained surface, clipped to the viewport rect.

## Implementation state

| Layer | State |
|---|---|
| `MorphViewportDriver` + `ViewportContext` | ✅ Shipped (`runtime/cpp/viewport/viewport_driver.h`, canonical; `ui/` copies forward to it). Full hook surface incl. `onUpdate`, `onMouseUp/Enter/Leave`, `onKeyUp`; `ctx.handled` swallows JSX props |
| `ViewportNode` | ✅ Shipped — builds the context (rect, dt, mouse/focus/capture), records driver ops at commit time clipped to the viewport rect, composites `ctx.texture` for pixel drivers |
| IR / codegen / linter / feature gate | ✅ Shipped — `viewport` tag, open driver-param props (literal + reactive), exactly-one-of driver/texture validation, `MORPH_FEATURE_VIEWPORT` (+ hover tracking) gates the TUs |
| Input routing | ✅ Shipped — normal hit-test + existing mouse-capture machinery; driver hooks first, JSX props alongside; viewport takes keyboard focus on click |
| `app::viewport::*` + texture registry | ✅ Shipped — per-renderer resolve (GL deferred records / sokol images), generation-bumped uploads, `invalidate`/`setVisible` control. Same user source runs on `["opengl"]` and `["glcore",…]` by config change alone (verified) |

Remaining: `<canvas>` retained-2D track (shapes + text first, images
second, hit-regions third) — separate from this element.
