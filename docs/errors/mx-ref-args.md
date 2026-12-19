# mx-ref-args — Invalid Ref or Scroll Arguments

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

A `morphRef()` or scroll call uses an argument shape the API does not accept:

- `morphRef()` takes no arguments.
- `scrollTo` and `scrollBy` accept either two numbers with an optional trailing
  `{ behavior }` object, or one browser-style options object (`left`, `top`,
  `behavior`).
- `scrollIntoView` takes at most one options object (`block`, `behavior`).
- Spread arguments are rejected on all of them.

```
error : mx-ref-args : `scrollTo` expects coordinates or an options object
  hint: Use `list.scrollTo(x, y)` or `list.scrollTo({ top: 0 })`
error : mx-ref-args : `scrollTo` with one argument must pass an options object
error : mx-ref-args : `scrollTo` with two arguments expects numeric coordinates
error : mx-ref-args : scroll options must be an object literal
error : mx-ref-args : `scrollIntoView` options must be an object literal
```

## Example that triggers it

```tsx
const list = morphRef({ behavior: "smooth" })
list.scrollTo(0)
list.scrollTo({ top: 0 }, 10)
list.scrollTo(0, 10, 5)
list.scrollIntoView("center")
```

## How to fix

```tsx
const list = morphRef()
list.scrollTo(0, 120)
list.scrollTo(0, 120, { behavior: "smooth" })
list.scrollTo({ top: 0, behavior: "instant" })
list.scrollBy(0, 40, { behavior: "instant" })
list.scrollBy({ top: 40, behavior: "smooth" })
list.scrollIntoView({ block: "center", behavior: "smooth" })
```

Direction arguments such as `scrollIntoView(true)` are rejected because the API
only exposes vertical alignment through `block`. Unknown option keys and
invalid option values are reported as [`mx-ref-option`](mx-ref-option.md).

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-option](mx-ref-option.md) — unsupported option keys or values
