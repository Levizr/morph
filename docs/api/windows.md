# Windows (`Window`, `useWindow`)

Create windows at runtime, control any live window, and move between pages. Handles are lightweight ids — every operation re-resolves through the registry, so a handle can never dangle, even when the user closes the window with the X button.

## Importing

```tsx
import { Window, useWindow } from 'morph'
```

## `new Window(routeId, config?)`

Open any route as a new window. Returns a valid handle immediately (Electron-style); the `id` in `config` makes it addressable by name.

```tsx
const settings = new Window("/settings", {
  width: 500,          // overrides the route's windowConfig
  height: 400,
  title: "Settings",   // overrides the route's windowConfig
  id: "settings-win",  // optional — for useWindow("settings-win")
  data: { userId: 42 } // passed to the page as props
})
settings.show()
```

| Field | Type | Description |
|-------|------|-------------|
| `routeId` | `string` | Route id — the `route.mx` folder path (`/settings`, `/auth/login`). Typos fail the build (`mx-route-unknown`, with a did-you-mean suggestion). |
| `config.width` / `config.height` | `number` | Optional overrides. Resolution: overrides → the route's `windowConfig` export → the app-wide `[window]` defaults in `morph.config.json`. |
| `config.title` | `string` | Same fallback chain as size. |
| `config.id` | `string` | Optional explicit id (`a-z 0-9 - _`, must not start with a digit). Addressable via `useWindow(id)`. |
| `config.data` | `object` | Delivered to the page component as `props`. |
| `config.fullscreen` | `boolean` | Open fullscreen on the window's monitor; `win.setFullScreen(false)` later restores the previous size/position. |
| `config.parent` | `handle` / `string` | Owner window: a handle (`parent: main`), an explicit id (`parent: "win1"`), a route (`parent: "/a"` → focused window on it), `"auto"` (focused window), or omitted/`null` (independent top-level — survives other closes). |
| `config.modal` | `boolean` | `true` blocks every other window's close while open (requires a resolvable parent — hard error otherwise). |
| `config.role` | `string` | Presentation hint only (`"default"`, `"dialog"`, `"popup"`); never gates behavior. Unknown roles fail the build. |

Opening the same route twice creates two fully independent windows — separate `morphState`, separate `morphShared` copies, separate trees. Close one and the other is untouched. [`morphEvent` channels](morphEvent.md#cross-window-communication) are the deliberate exception: they are app-global, so an `emit` in one window reaches subscribers in all windows.

```tsx
const a = new Window("/auth/login", { id: "login-a", data: { userId: 1 } })
const b = new Window("/auth/login", { id: "login-b", data: { userId: 42 } })
```

## Window ownership

Closing an owner destroys its owned subtree first; independent windows survive, and the app quits when the last window closes. A live modal refuses every other window's close (`close()` returns `false`; an X click is swallowed and must be repeated after the modal closes) but always closes itself. Modals center on their parent at open and move with it — both directions, rigidly (a clamped parent stops the follower too).

```tsx
const main = useWindow()
const popup = new Window("/settings", { parent: main, modal: true, role: "popup" })
```

`modal: true` with no resolvable parent fails the window open (a modal with nobody to block is meaningless); unknown `role` literals fail the build (closed set — anything else is a typo).

## `useWindow()`

Access a window handle from inside any component:

```tsx
const win = useWindow()               // the window rendering this component — always valid
const win = useWindow("settings-win") // any window, by id — see missing-window rule below
const win = useWindow("/auth/login")  // or by route id — the focused live window on that route
```

**Rule:** `useWindow()` with no argument works directly in the component body and in event handlers. It does **not** work inside module-level helper functions — those have no window context (same reason React hooks have call-site rules). Pass the handle in instead, annotated as `Window`:

```tsx
// ✗ module scope has no window — hard build error
function retitle() { const w = useWindow(); w.title = "x" }

// ✓ pass the handle from event context; the annotation marks it as a handle
function retitle(w: Window) { w.title = "x" }
<button onClick={() => retitle(useWindow())}>retitle</button>
```

An untyped parameter (`function retitle(w)`) is just a number to the compiler: it has no handle lowering and member access fails the build. Annotate every helper that receives a window handle.

### Missing windows

`useWindow(id-or-route)` for a window that doesn't exist (never opened, or closed by the user) yields an invalid handle — it is **not** `null`, so test it with `closed`, not truthiness:

```tsx
const win = useWindow("login-window")
if (win.closed) return   // missing or closed — every operation below degrades safely
```

### Late-assigned handles

A handle does not have to be initialized where it is declared. Morph keeps
the JavaScript value semantics of the binding:

```tsx
let win
console.log(win)                // undefined — not a window

win = new Window("/settings")
win.title = "Settings"          // works from here on
```

Before the assignment `win` is `undefined`. Logging it, reading `win.title`
(empty string), testing `win.closed` (`true`), or calling a handle method
is a safe no-op — it never targets some other live window. After the
assignment every read and write uses the assigned window. Reassigning
later switches to the newest window; the old one is untouched.

The same rule applies to declarations that start without a window:

```tsx
let win: Window
let win = null
let win = undefined
```

Direct initializers (`const win = useWindow()`,
`const win = new Window(...)`) remain the preferred form and lower to the
native window id immediately. Use a late assignment when the handle must
be created in an event handler or only after some condition becomes true.

## Handle API

| Operation | Description |
|---|---|
| `win.navigate("/settings", { theme: "dark" })` | Swap this window's page. Returns `false` if closed. By default the old page's state is destroyed (fresh mount); with [`navigation.cache`](../guides/windows-and-routing.md#page-cache) the old page is detached and restores on return. Shared [`layout.mx` segments](../guides/layouts.md#persistent-state) stay mounted across the navigation while divergent layout suffixes unmount. The window itself (size, position, id) is untouched. |
| `win.close()` | Destroy the window. Safe no-op if already closed. |
| `win.show()` / `win.hide()` | Visibility without destroying: `hide()` sends the window to the dock/taskbar (iconified — it keeps its dock entry, so clicking it there brings it back), `show()` restores it. The window and its state survive either way. |
| `win.minimize()` / `win.restore()` | Same dock behavior with explicit names: iconify to the dock/taskbar, and restore from minimized (or maximized) state. |
| `win.maximize()` / `win.unmaximize()` | Maximize to the monitor work area / return to the previous size. |
| `win.focus()` | Raise and give keyboard focus to the window. |
| `win.setFullScreen(true/false)` | Enter fullscreen on the window's monitor / exit back to the saved size and position. Also `new Window(route, { fullscreen: true })`. |
| `win.isVisible()` | `false` only for closed windows (and windows created hidden that were never shown); minimized/hidden-to-dock windows still read `true` — query `isMinimized()` for that state. |
| `win.isMaximized()` / `win.isMinimized()` / `win.isFocused()` / `win.isFullScreen()` | Live placement/focus state. All read `false` on closed windows. |
| `win.closed` | `true` once closed — by you **or** by the user (X button, task manager). |
| `win.title` / `win.title = "…"` | Live title read + write. |
| `win.on('close', () => { … })` | Fires for **any** close, including user-initiated. Only `'close'` is supported. |

> **Hide vs. minimize:** in Morph both send the window to the dock/taskbar (iconified) and keep its entry there — one-click restore from the dock, and `show()`/`restore()` do the same job programmatically. (Electron's `hide()` instead unmaps the window entirely; Morph deliberately does not, because a hidden window with no dock entry and no tray API is unreachable.)

The member set is closed. Anything else — `win.ready()`, computed access like `win["title"]` — fails `morph check` with [`mx-window-member`](../errors/mx-window-member.md) instead of emitting invalid C++.

```tsx
const win = useWindow()
win.navigate("/settings", { theme: "dark" })
win.on('close', () => { console.log("gone") })
```

## Links (`<a href>`)

Markup navigation — no handlers needed. The `href` must be a string literal (dynamic hrefs fail the build; routes are manifest-checked, so typos fail too):

```tsx
<a href="/settings">Settings</a>                                        {/* navigate this window */}
<a href="/settings" target="_blank" width={500} data={{ theme: "dark" }}>Pop out</a>  {/* new window + overrides */}
<a href="https://example.com/help">Help</a>                             {/* external → OS browser */}
```

- Internal `href` navigates the current window (same as `win.navigate(routeId)`).
- `target="_blank"` opens the route as a new window; `width` / `height` / `title` override the route's `windowConfig`, and `data={{…}}` arrives as page `props` (an object expression only — never query strings). Ownership rides along too: `parent="…"` (id, route, or `"auto"`), bare `modal`, `role="…"` — string literals only.
- Any URI scheme (`https:`, `mailto:`, …) opens the OS browser, never a Morph window.
- `<a>` without `href` renders as-is with no click behavior.

## Window lifecycle

Windows are owned by the **registry, not by your handle**. The user can always defeat your bookkeeping — X button, task manager, OS shutdown — so the design assumes **every window can die at any moment, and every operation must survive that**:

- Operations on closed windows return `false` / no-op — never crash.
- `closed` flips to `true` and `on('close')` fires no matter how it died.
- Re-open with `new Window(...)` again; old handles stay `closed`.

## What's next

`Window.ready()`, `resize`/`focus`/`move` events, and `App.quit()` are planned — see [Q: Windows?](../faq/q-windows.md). Page keep-alive is available today via [`navigation.cache`](../guides/windows-and-routing.md#page-cache).
