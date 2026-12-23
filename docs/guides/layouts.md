# How to Build Layouts and Route Groups

A `layout.mx` file wraps every route in its folder subtree — a root shell,
an auth gate, a sidebar, or a nested section frame. The route's page is
passed to the layout as a compile-time `children` slot, and shared layout
segments stay mounted across navigation: local state, effects, and DOM
survive while you move between the routes they wrap.

Parenthesized route-group folders — `(public)`, `(security)` — organize
those layouts and colocate files on disk **without changing URLs**.

## Quick start

```text
src/
├── App.mx                    → / (entry page, wrapped by src/layout.mx)
├── layout.mx                 → wraps every route
├── layout.css
├── (public)/
│   ├── layout.mx             → wraps /about and /dashboard
│   ├── about/route.mx        → /about
│   └── dashboard/route.mx    → /dashboard
└── (security)/
    └── auth/
        └── login/route.mx    → /auth/login
```

The entry file (`src/App.mx`) is always route `/` and picks up layouts from
its physical ancestors. Route-group folders are omitted from the URL, so
`src/(public)/dashboard/route.mx` is `/dashboard`.

A root layout reads and preserves its own state like any component:

```tsx
// src/layout.mx
import './layout.css'
import { morphState } from 'morph'
import type { MorphChildren } from 'morph'

export default function RootLayout({ children }: { children: MorphChildren }) {
  const [visits, setVisits] = morphState(0)
  return (
    <div className="shell">
      <header>Acme — visits {visits}</header>
      <button onClick={() => setVisits(visits + 1)}>Bump</button>
      {children}
    </div>
  )
}
```

A group layout can gate its whole subtree using its own state:

```tsx
// src/(public)/layout.mx
import { morphState } from 'morph'

export default function PublicLayout({ children }: { children: MorphChildren }) {
  const [signedIn, setSignedIn] = morphState(true)
  return (
    <div className="public-shell">
      <button onClick={() => setSignedIn(!signedIn)}>Toggle sign in</button>
      {signedIn ? children : <text>Please sign in</text>}
    </div>
  )
}
```

```tsx
// src/(public)/dashboard/route.mx
export default function DashboardPage() {
  return (
    <body>
      <div className="dashboard">
        <text>Dashboard</text>
        <a href="/about">About</a>
      </div>
    </body>
  )
}
```

`MorphChildren` is exported from `morph`; declaring
`{ children }: { children: MorphChildren }` (or the identifier form
`props: { children: MorphChildren }` and `{props.children}`) marks the slot.
An untyped destructure (`{ children }`) is also recognized, but declaring
`MorphChildren` gives editor types and makes the contract explicit.

## Layout chain and contract

Layouts compose **outermost-first**: every `layout.mx` found while walking
from the source root (`src/`) down to the page file's folder. A root
`src/layout.mx` wraps everything; `src/(public)/layout.mx` wraps only routes
under `(public)`; a deeper `src/(public)/dashboard/layout.mx` wraps only
routes under `dashboard`. Private `_`-prefixed folders are skipped and never
become routes or contribute layouts. If there is no root layout, the
topmost layout that does exist acts as that subtree's outer shell; different
groups can provide independent shells without sharing a root layout.

Layout files are deliberately constrained:

- **Only `children`.** A layout may declare only the `children` prop. Route
  props (`data` from `new Window`, navigation props) belong to the page, not
  the layout. Declaring extra props fails the build.
- **No `windowConfig`.** Window chrome (title, size, ownership) stays on the
  route file; a layout exporting `windowConfig` fails the build.
- **Default export required.** The layout file must have a default-exported
  component.
- **Render the slot exactly once.** A layout that never renders `{children}`
  would silently drop the page — build error. Because the layout is a
  persistent segment, `{children}` must render exactly once and outside a
  `.map()` template; multiple renders or list slots fail the build.
- **Pages and the entry receive no children.** `route.mx` files and
  `src/App.mx` must not declare a `children` prop or render a slot. Layouts
  receive pages, not the other way around.

A layout can import CSS, components, `morphState`, `morphEffect`, and event or
shared APIs like any other component. Gating the slot is fine —
`{signedIn && children}`, `{signedIn ? children : <Login />}` — because the
slot node itself still renders once.

## Persistent state

Layout segments are diffed by file identity across navigations, so a layout
shared by the outgoing and incoming route stays mounted. Consider three route
chains:

| Route | Layout segments (outermost → inner) | Page |
|---|---|---|
| `/dashboard` | `layout.mx` → `(public)/layout.mx` | dashboard page |
| `/about` | `layout.mx` → `(public)/layout.mx` | about page |
| `/auth/login` | `layout.mx` → `(security)/layout.mx` | login page |

- **Move within the same subtree** (`/dashboard` → `/about`): the root and
  public layouts stay mounted. Their `morphState`, created effects, and DOM
  nodes are untouched — a visit counter in the public layout keeps its value,
  and a one-shot `morphEffect(..., [])` does not re-run. Only the old page
  unmounts and the new page mounts.
- **Move across subtrees** (`/about` → `/auth/login`): the common root layout
  stays mounted; the public layout's segment diverges and is unmounted
  (effects destroyed, subscriptions removed, tree deleted); the security
  layout mounts fresh. Returning to `/about` remounts the public layout from
  scratch — its local state does not carry across leaving its subtree.
- **Every window has its own stack.** Two windows rendering the same layout
  file get independent layout instances and independent state. Closing a
  window tears down its layout segments and cached pages.
- **The entry window participates.** The initial `/` window mounts through
  the same layout stack as later navigations, so first paint and subsequent
  pages agree.

Layout state is not the same as the window's page cache. Local layout state
survives navigation for as long as its segment stays in the chain;
`navigation.cache` only caches detached **pages** (same window, same route,
structurally equal props), never layout segments. A layout that leaves the
chain is torn down even if the page it showed is still cached. `morphShared`
stores remain per-window (not per-layout), and `morphEvent` channels are
app-global.

**Dev hot reload caveat:** `morph dev` hot reload rebuilds the window tree
instead of diffing the route stack, so layout-local state resets on a code
reload. Navigation within a running window is what preserves it.

## Route groups

Folders wrapped in parentheses — `(public)`, `(security)`, `(dashboard)` —
are **route groups**. They are omitted from route ids at any depth while
staying real directories for layout discovery, relative imports, CSS, and C++
namespaces.

| File | Route id |
|---|---|
| `src/(public)/about/route.mx` | `/about` |
| `src/(public)/dashboard/route.mx` | `/dashboard` |
| `src/(security)/(admin)/users/route.mx` | `/users` |

Rules and failures:

- Group names are lowercase `[a-z0-9_]` inside **one balanced pair** of
  parentheses. Parentheses are the only special characters allowed in a
  route/layout folder name; `(foo-bar)`, `()`, and `((foo))` are
  `mx-naming` errors.
- Two files resolving to the same group-free route id — for example
  `src/(a)/route.mx` and `src/(b)/route.mx`, both `/` — are a hard duplicate
  route error naming both files.
- Because groups are real folders for namespace generation, a group can
  collide with a plain folder of the same name: `src/(shop)/item.mx` and
  `src/shop/item.mx` normalize to the same C++ namespace. That is a hard
  namespace-collision error naming both files.
- Imports use the physical path on disk (including the parentheses), and
  layout imports resolve like any other module.

## Styles and namespaces

**Styles follow the subtree.** CSS is scoped by the layout chain at build
time, outermost layer first: root layout CSS → nested layout CSS → page CSS →
components the page imports. Normal CSS specificity still wins; when
specificity ties, the later (inner) layer wins. A layout stylesheet styles
every page in its subtree, while a page stylesheet only reaches that route —
sibling routes never inherit it, matching the layout chain itself.

**C++ namespaces keep the physical path.** Module namespaces are derived from
the physical folder path with route-group parentheses stripped and segments
lowercased (`src/(security)/auth/login/route.mx` →
`security::auth::login::route`). C++ keywords and digit-leading segments get
a `_` prefix, so `(public)` becomes `_public`. Route ids and
`app::routes::*` constants remain group-free (`/auth/login`, `kAuthLogin`).
See [mx-naming](../errors/mx-naming.md) for the full naming rules.

## Children slot rules

Layout `children` uses the same compile-time slot model as
[reusable components](../elements/components.md#children):

```tsx
import type { MorphChildren } from 'morph'

export default function Shell({ children }: { children: MorphChildren }) {
  return <div className="shell">{children}</div>
}

// Also valid: identifier form
export function ShellById(props: { children: MorphChildren }) {
  return <div className="shell">{props.children}</div>
}
```

- **Compile-time substitution.** The page's JSX tree is built with the page's
  own state, props, and imports, and attached where the layout renders the
  slot. `children` has no runtime value: no `.length`, truthiness tests,
  `.map()`, or `children=` attributes.
- **Gate or wrap freely.** Use `{signedIn && children}` or
  `{signedIn ? children : <Login />}`, and forward the slot through wrapper
  components. The branch condition belongs to the layout's state; the page
  inside the slot keeps its own state.
- **Layouts are stricter than ordinary wrappers.** Ordinary components may
  render their slot more than once (each render gets a fresh copy of the
  caller's tree), but a persistent layout must render its page slot exactly
  once and outside `.map()`. Extra layout props and `windowConfig` are also
  rejected.

Empty or comment-only children are a component-only allowance; layouts
always receive a route page, so this contract applies to every layout.

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| `mx-component-children` | A component nests content without declaring/rendering a slot, a slot is read as a runtime value, or a page/entry declares `children`. Declare `children: MorphChildren` and render `{children}`, or pass data through typed props. |
| Build error: layout never renders its `children` slot | Add `{children}` (or `{props.children}`) once outside a list. |
| Build error: layout has extra prop or exports `windowConfig` | Layouts only receive `children`; move route data/props to the page and window chrome to `route.mx` `windowConfig`. |
| Build error: slot rendered multiple times / inside `.map()` | A persistent layout slot must render exactly once. |
| `mx-naming` invalid route group or duplicate route/namespace | Use `(lowercase_name)` with one balanced parenthesis pair; resolve duplicate group-free ids or colliding namespaces. |
| Layout state resets unexpectedly | The route left that layout's subtree, the window was closed, or `morph dev` hot reload rebuilt the tree. Page cache hits restore pages only, never layouts. |

## See also

- [Windows & Routes](windows-and-routing.md) — route files, window chrome,
  navigation, page cache, and props
- [`Window` / `useWindow`](../api/windows.md) — navigation and lifecycle API
- [How to Create and Use Components](components.md) — components, props, and
  shared state
- [Reusable Components](../elements/components.md#children) — children slot
  reference
- [mx-component-children](../errors/mx-component-children.md) — slot error
  reference
- [mx-naming](../errors/mx-naming.md) — module, folder, namespace, and route
  group naming rules
