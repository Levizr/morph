# Native Modules: `Menu` / `Tray` / `Dialog` / `Notification`

**Status:** future · **Priority:** medium · **Depends on:** [Window API](../windows/api.md)

> **Note:** This is a future plan, not a commitment. The syntax and API shown here are proposals — they can be completely different when actually implemented.

The first wave of native OS modules after the Window API pattern is proven. Each follows the same convention: config-object constructor (if instantiable), hand-written `.d.ts`, works both imperatively and (where relevant) via file conventions.

## The module set

### `Menu`
Instantiable class — an app menu bar and/or context menus.

```ts
const fileMenu = new Menu({ title: "File", items: [
  { label: "Open", onClick: () => openFile() },
  { label: "Quit", onClick: () => App.quit() }
]})

// context menus attach to elements:
<div onContextMenu={() => fileMenu.showAt(mouseX, mouseY)}>…</div>
```

### `Tray`
Usually a singleton (static class) — system tray icon + menu. Revisit if multi-tray is ever needed.

```ts
Tray.setIcon("./assets/icon.png")
Tray.setMenu([{ label: "Show", onClick: () => mainWin.show() }])
```

### `Dialog`

**Shipped in [Part 6D](../../future/javascript/coverage.md#6d--native-dialogs) as `morphDialog`** — a `'morph'` runtime export with synchronous `showOpen`/`showSave`/`showMessage`/`showConfirm`/`showPrompt` methods, native Linux (`zenity`), macOS (AppKit), and Windows (Win32) backends, and a documented headless fallback. The async static-class shape below remains the longer-term proposal; blocking native dialogs were simpler and shipped first as a distinct, honest API.

```ts
const file = await Dialog.showOpen({ filters: [{ name: "Images", exts: ["png", "jpg"] }] })
```

### `Notification`
Instantiable class with a lifecycle (show/close) — OS notifications.

```ts
const n = new Notification({ title: "Build finished", body: "morph run succeeded" })
n.show()
```

## How it will work

- **Config-object constructors** everywhere (the project-wide rule: instantiable → `class` + `new` + config object)
- Each module compiles to a small C++ class wired into the runtime; JS calls become direct C++ calls (no IPC — same process)
- `.d.ts` shipped in `node_modules/morph` for full editor autocomplete
- One canonical example per module using **named imports** (`import { Menu } from 'morph'`)
- A single `API.md` (or docs section) lists all public exports — the contract checklist when adding modules

## Full support (commitment)

Partial coverage here would be worse than none — an app with dialogs but no menus still can't ship. So the commitment is the full set, in dependency order (each step independently shippable, none useful half-done):

1. **`Dialog` first** — ✅ `morphDialog` shipped in Part 6D (synchronous file/message/confirm/prompt, validated options) on Linux, macOS, and Windows. Remaining: the async static-class proposal if blocking proves insufficient.
2. **`Menu` second** — app menu bar + context menus. Most visible value; every commercial app needs File/Edit/View before anything else.
3. **`Notification` third** — class lifecycle (show/close/click-action), grouping + actions per OS convention. Background apps are pointless without a way to tap the user on the shoulder.
4. **`Tray` last** — singleton with icon + menu, depending on [Desktop Integration](../windows/desktop-integration.md) (single-instance + login-item are what make tray-first apps real).

Full scope per module (not just the happy path): disabled states + separators + accelerators for menus; multi-select + filters + default-path for dialogs; action buttons + reply fields for notifications; tooltip + click/double-click distinction for tray. The boring completeness is the feature — users file bugs about the *second* menu separator, never the first.

## Current state

| Module | State |
|---|---|
| `Dialog` | ✅ `morphDialog` (file/message/confirm/prompt) shipped in Part 6D on Linux, macOS, and Windows; headless/before-first-window calls use the documented fallback |
| `Menu` / `Tray` / `Notification` | ❌ Nothing in the runtime (grep confirms no widget/class exists) |
| `morph check` stub tags | ⚠️ `input` / `select` / `textarea` flagged as registered-but-unimplemented; native modules aren't registered at all |

## Open questions

- **Beyond GLFW** — Menu/Tray need OS APIs (native menus, tray icons) that GLFW doesn't provide. Windowing itself ships on all three desktops ([Platforms](../shipped/platform.md)); `morphDialog` already sits on that OS-API layer with AppKit and Win32 backends.
- **Async dialogs** — `Dialog.showOpen` returning a `Promise` fits the existing coroutine scheduler (`morph::Result<T>`), but blocking native dialogs run on which thread?
- **Ordering** — build `Dialog` first (most self-contained, no persistent state) or `Menu` (most visible value)?

## Build steps (when picked up)

1. `Dialog.showOpen`/`showSave` — static class, async via coroutines
2. `Menu` — app menu bar wired to `MorphWindow`
3. `Notification` — class with show/close lifecycle
4. `Tray` — singleton; revisit only if multi-tray becomes real