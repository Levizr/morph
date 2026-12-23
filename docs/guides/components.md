# How to Create and Use Components

Components let you split a Morph app into reusable `.mx` files. Any top-level function that returns JSX is a component; the entry file's default export renders the window, and every other component renders wherever you instantiate it.

The workflow below matches the runtime-verified fixture in [`tests/runtime/app/component-test`](https://github.com/Levizr/morph/tree/main/tests/runtime/app/component-test) and the shop demo in [`examples/components`](https://github.com/Levizr/morph/tree/main/examples/components).

## 1. Create a component file

Put reusable components under `src/components/` (or any folder under `src/`):

```text
src/
├── App.mx
├── style.css
└── components/
    ├── Hero.mx
    ├── Counter.mx
    └── Store.mx
```

Start with a default export. A component can call `morphState` for private, per-instance state and returns one JSX tree:

```tsx
// src/components/Hero.mx
import { morphState } from 'morph'

export default function Hero(props: { title: string }) {
  const [count, setCount] = morphState(0)
  return (
    <div className="hero">
      <text className="hero-title">{props.title}</text>
      <text>Clicks: {count}</text>
      <button onClick={() => setCount(count + 1)}>Cheer</button>
    </div>
  )
}
```

Declaration style does not change how a component is used. All of these are valid exported components:

```tsx
export function Card() { return <div>hi</div> }
export const Chip = () => <div>hi</div>
const Shell = () => <body>hi</body>
export default Shell
```

The component's file name and export name determine how you import it. See [Naming rules](../errors/mx-naming.md) if a module path conflicts with the C++ namespace rules.

## 2. Import and render it

Import the component into the entry file and use it as a capitalized JSX tag:

```tsx
// src/App.mx
import Hero from './components/Hero.mx'
import './style.css'

export const windowConfig = { title: "Components", width: 800, height: 600 }

export default function App() {
  return (
    <body>
      <Hero title="Components work" />
    </body>
  )
}
```

Use the matching import form for the export:

| Component export | Import |
|---|---|
| `export default function Hero(...)` | `import Hero from './components/Hero.mx'` |
| `export function Counter(...)` | `import { Counter } from './components/Counter.mx'` |
| `export function Card(...)` (aliased) | `import { Card as ProductCard } from './components/Card.mx'` |
| re-exported through a barrel | `import { Counter } from './components'` |

Default and named imports can be combined (`import Hero, { Counter } from './components/ui.mx'`). Always include the `.mx` extension and the relative path from the importing file.

Only the entry file's default export renders as a window. Imported components — and named components defined in `App.mx` — render only where their tag appears. Route files use the same rule for their default export; see [Windows & Routes](windows-and-routing.md).

## 3. Pass data with props

Declare props with a typed parameter and read them through that parameter:

```tsx
// src/components/Counter.mx
import { morphState } from 'morph'

export function Counter(props: {
  label: string
  step: number
  onStep: (next: number) => void
}) {
  const [count, setCount] = morphState(0)

  function advance() {
    const next = count + props.step
    setCount(next)
    props.onStep(next)
  }

  return (
    <div className="counter">
      <text>{props.label}: {count}</text>
      <button onClick={() => advance()}>+{props.step}</button>
    </div>
  )
}
```

Render it from `App.mx` with string literals, expressions, and callbacks:

```tsx
// src/App.mx
import { morphState } from 'morph'
import Hero from './components/Hero.mx'
import { Counter } from './components/Counter.mx'
import './style.css'

export const windowConfig = { title: "Component Test", width: 800, height: 600 }

function announce(next: number) {
  console.log(next)
}

export default function App() {
  const [last, setLast] = morphState(0)
  return (
    <body>
      <Hero title="Components work" />
      <Counter label="Ones" step={1} onStep={(next) => setLast(next)} />
      <Counter label="Fives" step={5} onStep={announce} />
      <text>Last step: {last}</text>
    </body>
  )
}
```

- String literals pass `label="Ones"`; numbers, booleans, state values, and callbacks use braces: `step={1}`, `onStep={announce}`.
- Function props accept a named function or an inline arrow. The declared signature is compiled into a typed callback.
- Required props must be passed at every call site (`mx-component-required`); unknown props are rejected (`mx-component-prop`); unknown tags fail with `mx-component-unknown`.
- Mark a prop optional with `?`, such as `subtitle?: string`. Omitted primitive and array props receive zero values (`""`, `0`, `false`, empty array). Function and object props have no synthesizable default, so keep them required.
- Props can also be destructured in the parameter list:

```tsx
export function Badge({ caption }: { caption: string }) {
  return <text>{caption}</text>
}
```

### Spreading props

Statically known spreads work on components. `<Counter {...props} />` forwards the current component's declared props, and object literals such as `<Counter {...{ label: "Ones", step: 1, onStep: announce }} />` also expand. Keys expand in source order, so later attributes win. Keys must be known at compile time, and native elements do not accept spreads — pass each attribute explicitly. The full rules live in [Reusable Components](../elements/components.md#spread-props).

### Components can wrap children

Declare a compile-time `children` slot and render it where the caller's JSX belongs. The caller's tree substitutes in with the caller's bindings; conditions around the slot (auth gates, tabs) are the wrapper's own:

```tsx
import type { MorphChildren } from 'morph'

export function Card({ children }: { children: MorphChildren }) {
  return <div className="card">{children}</div>
}

export function AuthLayout({ children }: { children: MorphChildren }) {
  const [signedIn, setSignedIn] = morphState(false)
  return (
    <div>
      {signedIn ? children : <Login onDone={() => setSignedIn(true)} />}
    </div>
  )
}

// ✅ <Card><text>Details</text></Card>   — Card declares and renders the slot
// ✅ <AuthLayout>{page}</AuthLayout>     — gated by AuthLayout's state
// ❌ <Badge><text>Details</text></Badge> — Badge declares no slot (mx-component-children)
```

`{props.children}` works for the identifier form. The slot is never a runtime value — no `.length`, truthiness tests, or `children=` attributes — and wrappers can forward it (`<Inner>{props.children}</Inner>`). Content that is data still travels through typed props (`<Card title="Title" body="Details" />`). Empty and comment-only children (`<Card title="x"></Card>`) are always allowed. The full contract lives in [Reusable Components](../elements/components.md#children). For route-level shells built from the same slot — with persistent state, route groups, and stricter layout rules — see [Layouts & Route Groups](layouts.md).

## 4. Manage state across components

### Local state is per instance

`morphState` belongs to the component instance that declares it. Two `<Counter />` tags run the same code with independent `count` values. Declare `morphState` at the top level of a component body — never at module scope or inside handlers/loops (`mx-state-scope`).

One current limitation: components rendered inside a `.map()` list template share one state slot per template. Per-instance state in lists is planned. See [List Rendering](../elements/lists.md).

### Share state with `morphShared`

When several components need the same value, export a `morphShared` store from a module and import its getter and setter:

```tsx
// src/components/Store.mx
import { morphShared, morphEvent } from 'morph'

export const [total, setTotal] = morphShared<number>(0)
export const resetEvent = morphEvent<{ total: number }>()
```

```tsx
// src/components/Counter.mx — reads and writes the shared total
import { morphState } from 'morph'
import { total, setTotal, resetEvent } from './Store.mx'

export function Counter(props: { label: string, step: number, onStep: (next: number) => void }) {
  const [count, setCount] = morphState(0)

  // Subscribe at component top level so the subscription is removed on unmount.
  resetEvent.on(() => setCount(0))

  function advance() {
    const next = count + props.step
    setCount(next)
    setTotal(total + props.step)
    props.onStep(next)
  }

  return (
    <div className="counter">
      <text>{props.label}: {count}</text>
      <button onClick={() => advance()}>+{props.step}</button>
    </div>
  )
}
```

```tsx
// src/components/Badge.mx — reads the same store and emits the reset event
import { total, setTotal, resetEvent } from './Store.mx'

export function Badge() {
  function resetCounters() {
    setTotal(0)
    resetEvent.emit({ total: total })
  }
  return (
    <div className="badge">
      <text>Total: {total}</text>
      <button onClick={() => resetCounters()}>Reset</button>
    </div>
  )
}
```

Then render both from `App.mx`:

```tsx
import { Counter } from './components/Counter.mx'
import { Badge } from './components/Badge.mx'
import { total, setTotal } from './components/Store.mx'

export default function App() {
  return (
    <body>
      <Counter label="Ones" step={1} onStep={(next) => console.log(next)} />
      <Counter label="Fives" step={5} onStep={(next) => console.log(next)} />
      <Badge />
      <text>Shared total: {total}</text>
    </body>
  )
}
```

Rules for shared stores and events:

- `morphShared` and `morphEvent` declarations must be **exported at module scope**, not inside a component (`mx-shared-scope`, `mx-event-scope`).
- A shared store's identity is its exporting module plus binding name, so all importers in the same window see the same value. Stores are **per window** — two windows opened from the same route get independent copies.
- `morphEvent` channels are **app-global**. Call `.emit(payload)` from any handler or function; call `.on(handler)` at the top level of a component body so it is cleaned up on unmount. Listeners run synchronously on the emitter's thread.
- Use `morphState` for private local state, `morphShared` for window-scoped shared values, and `morphEvent` for fire-and-forget notifications.

Full API references: [`morphShared`](../api/morphShared.md), [`morphEvent`](../api/morphEvent.md), and [`morphState`](../api/morphState.md).

## 5. Style components

Import CSS files like normal modules. Imports are resolved and compiled into the app at build time:

```tsx
// In App.mx or in the component file itself
import './style.css'
```

Use per-component stylesheets (for example `src/components/counter.css`) when you want to keep styles near their markup. `CSS.load()` is deprecated and warns with `mx-css-load-deprecated`. See [CSS Properties](../css/properties.md) for supported declarations.

## 6. Validate and run

```bash
morph check   # lint sources, resolve imports, and validate component props
morph dev     # run with hot reload
morph build   # produce the native binary
```

`morph check` catches component mistakes before compiling:

| Error code | Meaning |
|---|---|
| `mx-component-unknown` | Tag is not defined or imported — add the import or fix spelling/case |
| `mx-component-prop` | Unknown prop passed to a component |
| `mx-component-required` | Required prop missing at a call site |
| `mx-component-children` | Content nested in a component with no children slot, or the slot read as a value — declare `children: MorphChildren` and render `{children}` |
| `mx-state-scope` | `morphState` used outside a component body top level |
| `mx-shared-scope` | `morphShared` not exported at module scope |
| `mx-event-scope` | `morphEvent` channel or subscription used out of scope |

## Component constraints

- **`children` is a compile-time slot:** declare `children: MorphChildren` and render `{children}` (or `{props.children}`) to wrap caller JSX; never read it as a value. Data still passes through typed props.
- **No `ref` on components:** `ref` attaches only to native elements; declare `morphRef` inside the component and attach it to a native element there.
- **`key` is reserved:** it is consumed by keyed list rendering and never passed as a component prop. Use `key` only in `.map()` lists.
- **`mid` is reserved for native interop:** tag a component instance with a literal like `<Counter mid="ones" />` only when C++ needs to address it; `mid` is not a prop, must be unique per component type, and cannot be passed inside `.map()` templates. See [C++ / JSX Interop](native-cpp.md#specific-instances-mid).
- **Components are not routes:** only files named `route.mx` create routes; files under `src/components/` never become pages by accident.
- **Components cannot be recursive/cyclic:** expansion happens at IR-build time and cycles fail with a clear build error.

## See also

- [Reusable Components](../elements/components.md) — complete reference for exports, props, spreads, and lint codes
- [Project Structure](../getting-started/project-structure.md) — where component files live in a Morph project
- [Layouts & Route Groups](layouts.md) — persistent `layout.mx` shells, route groups, and the layout children contract
- [Windows & Routes](windows-and-routing.md) — how `route.mx` files become pages and windows
- [C++ / JSX Interop](native-cpp.md) — importing native C++, `mid` addresses, and generated headers
