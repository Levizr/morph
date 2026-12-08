# mx-ref-prop — `ref` Value Is Not a Local Handle

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

`ref` must be a bare handle declared with `const name = morphRef()` in the same
component body. Passing another expression, or a name that is not a handle of
this component, leaves codegen without a storage slot to attach:

```
error : mx-ref-prop : `ref={ notes }` on <textarea> does not name a `const notes = morphRef()` in this component
  hint: Declare the handle in the same component body
error : mx-ref-prop : `ref` on <div> must be a bare ref handle
  hint: Use `ref={handle}` with a `morphRef()` handle
```

## Example that triggers it

```tsx
function App() {
  const list = null
  return <div ref={list}>...</div>
}
```

```tsx
// A handle from a parent or module scope is not visible here.
const shared = morphRef()

function Row() {
  return <div ref={shared}>...</div>
}
```

## How to fix it

Declare the handle in the component that renders the element:

```tsx
function Row() {
  const row = morphRef()
  return <div ref={row}>...</div>
}
```

Passing refs through component props (`forwardRef`-style APIs) is not part of
the scroll-only ref surface. Attach the handle to a native element inside the
component that owns it.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-component](mx-ref-component.md) — `ref` on a component tag
- [mx-ref-scope](mx-ref-scope.md) — declaration in a nested scope
