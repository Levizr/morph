# mx-ref-component — `ref` on a Component

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

`ref` attaches a `morphRef()` handle to a native element. Components are not
native nodes, so putting `ref` on a capitalised tag is rejected:

```
error : mx-ref-component : `ref` on component <NoteList> is not supported
  hint: Attach the handle to a native element inside the component
```

## Example that triggers it

```tsx
import NoteList from './NoteList'

function App() {
  const list = morphRef()
  return <NoteList ref={list} />
}
```

## How to fix it

Put the handle on the scrolling native element inside the component that
renders it:

```tsx
function NoteList() {
  const list = morphRef()
  return <div className="list" ref={list}>...</div>
}
```

If callers need to trigger scrolling, expose an ordinary prop or event (for
example an `onScrollTop` callback) instead of forwarding a ref. Component ref
forwarding is not part of the API.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-prop](mx-ref-prop.md) — ref value is not a local handle
