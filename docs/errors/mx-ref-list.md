# mx-ref-list — `ref` Inside a Keyed List

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

A `morphRef()` handle is one storage slot attached to one element. Rendering
the same handle on every row of a keyed list would make all rows fight over
that slot, so `ref` inside list items is rejected:

```
error : mx-ref-list : `ref` on <div> inside a keyed list item is not supported
  hint: One handle cannot track many rows; move the ref outside the list
```

## Example that triggers it

```tsx
function App() {
  const row = morphRef()
  return (
    <div>
      {notes.map((note) => (
        <div key={note.id} ref={row}>{note.text}</div>
      ))}
    </div>
  )
}
```

## How to fix it

Attach the handle to the scroll container around the list and scroll the
container instead:

```tsx
function App() {
  const list = morphRef()
  return (
    <div className="list" ref={list}>
      {notes.map((note) => (
        <div key={note.id}>{note.text}</div>
      ))}
    </div>
  )
}
```

To reveal a specific row, compute its target offset and call `scrollTo` on the
container handle. Per-row handles are not supported.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-list-key](mx-list-key.md) — list item without `key`
- [mx-ref-scope](mx-ref-scope.md) — declaration in a nested scope
