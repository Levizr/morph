# Scrolling with refs

`morphRef()` creates a handle for a native element so JavaScript can read its
scroll metrics and move it. Refs are scroll-only: they do not expose the DOM,
focus, or layout geometry, and they never keep a destroyed node alive.

```tsx
import { morphRef } from 'morph'

export default function App() {
  const list = morphRef()

  return (
    <div>
      <div className="list" ref={list}>...</div>
      <button onClick={() => list.scrollTo(0, 0)}>Back to top</button>
      <button onClick={() => list.scrollBy(0, 200)}>More</button>
    </div>
  )
}
```

The handle is attached when the element mounts. When the element unmounts the
handle goes stale and every read returns `0`; calls become no-ops instead of
touching freed memory.

## Declaring a handle

Handles must be declared at the top level of a component body:

```tsx
const handle = morphRef()
```

`morphRef()` takes no arguments and must be assigned to a plain identifier.
Destructuring, duplicate names, and declarations in nested scopes are rejected
by `morph check` so codegen always has one stable storage location.

Attach a handle to exactly one native element with `ref={handle}`:

```tsx
<textarea ref={notes} rows={8} value={text} onChange={(e) => setText(e.value)} />
```

`ref` is not supported on components, and a handle cannot be attached inside a
keyed list item — one handle cannot track many rows. Move the handle to the
scroll container around the list instead.

## Metrics

All metrics are numbers in CSS pixels, rounded to whole pixels:

| Member | Description |
|---|---|
| `scrollTop` | Vertical scroll offset. |
| `scrollLeft` | Horizontal scroll offset. |
| `scrollWidth` | Full scrollable content width. |
| `scrollHeight` | Full scrollable content height. |
| `clientWidth` | Visible viewport width. |
| `clientHeight` | Visible viewport height. |

Read them as properties — `notes.scrollTop`, not `notes.scrollTop()`:

```tsx
<p>Scrolled {list.scrollTop} of {list.scrollHeight - list.clientHeight}</p>
```

For `<textarea>`, the metrics describe the field's internal text scroller, so
`scrollHeight` grows with wrapped lines and `scrollTop` follows wheel,
scrollbar, and caret scrolling.

## Methods

`scrollTo`, `scrollBy`, and `scrollIntoView` accept browser-style options.
`behavior` controls the motion per call:

| `behavior` | Result |
|---|---|
| `"auto"` (default) | Follow the element's CSS `scroll-behavior` — instant unless it is `smooth`. |
| `"smooth"` | Glide to the target even when CSS says `scroll-behavior: auto`. |
| `"instant"` | Jump immediately, overriding CSS `scroll-behavior: smooth`. |

### `scrollTo(x, y, options?)` / `scrollTo(options)`

Moves to an absolute offset. Values are clamped to the scrollable range, so
`scrollTo(0, 9999)` goes to the bottom. The options-object form accepts `left`,
`top`, and `behavior`; omitted axes keep their current offset. Positional calls
take an optional trailing `{ behavior }` object:

```tsx
notes.scrollTo(0, 0)     // top
notes.scrollTo(0, 9999)  // bottom
notes.scrollTo(0, 9999, { behavior: "smooth" })
notes.scrollTo({ top: 9999, behavior: "smooth" })
notes.scrollTo({ top: 0, behavior: "instant" })
```

### `scrollBy(dx, dy, options?)` / `scrollBy(options)`

Moves relative to the current offset, clamped the same way. The options-object
form accepts `left`, `top` (as deltas), and `behavior`:

```tsx
notes.scrollBy(0, 40)   // down one notch
notes.scrollBy(0, -40)  // up one notch
notes.scrollBy({ top: 40, behavior: "smooth" })
notes.scrollBy(0, 40, { behavior: "instant" })
```

### `scrollIntoView(options?)`

Scrolls the element into view by walking **every** scrollable ancestor, so a
row inside a nested scroller is revealed at each level. With no arguments it
uses `{ block: "nearest" }`, which only moves an ancestor when the element is
outside its viewport.

| Option | Values | Default |
|---|---|---|
| `block` | `"start"`, `"center"`, `"end"`, `"nearest"` | `"nearest"` |
| `behavior` | `"auto"`, `"smooth"`, `"instant"` | `"auto"` |

```tsx
row.scrollIntoView({ block: "center" })
row.scrollIntoView({ block: "center", behavior: "smooth" })
```

Horizontal alignment and direction arguments are not part of the API:
`inline` and positional booleans such as `scrollIntoView(true)` are rejected at
compile time.

## Smooth scrolling

CSS `scroll-behavior: smooth` on a scrolling element makes both wheel notches
and programmatic scrolls (`scrollTo`, `scrollBy`, `scrollIntoView`) glide
toward their target. Programmatic calls override that per call: pass
`behavior: "instant"` to jump on a smooth element, or `behavior: "smooth"` to
glide on an auto element. `behavior: "auto"` follows the computed CSS value.
Thumb dragging and scrollbar track paging stay instant.

```css
.transcript {
  overflow-y: auto;
  scroll-behavior: smooth;
}
```

## API reference

See [`morphRef` API reference](../api/morphRef.md) for the API summary and current limitations.

## Why a handle instead of an ID?

The handle is a compile-time checked reference, not a selector. The compiler
knows its element, so no lookup runs at scroll time, and a destroyed element
can never be reached through a stale handle. That is also why the API is
intentionally small: add a member only when the native node can implement it
correctly for every element type.

## Lint codes

| Code | Meaning |
|---|---|
| [`mx-ref-args`](../errors/mx-ref-args.md) | Bad `morphRef()` / scroll argument shape. |
| [`mx-ref-binding`](../errors/mx-ref-binding.md) | `morphRef()` was not assigned to a plain identifier. |
| [`mx-ref-duplicate`](../errors/mx-ref-duplicate.md) | Two handles share a name in one component. |
| [`mx-ref-scope`](../errors/mx-ref-scope.md) | The declaration is not at component-body top level. |
| [`mx-ref-member`](../errors/mx-ref-member.md) | Unknown member, or a metric called as a method. |
| [`mx-ref-call`](../errors/mx-ref-call.md) | A method was read without calling it. |
| [`mx-ref-option`](../errors/mx-ref-option.md) | Unsupported scroll option or option value. |
| [`mx-ref-prop`](../errors/mx-ref-prop.md) | `ref={...}` does not name a handle from this component. |
| [`mx-ref-component`](../errors/mx-ref-component.md) | `ref` was attached to a component. |
| [`mx-ref-list`](../errors/mx-ref-list.md) | `ref` was attached inside a keyed list item. |
