# Windows FAQ

## What is the difference between `new Window()` and `useWindow()`?

- `new Window(routeId, config?)` opens a new window for a route and returns a handle immediately.
- `useWindow()` gets the handle for the window currently rendering the component; `useWindow("id")` / `useWindow("/route")` looks one up.

```tsx
import { Window, useWindow } from 'morph'

const win = useWindow()
const settings = new Window("/settings", { width: 500, height: 400 })
```

## Why does `useWindow()` fail in a module-level helper?

`useWindow()` needs a component/window call site. Module scope has no window context. Pass the handle in instead and annotate the parameter as `Window`:

```tsx
function retitle(w: Window) {
  w.title = "x"
}

<button onClick={() => retitle(useWindow())}>retitle</button>
```

## `useWindow(id)` returned an invalid handle — why?

`useWindow(id-or-route)` returns an invalid handle when the window does not exist or has been closed. It is **not** `null`, so test with `closed`, not truthiness:

```tsx
const win = useWindow("settings-win")
if (win.closed) return
```

## Why doesn't a stale window handle crash?

Handles are lightweight ids resolved through the registry on every operation. If the user closes the window (X button, task manager), operations become safe no-ops and `closed` becomes `true`; the handle never dangles.

## How do I react when the window closes?

```tsx
win.on('close', () => {
  console.log("window closed")
})
```

`'close'` fires for any close, including user-initiated. No other events are supported yet.

## Can I close other windows while a modal is open?

No. A modal blocks other windows from closing while it is open. `close()` on a blocked window returns `false`, and an X click is swallowed until the modal closes. Modals can always close themselves.

## Why does Morph use file-based routes instead of a router library?

In a web app a route is a URL that a server or client router maps to a page. Morph has no URL bar and no server, but it still needs a stable name for "which page" — so it borrows the model web developers already know: a folder with `route.mx` is a route, and the folder path is its id.

```
src/settings/route.mx    →  /settings
src/auth/login/route.mx  →  /auth/login
```

There is no central route table to maintain. The filesystem is the manifest, the file is both the page and its optional window configuration, and the same route can be navigated in place or opened as a new window. Morph follows the Next.js App Router convention (`page.tsx` → folder path) because it is the routing web developers already reach for; classic PHP's one-file-per-URL model is the same instinct.

What a router-config approach costs:

- every page is registered twice — once as a file, once in the route list;
- a typo or duplicate path is a runtime miss;
- page identity lives in the router while window identity lives somewhere else, so the two drift.

File routes make the id **unique by construction**: two folders cannot claim the same path. That uniqueness is what keeps window management simple. There is no separate activity-style registry to declare pages in — a route is addressable the moment the file exists, and `new Window("/settings")` is the entire registration.

It also fits Morph's compile-time model. Route strings lower to integer RIDs (`app::routes::kSettings`), typos fail the build with a did-you-mean suggestion, and a route you never open costs binary size, not startup memory. See [Windows & Routes](../../guides/windows-and-routing.md).

If that is the behavior you want from a desktop framework, say so at [`comments.morph@levizr.com`](mailto:comments.morph@levizr.com) — real demand shapes priorities. If you have a suggestion instead — a better model, an edge case, a different trade-off — send it to [`suggestions.morph@levizr.com`](mailto:suggestions.morph@levizr.com). We are open to both.

## How do I open the same route twice?

Each `new Window("/route")` creates an independent instance with its own state and tree:

```tsx
const a = new Window("/auth/login", { data: { userId: 1 } })
const b = new Window("/auth/login", { data: { userId: 42 } })
```

Cross-window communication is deliberate: use [`morphEvent`](../morphEvent.md) (app-global channels) plus [`morphShared`](../morphShared.md) for state.

## How is this different from Electron/Tauri windows?

Morph windows are native OS windows rendering native nodes from a route — there is no embedded browser or webview. `new Window("/route")` opens a route-backed native window; it does not load HTML.

## How do I pass data to a window?

Use `data` in the config; it arrives as the page's props:

```tsx
const win = new Window("/settings", { data: { userId: 42 } })
```

## Why did `modal: true` fail to open?

A modal needs a resolvable parent. Provide `parent` (a handle, explicit id, route, or `"auto"`) — otherwise opening fails because a modal with nobody to block is meaningless.

## Can I set the title after opening?

Yes: `win.title = "New title"`, and read it with `win.title`.

## Can I call `win.focus()`, `win.resize()`, or use `win["title"]`?

`win.focus()` (plus `maximize()`, `minimize()`, `setFullScreen()`, and the `is*()` state queries) is supported — see the [Window API](../windows.md#handle-api). `win.resize()` and computed access like `win["title"]` are not: the member set is closed, and unsupported members, computed access, and unknown events fail `morph check` with `mx-window-member`.

## How do I navigate inside a window?

`win.navigate("/settings", { theme: "dark" })` swaps the page. By default the old page is destroyed; with `navigation.cache` it is detached and restored when you navigate back.

## What happens when the last window closes?

The app quits when the last window closes. Independent top-level windows survive closing other windows; owned children are destroyed with their owner.

## How do external links work?

`<a href="https://example.com">` opens the OS browser, never a Morph window. Internal routes navigate the current window; `target="_blank"` opens the route as a new window.

## Are windows modal/parent relationships enforced?

Ownership controls lifecycle: closing an owner destroys owned children. Modal blocks other windows from closing while open. Roles are presentation hints only and do not gate behavior.
