# mx-ref-scope — morphRef Outside the Component Body

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

`morphRef()` must be declared as `const name = morphRef()` directly at the top
level of a component body. Declarations inside callbacks, branches, loops, or
module scope cannot be lowered to a stable per-mount handle:

```
error : mx-ref-scope : `morphRef()` must be declared as `const name = morphRef()` at the top level of a component
  hint: Move the declaration into the component body (not inside a callback, branch, or loop)
```

## Example that triggers it

```tsx
function setup() {
  const list = morphRef()
}

export default function App() {
  if (true) {
    const list = morphRef()
  }
  return <div>Hello</div>
}
```

## How to fix

```tsx
export default function App() {
  const list = morphRef()

  return (
    <div>
      <div className="list" ref={list}>...</div>
    </div>
  )
}
```

Declare the handle once in the component body and pass it to event handlers
through closure, exactly like a `morphState` setter.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-list](mx-ref-list.md) — one handle cannot track list rows
