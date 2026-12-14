# morphRef

Creates an imperative handle for a native element. A ref lets component logic read scroll metrics and move a scrollable element without going through reactive state.

Morph refs are intentionally narrow today: they are for scroll access on native elements. They do not expose DOM nodes, layout geometry, focus APIs, or arbitrary imperative mutation.

## Signature

```tsx
function morphRef(): MorphRef
```

## Usage

```tsx
import { morphRef } from 'morph'

export default function App() {
  const list = morphRef()

  return (
    <div>
      <div className="list" ref={list}>
        {/* long content */}
      </div>
      <button onClick={() => list.scrollTo(0, 0)}>Back to top</button>
      <button onClick={() => list.scrollBy(0, 200)}>More</button>
    </div>
  )
}
```

Attach the handle to a native element with `ref={handle}`:

```tsx
<textarea ref={notes} rows={8} value={text} onChange={(e) => setText(e.value)} />
```

## Declaration Rules

| Rule | Why |
|---|---|
| Declare as `const name = morphRef()` at component top level | Codegen needs one stable handle location |
| No arguments | A ref is just a handle |
| One handle per declaration/name in a component | Avoid ambiguous attachment |
| Attach to one native element | One handle cannot track many nodes |

Examples rejected by `morph check`:

```tsx
const bad = morphRef(1)
const { a } = morphRef()
let list = morphRef()
```

## Supported Targets

`ref` works on native Morph elements, including scrollable containers and supported form controls such as `<textarea>`.

It is not supported on:

- components (`<MyCard ref={...} />`)
- keyed list items (one handle cannot represent many rows)

For list scrolling, attach the ref to the scroll container around the list.

## Scroll Metrics

All metrics are numbers in CSS pixels (rounded to whole pixels):

| Member | Description |
|---|---|
| `scrollTop` | Vertical scroll offset |
| `scrollLeft` | Horizontal scroll offset |
| `scrollWidth` | Full scrollable content width |
| `scrollHeight` | Full scrollable content height |
| `clientWidth` | Visible viewport width |
| `clientHeight` | Visible viewport height |

Read metrics as properties:

```tsx
<p>Scrolled {list.scrollTop} / {Math.max(0, list.scrollHeight - list.clientHeight)}</p>
```

For `<textarea>`, metrics describe the field's internal text scroller.

## Methods

### `scrollTo(x, y)`

Jumps to an absolute scroll position. Values are clamped to the valid range.

```tsx
list.scrollTo(0, 0)
list.scrollTo(0, 9999)
```

### `scrollBy(dx, dy)`

Moves relative to the current scroll position (also clamped).

```tsx
list.scrollBy(0, 40)
list.scrollBy(0, -40)
```

### `scrollIntoView(options?)`

Scrolls ancestors as needed so the element becomes visible.

```tsx
row.scrollIntoView()
row.scrollIntoView({ block: "center" })
```

Supported `block` values: `"start"`, `"center"`, `"end"`, `"nearest"` (default: `"nearest"`).

The scroll is instant. Smooth scrolling and extra positional arguments are not supported.

## Lifetime Behavior

- Before mount / after unmount, metric reads return `0`.
- Method calls on a stale handle are no-ops.
- A ref never keeps a destroyed node alive.

## Lint Codes

| Code | Meaning |
|---|---|
| `mx-ref-args` | Bad `morphRef()` / scroll method arguments |
| `mx-ref-binding` | Invalid declaration shape (`morphRef()` must bind a plain `const` identifier) |
| `mx-ref-duplicate` | Duplicate handle name in one component |
| `mx-ref-scope` | Declared outside component-body top level |
| `mx-ref-member` | Unknown member or metric called as a method |
| `mx-ref-call` | Method read without calling it |
| `mx-ref-option` | Unsupported `scrollIntoView` option/value |
| `mx-ref-prop` | `ref={...}` is not a handle from this component |
| `mx-ref-component` | `ref` attached to a component |
| `mx-ref-list` | `ref` attached inside a keyed list item |

See the [error reference](../errors/index.md) for details.

## Related

- [Scrolling with refs (elements guide)](../elements/refs.md)
- [State](./morphState.md)

## Coming Soon

Additional ref capabilities are planned, but not part of the current API. Until they ship, treat refs as scroll handles only and prefer declarative state/effects for everything else.
