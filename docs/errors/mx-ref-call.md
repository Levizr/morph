# mx-ref-call — Ref Method Used as a Value

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

`scrollTo`, `scrollBy`, and `scrollIntoView` are methods. Reading one without
calling it is rejected because the handle cannot be passed around as a DOM
method object:

```
error : mx-ref-call : `list.scrollTo` is a method, not a value
  hint: Call it as `list.scrollTo(...)`
```

## Example that triggers it

```tsx
const go = list.scrollTo
go(0, 100)
```

## How to fix

Call the method on the handle:

```tsx
function toTop(): void {
  list.scrollTo(0, 0)
}

<button onClick={toTop}>Top</button>
```

Event handlers can close over the handle directly; no `.bind()` or extraction
is needed.

## See also

- [Scrolling with refs](../elements/refs.md)
- [Scrolling with refs](../elements/refs.md)
- [mx-ref-member](mx-ref-member.md) — metrics are properties, not methods
