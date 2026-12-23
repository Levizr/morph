# mx-component-children — Invalid Component Children

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

Nested content needs a compile-time children slot, declared on the
component and rendered inside it:

```
error : mx-component-children : component `<Card>` does not accept children
  hint: Declare `children: MorphChildren` on `Card` and render `{children}` inside it, or pass content through a typed prop instead
  Learn more: https://morph.levizr.com/docs/errors/mx-component-children
```

A component accepts children only when it declares a `children` prop
(`MorphChildren`) or destructures one untyped, and renders the slot:

```tsx
import type { MorphChildren } from 'morph'

export function Card({ children }: { children: MorphChildren }) {
  return <div>{children}</div>
}

export default function App() {
  // ✅ Card declares and renders the slot
  return <Card><text>nested</text></Card>
}
```

The identifier form works too: `function Card(props: { children: MorphChildren })`
renders `{props.children}`. Empty and comment-only children need no slot
anywhere — they render nothing:

```tsx
<Card title="empty"></Card>
<Card title="comment">{/* nothing */}</Card>
```

## Why Morph raises it

`children` is not a value. Morph substitutes the caller's JSX tree into
the slot at build time — with the caller's state, props, and imports —
so there is no runtime node to measure, iterate, pass to a function, or
store. Three shapes therefore fail:

- **No slot declared.** Nesting inside a component that never renders
  `{children}` would silently drop the content.
- **The slot as a value.** `{children.length}`, `children ? … : …`,
  `{children.map(…)}`, `title={children}`, or `children="…"` as an
  attribute all try to read a runtime value that does not exist.
- **A slot with nothing behind it.** Pages (`route.mx`) and the entry
  component receive no children, so declaring or rendering one there
  is rejected (`layouts` are the components that receive pages).

Gating is fine — the condition belongs to the wrapping component, the
content stays the caller's:

```tsx
export function AuthLayout({ children }: { children: MorphChildren }) {
  const [signedIn, setSignedIn] = morphState(false)
  return (
    <div>
      {signedIn ? children : <Login onDone={() => setSignedIn(true)} />}
    </div>
  )
}
```

Wrappers can forward their own slot (`<Inner>{props.children}</Inner>`),
and an ordinary wrapper component may also render the slot more than once —
each render builds a fresh copy of the caller's tree.

Persistent [`layout.mx`](../guides/layouts.md) files are stricter: a layout
accepts no props beyond `children`, must not export `windowConfig`, and must
render its page slot **exactly once**, outside `.map()`, because the page is
mounted as the layout segment's single child.

## How to fix

1. Add `children: MorphChildren` to the component's props (or destructure
   `children` untyped).
2. Render `{children}` (or `{props.children}`) where the nested content
   belongs — gating with `&&` or a ternary is welcome.
3. Remove any value-style use of the slot; pass data through ordinary
   typed props instead.
4. Re-run `morph check`.

Content that is data rather than markup still travels through typed
props, exactly as before:

```tsx
export function Card(props: { title: string, body: string }) {
  return (
    <div>
      <text>{props.title}</text>
      <text>{props.body}</text>
    </div>
  )
}
```

## Tuning this rule

Do not disable this rule. The slot is substituted at compile time;
bypassing the check only moves the failure to `morph build`.

## See also

- [mx-component-prop](mx-component-prop.md) — unknown prop on a component
- [mx-component-required](mx-component-required.md) — missing required prop
- [Layouts & Route Groups](../guides/layouts.md) — `layout.mx` contract, persistent state, and route groups
- [Reusable Components](../elements/components.md#children) — component children slot reference
