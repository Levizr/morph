# mx-ref-option — Unsupported Scroll Option

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

A scroll call passes an option key or value the API does not accept:

- `scrollTo(options)` and `scrollBy(options)` accept `left`, `top`, and
  `behavior`. Trailing options after coordinates (`scrollTo(x, y, options)`)
  accept only `behavior`.
- `scrollIntoView(options)` accepts `block` and `behavior`.
- `behavior` must be `"auto"`, `"smooth"`, or `"instant"`.
- `block` must be `"start"`, `"center"`, `"end"`, or `"nearest"`.

```
error : mx-ref-option : Unsupported `scrollIntoView` option `inline`
  hint: Horizontal alignment is not configurable; use `block` and `behavior`
error : mx-ref-option : Unsupported `scrollTo` option `zoom`
  hint: Supported options: `left`, `top`, and `behavior`
error : mx-ref-option : `scrollTo` `behavior` must be "auto", "smooth", or "instant"
  hint: Use `{ behavior: "smooth" }` or `{ behavior: "instant" }`
error : mx-ref-option : `scrollIntoView` `block` must be "start", "center", "end", or "nearest"
```

## Example that triggers it

```tsx
row.scrollIntoView({ inline: "center" })
row.scrollIntoView({ block: "top" })
row.scrollIntoView({ behavior: "fast" })
list.scrollTo({ top: 0, zoom: 2 })
list.scrollBy(0, 40, { behavior: "fast" })
```

## How to fix it

```tsx
row.scrollIntoView({ block: "center" })
row.scrollIntoView({ block: "center", behavior: "smooth" })
list.scrollTo({ top: 0, behavior: "instant" })
list.scrollBy(0, 40, { behavior: "smooth" })
```

| Method | Option | Accepted values | Default |
|---|---|---|---|
| `scrollTo`, `scrollBy` | `left`, `top` | number | `0` |
| `scrollTo`, `scrollBy`, `scrollIntoView` | `behavior` | `"auto"`, `"smooth"`, `"instant"` | `"auto"` |
| `scrollIntoView` | `block` | `"start"`, `"center"`, `"end"`, `"nearest"` | `"nearest"` |

`left` and `top` are absolute positions on `scrollTo` and deltas on `scrollBy`;
omitted axes keep the current offset (for `scrollTo`) or stay unchanged (for
`scrollBy`). `behavior: "auto"` follows the element's CSS
`scroll-behavior`, while `"smooth"` and `"instant"` override it for that call.
Only vertical alignment (`block`) is configurable; `inline` is rejected.
Spread options and wrong argument shapes are reported as
[`mx-ref-args`](mx-ref-args.md).

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-args](mx-ref-args.md) — wrong argument count or non-object options
