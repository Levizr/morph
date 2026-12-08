# mx-ref-duplicate — Duplicate Ref Handle

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

Two `morphRef()` declarations in the same component use the same name. A handle
is a single storage slot per declaration, so duplicate names would make both
declarations write the same slot.

```
error : mx-ref-duplicate : Duplicate ref handle `list` in component `App`
  hint: Declare each `morphRef()` handle only once
```

## Example that triggers it

```tsx
const list = morphRef()
const list = morphRef()
```

## How to fix

Give each handle its own name, and attach each to one element:

```tsx
const list = morphRef()
const notes = morphRef()

<div ref={list}>...</div>
<textarea ref={notes} />
```

Two elements cannot share one handle: use one handle per scrolling container.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-prop](mx-ref-prop.md) — attaching an unknown handle
