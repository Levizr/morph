# mx-ref-member — Unknown Ref Member or Metric Called as a Method

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

A `morphRef()` handle only exposes the scroll surface. Any other member is
rejected, and metrics such as `scrollTop` are properties, not methods:

```
error : mx-ref-member : `list` has no member `nope`
  hint: Supported reads: scrollTop, scrollLeft, scrollWidth, scrollHeight, clientWidth, clientHeight; methods: scrollTo, scrollBy, scrollIntoView
error : mx-ref-member : `list.scrollTop` is a property, not a method
```

## Example that triggers it

```tsx
const top = list.scrollTop()
const rect = list.getBoundingClientRect()
```

## How to fix

Read metrics as properties and call only the documented methods:

```tsx
const top = list.scrollTop
const page = list.clientHeight
list.scrollTo(0, top + page)
```

Focus, layout rects, and pointer capture are intentionally not part of the ref
API. Use element events and CSS for those interactions.

## See also

- [Scrolling with refs](../elements/refs.md)
- [Scrolling with refs](../elements/refs.md)
- [mx-ref-call](mx-ref-call.md) — method referenced without calling it
