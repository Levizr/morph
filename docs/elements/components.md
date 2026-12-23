# Reusable Components

Split your UI into `.mx` files and reuse them like React components. Each
instance gets its own local state — two `<Counter />` on one page never share
a `count`.

> **New to components?** Start with the step-by-step
> [How to Create and Use Components](../guides/components.md) guide for
> creating files, importing them, passing props, sharing state with
> `morphShared`/`morphEvent`, and validating with `morph check`. This page is
> the complete reference for the component contract.

## Declaring components

A component is any top-level function that returns JSX. Declaration style and
export style compose freely — what matters is which binding the export names,
not how it was written:

```tsx
// Named exports — any of these spellings:
export function Card() { return <div>hi</div>; }
const Badge = () => <div>hi</div>; export { Badge }
const Chip = () => <div>hi</div>; export { Chip as Tag }   // aliased

// Default exports — any of these spellings:
export default function App() { return <body>hi</body>; }
export default function() { return <body>hi</body>; }
export default (() => <body>hi</body>)
const Shell = () => { return <body>hi</body>; }; export default Shell
const Panel = () => { return <body>hi</body>; }; export { Panel as default }

// Function expressions are the same component as arrows:
const Dash = function () { return <body>hi</body>; }; export default Dash
```

Imports follow the same names: `import App from './App.mx'`,
`import { Card } from './ui.mx'`, or `import { Card as C } from './ui.mx'`.

## Importing a component

```tsx
import Hero from './components/Hero.mx';
import { Card } from './components/ui.mx';

export default function App() {
  return (
    <body>
      <Hero title="hi" />
      <Card t="x" />
    </body>
  );
}
```

Rules:

- Default import (`import Hero from ...`) binds the file's default export.
- Named imports (`import { Card } from ...`) bind exported components by name.
- Default and named imports can be combined: `import Hero, { Card } from './ui.mx'`.
- Barrels work: `export { default as Card } from './Card.mx'`,
  `export { Card } from './Card.mx'`, and `export * from './Card.mx'` all
  make `import { Card } from './components'` resolve to the component that
  declares it.
- Only the entry file's default export renders as a window. Every other
  component renders solely where it is instantiated.
- Missing imports are hard errors at build time, and `morph check` flags
  unknown components (`mx-component-unknown`) before you compile.

## Props

Declare props with a typed parameter:

```tsx
export function Hero(props: { title: string }) {
  return <div>{props.title}</div>;
}
```

You can also destructure. At each call site:

- Every required prop must be passed (`mx-component-required`).
- Unknown props are rejected (`mx-component-prop`).
- `key` is reserved for list rendering and is never passed as a prop.

### Spread props

`{...value}` is accepted when every key is statically known. Supported
sources:

- an object literal at the call site:
  `<Card {...{ title: "Hi", count: 2 }} />`
- the component's own typed `props` parameter: `<Card {...props} />`
- a module-scope `const` initialized with an object literal:
  `const base = { title: "Hi", count: 2 }`
- a component-local top-level `const` initialized with an object literal

Keys expand in source order and later attributes win, matching JSX:
`<Card title="draft" {...base} />` uses `base.title`, while
`<Card {...base} title="draft" />` uses the explicit title.

Expanded keys become ordinary props, so required-prop and unknown-prop
checks run on the full set. `<Card {...props} />` forwards exactly the keys
declared by the current component, which lets a wrapper satisfy `Card`'s
required props without repeating them.

Other spread shapes fail `morph check` with `mx-js-syntax`: call results,
imported objects, parameters other than `props`, object literals with
computed keys/methods/accessors/nested spreads, and local bindings that
shadow an object but are not `const` object literals. Native elements do
not accept spreads at all — pass each attribute explicitly, because native
attributes have generated C++ types that a runtime object cannot safely
satisfy.

### Children

A component can wrap caller JSX by declaring a `children` slot. The slot is
**compile-time**: the caller's JSX tree is substituted where the component
renders `{children}`, built with the caller's state, props, and imports.
Conditions and wrapper markup around the slot belong to the component:

```tsx
import type { MorphChildren } from 'morph';

export function Card({ children }: { children: MorphChildren }) {
  return <div className="card">{children}</div>;
}

export default function App() {
  return <Card><text>nested</text></Card>;
}
```

Both spellings work: destructured `{children}` and identifier
`props.children` (declare `children: MorphChildren` either way). An
untyped destructure — `function Card({ children })` — slots too.

Rules:

- **Gate freely.** `{signedIn && children}` and
  `{signedIn ? children : <Login />}` are the standard wrapper shapes.
  The branch nodes compile either way; the condition only decides what
  mounts, so state inside a gated subtree is still allocated at mount.
  Prefer gating a wrapper around the slot over mounting hidden subtrees.
- **Forward freely.** A wrapper passes its own slot down:
  `<Inner>{props.children}</Inner>`.
- **Never a value.** `children` has no runtime form: no `.length`, no
  truthiness test, no `children.map(…)`, no `children=` attribute, no
  passing it to a function. All fail `morph check` with
  `mx-component-children`. Data still travels through ordinary typed props.
- **No slot, no nesting.** Nesting inside a component that does not
  declare and render the slot fails with `mx-component-children` —
  silently dropping the content would hide real UI.
- **Empty is always fine.** `<Card title="x"></Card>` and comment-only
  children render nothing and need no slot.

`layout.mx` files are this pattern applied to routes: the page is passed
as `children` (see [Layouts & Route Groups](../guides/layouts.md)). Persistent
layout slots are stricter than ordinary component slots: a layout accepts no
props other than `children`, must not export `windowConfig`, and must render
its slot exactly once outside `.map()`.

Content that is *data* rather than markup still goes through typed props:

```tsx
export function Card(props: { title: string, body: string }) {
  return (
    <div>
      <text>{props.title}</text>
      <text>{props.body}</text>
    </div>
  );
}

export default function App() {
  return <Card title="Title" body="Details" />;
}
```

See [mx-component-children](../errors/mx-component-children.md) for the
full contract.

### Function props

Props typed as functions accept a named function or an inline arrow:

```tsx
export function Button(props: { label: string, onPress: () => void }) {
  return <button onClick={props.onPress}>{props.label}</button>;
}

export default function App() {
  return (
    <body>
      <Button label="Save" onPress={() => console.log("saved")} />
    </body>
  );
}
```

Inline arrows on function-typed props are compiled into typed adapters, so
they behave like normal callbacks.

## Local state is per-instance

`morphState` inside a component belongs to that instance. Rendering `<Hero />`
twice gives two independent states, even though both run the same code:

```tsx
import { morphState } from 'morph';

export function Hero(props: { title: string }) {
  const [count, setCount] = morphState(0);
  return <div>{props.title}: {count}</div>;
}
```

Limitation: components rendered inside a `.map()` list template currently
share one state slot per template (per-instance state in lists is planned).

## Sharing state without providers: morphShared

Refer to the [`morphShared` API documentation](../api/morphShared.md) for details
on creating module-scoped shared state.

## Messaging with morphEvent

Refer to the [`morphEvent` API documentation](../api/morphEvent.md) for details
on creating typed event channels between components.

## Styles

Use standard CSS imports. `CSS.load()` is deprecated:

```tsx
import "./hero.css";
```

`morph check` warns with `mx-css-load-deprecated` on `CSS.load()` calls.

## Lint codes

| Code | Meaning |
|---|---|
| `mx-component-unknown` | Component tag is neither defined nor imported |
| `mx-component-prop` | Unknown prop passed to a component |
| `mx-component-required` | Required prop missing at a call site |
| `mx-state-scope` | `morphState` is called inside a component body |
| `mx-shared-scope` | `morphShared` is exported at module scope |
| `mx-event-scope` | `morphEvent` is exported at module scope |
| `mx-api-removed` | Removed string-key/shared/event APIs are not used |
| `mx-effect-nested` | `morphEffect` must be a top-level component-body statement |
| `mx-css-load-deprecated` | `CSS.load()` — use `import "./x.css"` |
