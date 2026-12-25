# C++ / JSX Interop

Import user C++ functions directly into your JSX code. No FFI, no bindings — the C++ is compiled into the same binary.

One include gives native code everything: `#include "morph/api.h"`. That header is generated per project under `.morph/gen/include/morph/` and is the **entire** native contract — you never read the generated C++ (`entry.cpp` / `src/app.cpp`).

## Basic Usage

Create a `.cpp` file and import its functions:

```tsx
// src/App.mx
import { doubleIt, area } from './native.cpp'
```

```cpp
// src/native.cpp
int doubleIt(int x) {
    return x * 2;
}

double area(double w, double h) {
    return w * h;
}
```

```tsx
<button onClick={() => setCount(doubleIt(count))}>Double it</button>
```

## How It Works

1. Morph detects `import { fn } from './file.cpp'` in your `.mx` file
2. The user `.cpp` file is `#included` into the generated application translation unit (`.morph/gen/src/app.cpp`)
3. Functions are callable directly from JSX event handlers
4. `morph/api.h` is generated with signal/channel definitions plus thin wrappers, so C++ can read/write state, emit events, and address tagged instances

Import paths resolve against the importing `.mx` file's directory first,
then the project root — so `src/components/Clock.mx` can reach shared
native code either as `../../cpp/clock/clock.cpp` or as `cpp/clock/clock.cpp`.

## Generated Headers

User C++ includes one header: `morph/api.h`. Three headers are generated per project under `.morph/gen/include/morph/`, split by ownership:

- **`state.h`** — window state and its accessors: `extern __st_*` signal declarations plus the `morphState` wrappers (`app::<ns>::count()` / `app::<ns>::setCount(v)`). The entry module's own state lives at `app::app::`.
- **`api.h`** — module bindings native code can discover: shared-store accessors, event channels + `emit_`/`notify_` wrappers, `MID_*` constants with indexed `setCount(mid, v)`/`count(mid)` accessors, and module function/var/class declarations.
- **`routes.h`** — `app::routes::k*` constants for every route, used with `app::windows::open(...)`.

`state.h` includes `api.h`, and the generated application translation unit includes both — user C++ never includes `state.h` directly and never reads `.morph/gen/entry.cpp` or `.morph/gen/src/app.cpp`. The flat names `morph_api.h`, `morph_routes.h`, and `_morph_state.h` are forwarding shims for older projects; new code should include the canonical `morph/` paths.

Generated code spells references absolute (`::app::cartstore::...`): inside namespace blocks a leading `app::` would resolve through `app::app`. Your own C++ at global scope can write plain `app::...`; use the `::app::` form if you nest code in your own namespaces.

### Styling from C++

Style keyword fields are scoped enums, not strings — assign enum literals from native code:

```cpp
node->style.display = CSS::Display::Flex;
node->style.position = CSS::Position::Absolute;
node->style.overflow = CSS::Overflow::Auto;
node->style.textAlign = CSS::TextAlign::Center;
node->style.fontWeight = CSS::FontWeight::Bold;
node->type = NodeType::Button;
```

A string assignment (`node->style.display = "flex"`) fails at compile time pointing at the line. Parse helpers (`CSS::parseDisplay(...)`, `parseNodeType(...)`, … — one per keyword property) exist for string input; `toString(...)` prints back on debug paths. Text measurement and drawing take `CSS::FontWeight` directly.

### Dev mode (`morph dev`)

`morph dev` regenerates `morph/api.h` and `morph/state.h` on **every rebuild** — same namespaces and wrapper names as `morph build`, bound to dev-TU definitions (string-registry channels, TU-local signals) instead of static ones. They are written to both `.morph/cache/morph/` (what the dev logic TU compiles against) and `.morph/gen/include/morph/` (the stable IDE path), so bodies may differ from a build depending on which flow ran last — declarations never do. Flat shims stay in `.morph/cache/morph_api.h` and `.morph/gen/include/morph_api.h`.

Point your IDE at `.morph/gen/include/` for suggestions: it stays fresh without ever running `morph build`.

Full parity in dev: the dev TU includes user C++ after all generated definitions, so native code sees module classes, vars, and functions directly, and `morph/api.h` carries the re-export aliases. Event channels stay string-registry-based under the hood (same call syntax).

## Decision Tree

| Need | Route | Code |
|---|---|---|
| Read shared state | `<binding>()` wrapper | `app::cartstore::cart()` |
| Write shared state | `<setter>(v)` + optional `notify_<event>()` | `setCart(0); notify_cartChanged();` |
| Emit event | `emit_<name>(payload)` or `evt_<name>().emit(...)` | `emit_cartChanged(JsObject{{"cart", cart()}});` |
| Call a TS/TSX function | Defining module's namespace (never the importer's) | `app::utility::loadData()` |
| Call a re-exported function | Re-exporting namespace (via `using`-alias) | `app::mid::loadData()` |
| Read another component's local | **Don't.** Emit an event; let that component reset its own local | `evt_resetEvent().emit({});` / `resetEvent.on(() => setCount(0))` |
| C++ produces a value for a local | Return it; the TSX handler writes its own local | `int compute();` / `<button onClick={() => setCount(compute())}>` |
| **Native initiates a write to a specific instance** | Tag `<Comp mid="tag" />`; use the `MID_TAG` constant | `setCount(MID_HERO, 0)` |
| Pure compute | Plain function, zero plumbing, always | `int doubleIt(int x) { return x * 2; }` |
| Feed a `<viewport>` texture | Create/upload via `app::viewport::*`; import a getter fn once | `app::viewport::uploadPixels(tex, rgba, w * 4);` |

## Calling TS / TSX Bindings from C++

Every binding lives in its defining file's namespace — find it in `morph/api.h` via the mapping comments:

```cpp
#include "morph/api.h"

int loadFromNative() {
    return app::utility::loadData();   // defined in utility.ts
}

int viaReexport() {
    return app::mid::loadData();       // mid.ts re-exports utility.ts
}

void makeUser() {
    app::models::User u("hero");       // defined in models.ts
}
```

Rules: import any exported binding (`import { loadData } from './utility.ts'`, default or named) and call it bare in JSX — the compiler rewrites to the defining namespace. Unknown or ambiguous imports are hard errors. Same-name definitions in different files coexist; each keeps its own namespace.

## Shared State (`morphShared`)

```tsx
// src/CartStore.mx
export const [cart, setCart] = morphShared<number>(0)
```

```cpp
#include "morph/api.h"

void resetCartNative() {
    app::cartstore::setCart(0);           // wrapper → shared_cart().set(0)
    app::cartstore::notify_cartChanged(); // wrapper → evt_cartChanged().emit({})
}

int getCartNative() {
    return app::cartstore::cart();        // wrapper → shared_cart().get()
}
```

Namespaces are human-computable from file paths: `CartStore.mx` next to the entry → `app::cartstore`; `src/components/shop/ShopStore.mx` → `app::components::shop::shopstore`. Wrapper names match the JSX bindings exactly.

## Events (`morphEvent`)

```tsx
// src/CartStore.mx
export const cartChanged = morphEvent<{ cart: number }>()
```

```cpp
// Emit from anywhere (thread-safe; listeners run on the emitter's thread):
app::cartstore::emit_cartChanged(JsObject{{"cart", app::cartstore::cart()}});

// Or the channel directly:
app::cartstore::evt_cartChanged().emit(JsObject{{"cart", 3}});
```

Zero string lookup: each event is one static `Channel` in its module namespace. Subscribe from JSX with `cartChanged.on(...)` — user C++ never subscribes (generated code owns subscriptions).

## Specific Instances (`mid`)

Tag the instances native code may address — untagged instances stay purely local (no overhead, no access):

```tsx
<Counter mid="hero" />
<Counter />
```

```cpp
void resetHeroCounter() {
    app::counter::setCount(app::counter::MID_HERO, 0);
}

int heroCountNative() {
    return app::counter::count(app::counter::MID_HERO);
}
```

Rules: `mid` is a string literal (`mid="hero"`, never `mid={x}`), letters-only (`[a-zA-Z]`, any case), unique per component type (case-insensitive), reserved (never a prop), and rejected inside `.map()` item templates. `mid` exists only at component reuse sites — never inside a component definition, never on native elements (frontend identity is `id`; the two coexist: `<Comp id="card" mid="hero" />`). Unknown indexes are silent no-ops (switch dispatch, bounds-safe by construction).

`morph/api.h` carries a mapping comment per constant (`// <Counter mid="hero"> (App.mx:5:7)`), and deleting a tagged component breaks native compilation loudly — the UI contract changing forces native code to follow.

## Windows (`app::windows::*`)

Drive windows from `native.cpp` with no JS round-trip — tray icons, global hotkeys, C++-initiated flows. Same integers JSX lowers to: route ids in, window ids out.

```cpp
#include "morph/api.h"

// RID in, WID out — open with app defaults
WID wid = app::windows::open(app::routes::kSettings);

// With overrides (any subset; the rest falls back like `new Window`):
WID login = app::windows::open(app::routes::kAuthLogin, {
    .width = 400, .height = 320,
    .title = "Sign in",
    .id = "login-a",              // addressable: useWindow("login-a")
    .data = JsObject{{"userId", 42}},
    .parent = mainWid,            // owner WID (kInvalidWid = independent)
    .modal = true,                // blocks other closes; needs valid parent
    .role = 2,                    // 0 default, 1 dialog, 2 popup (hints only)
});

app::windows::navigate(wid, app::routes::kAuthLogin);  // false if closed
app::windows::close(wid);          // safe no-op, returns whether it closed
app::windows::show(wid);
app::windows::hide(wid);
app::windows::set_title(wid, "New Title");
std::string t = app::windows::title(wid);   // "" when missing
bool gone = app::windows::closed(wid);      // true when missing
app::windows::on_close(wid, [] { /* fires for X-button too */ });
```

Rules:

- **C++ always addresses a WID explicitly.** There is no C++ `useWindow()` with no argument — a component's "current window" is compile-time context that doesn't cross the FFI. If native code needs the invoker's window, JS passes the WID in.
- `data` crosses over as `JsObject` — the same object `new Window(route, { data })` would carry.
- `on_close` takes a `std::function<void()>`; handles resolve by WID at fire time, so a closed window's callback never dangles.
- Missing windows read safe (`closed` → `true`, `title` → `""`, `navigate` → `false`, `close` → `false`).

## Viewports (`app::viewport::*`) — planned

> Planned with the multi-backend graphics work — see
> [Graphics APIs](../future/rendering/graphics-apis.md) and
> [Viewport](../future/windows/viewport.md). Nothing below exists yet;
> the shape follows the `app::windows::*` pattern above.

Feed a `<viewport>` with pixels from any producer — your own engine,
a camera, a decoder, shared memory from a separate process. You hand
Morph RGBA bytes; Morph uploads and composites them on the active
backend (Morph's own OpenGL or a sokol backend), so your code never
names a graphics API:

```cpp
#include "morph/api.h"

static app::viewport::TextureHandle cam1 = 0;   // created once, cached

int cameraTexture() {                            // imported getter (see below)
    if (!cam1) cam1 = app::viewport::createTexture(1280, 720);
    return (int)cam1;
}

void feedCameraFrame() {                         // producer: any source
    auto rgba = grabNextFrame();
    app::viewport::uploadPixels(cameraTexture(), rgba.data(), 1280 * 4);
}
```

The handle is created in C++, so it crosses into `.mx` **once** —
never per frame:

- **Imported getter:** `import { cameraTexture } from './camera.cpp'`,
  then `<viewport texture={cameraTexture()} width={1280} height={720} id="camera" />`.
- **State written once:** a `morphState(0)` local set from an effect via
  an imported factory, or directly from native code via the generated
  `app::<ns>::set...` wrappers. `0` means "no texture yet" — the
  viewport draws nothing until a real handle lands.

Control follows the docs' per-viewport addressing (same `id` as the JSX
`id` prop), and results travel back on the usual event channels:

```cpp
app::viewport::invalidate(wid, "camera");          // redraw next frame
app::viewport::setVisible(wid, "camera", false);   // hide, keep state
morph::channel("app::events::pointPicked").emit(JsValue(pickedIndex));
```

Rules: uploads run on the render/main thread in v1 (off-thread uploads
queue into a staging copy later); destroyed/stale handles fail safe;
only bytes cross — an optional zero-copy `wrapNativeTexture` exists
solely for textures matching the active backend.

Prefer the **driver form** when the producing code belongs to the
viewport itself — `<viewport driver={PlotDriver} ... />` gives each
element its own C++ driver instance, which owns its texture internally
and needs no handle in `.mx` at all. Use `texture={...}` when the
producer lives outside any driver (separate process, global feed).

**Driver events are class methods — and JSX props work alongside.**
The driver hook set mirrors the node event surface, so input goes
straight to the instance that owns the scene. JSX event props on the
same element (`onMouseDown`, `onClick`, …) also fire for the same event
— e.g. `console.log("clicked")` in JSX while the driver does physics in
C++. Driver method first, then the JSX prop unless the driver sets
`ctx.handled = true`. Any future node event ships with a matching no-op
hook you can override:

```cpp
struct SquaresDriver : MorphViewportDriver {
    void onInit(ViewportContext& ctx) override { /* create resources */ }
    void onUpdate(float dt, ViewportContext& ctx) override { /* physics step */ }
    void onDraw(ViewportContext& ctx) override { /* emit draws */ }  // the only required hook
    void onMouseDown(int btn, ViewportContext& ctx) override { /* implicit capture starts */ }
    void onMouseMove(float x, float y, ViewportContext& ctx) override {}
    void onMouseUp(int btn, ViewportContext& ctx) override { /* capture ends */ }
    void onResize(int w, int h, ViewportContext& ctx) override {}
    void onScroll(float delta, ViewportContext& ctx) override {}
    void onKeyDown(int key, ViewportContext& ctx) override {}
};
```

Pointer capture is implicit: press inside the viewport and this driver
receives moves + release even outside the rect, until `onMouseUp`.
`ctx.requestRedraw()` schedules the next frame; call it from `onUpdate`
to keep animating. Full contract (capture/focus rules, `params`, the
two-squares worked example): [Viewport](../future/windows/viewport.md).

## C++ → JSX State (any thread)

`set...()` wrappers are mutex-protected; effects re-run on the main loop.
Every call is namespace-qualified — the entry module's own state lives at
`app::app::` (entry `App.mx` → namespace `app` under root `app::`):

```cpp
void runAsync(int start) {
    app::app::setStatus("working...");
    std::thread([start]() {
        std::this_thread::sleep_for(std::chrono::milliseconds(60));
        app::app::setCount(start + 100);
        app::app::setStatus("done");
    }).detach();
}
```

## C++ → JSX Function Calls

```tsx
// src/App.mx
function jsxHelper(x: int): int {
  return x * 10 + 1
}
```

```cpp
// Declared in the generated headers; defined in the generated TU.
int callJsxFromCpp(int x) {
    return app::app::jsxHelper(x);
}
```

## Clipboard

Native code (and `<input>` copy/paste) uses the clipboard API from `runtime/cpp/core/clipboard.h`:

```cpp
#include "clipboard.h"

void copyGreeting() {
    morph::setClipboard("Hello from Morph");
}

std::string paste = morph::getClipboard();

// Rich text: HTML plus a derived plain-text companion.
morph::setClipboardHtml("<p>Hello <b>world</b></p>");
std::string html = morph::getClipboardHtml();
bool rich = morph::hasClipboardHtml();
```

The backend is installed by `window.cpp` when the first window is created. Platform code lives in `clipboard_native_linux.h` (X11 selection owner on its own connection/thread, Wayland `wl_data_source`), `clipboard_macos.mm` (`NSPasteboard`), and `clipboard_native_windows.h` (`CF_HTML`/`CF_UNICODETEXT`). `clipboard_html.h` holds the shared HTML-to-text conversion.

## Configuration

Set build options for your C++ imports in `morph.config.json`:

```json
{
  "native": {
    "include_dirs": ["libs/include"],
    "library_dirs": ["libs/lib"],
    "libraries": ["png", "z"],
    "cflags": ["-O3"],
    "ldflags": []
  }
}
```

See [Configuration](../getting-started/configuration.md) for all options.

## Verifying (`--morph-self-test`)

Every build embeds headless runtime assertions (shared roundtrips, event delivery, `mid` indexed writes). Run without a display:

```sh
./.morph/bin/release/<app> --morph-self-test
# [morph-self-test] 11 checks, 0 failures
```

The [runtime self-test script](../../tests/runtime/run-selftests.sh) rebuilds the fixtures and runs this automatically.

## Example

```tsx
import { morphState } from 'morph'
import { doubleIt, area, runAsync, resetCartNative } from './native.cpp'
import { cart } from './CartStore.mx'
import Counter from './Counter.mx'
import "./style.css"

export const windowConfig = { title: "Interop", width: 640, height: 400 }

export default function App() {
  const [count, setCount] = morphState(0)
  const [status, setStatus] = morphState("idle")

  function addToCart() { /* shared store lives in CartStore.mx */ }

  return (
    <body>
      <div>Count: {count}</div>
      <button onClick={() => setCount(doubleIt(count))}>Double it</button>
      <button onClick={() => runAsync(count)}>Run async</button>
      <div>{status}</div>
      <div>Cart: {cart}</div>
      <Counter mid="hero" />
      <Counter />
    </body>
  )
}
```

See the [native-interop fixture](../../tests/runtime/app/native-interop/src/App.mx) for a complete working example.
