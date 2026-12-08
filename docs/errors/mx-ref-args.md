# mx-ref-args — Invalid Ref or Scroll Arguments

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

A `morphRef()` or scroll call uses an argument shape the API does not accept:

- `morphRef()` takes no arguments.
- `scrollTo(x, y)` and `scrollBy(dx, dy)` take exactly two numbers.
- `scrollIntoView()` takes at most one object literal, and no spread.

```
error : mx-ref-args : `morphRef()` takes no arguments
error : mx-ref-args : `scrollTo` expects 2 arguments (x, y)
error : mx-ref-args : `scrollIntoView` options must be an object literal
```

## Example that triggers it

```tsx
const list = morphRef({ behavior: "smooth" })
list.scrollTo(0)
list.scrollIntoView("center")
```

## How to fix

```tsx
const list = morphRef()
list.scrollTo(0, 120)
list.scrollIntoView({ block: "center" })
```

Direction arguments such as `scrollIntoView(true)` are rejected because the API
only exposes vertical alignment through `block`.

## See also

- [Scrolling with refs](../elements/refs.md)
- [Scrolling with refs](../elements/refs.md)
- [mx-ref-option](mx-ref-option.md) — unsupported option keys or values
