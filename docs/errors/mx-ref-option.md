# mx-ref-option — Unsupported `scrollIntoView` Option

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

`scrollIntoView` accepts one options object with a single key, `block`. Any
other key — including browser options such as `behavior` and `inline` — is
rejected, and the `block` value must be one of the four documented strings:

```
error : mx-ref-option : Unsupported `scrollIntoView` option `behavior`
  hint: Smooth scrolling is not supported; use the default instant jump
error : mx-ref-option : `scrollIntoView` `block` must be "start", "center", "end", or "nearest"
```

## Example that triggers it

```tsx
row.scrollIntoView({ behavior: "smooth" })
row.scrollIntoView({ inline: "center" })
row.scrollIntoView({ block: "top" })
```

## How to fix it

```tsx
row.scrollIntoView({ block: "center" })
row.scrollIntoView()
```

| Option | Accepted values | Default |
|---|---|---|
| `block` | `"start"`, `"center"`, `"end"`, `"nearest"` | `"nearest"` |

The jump is always instant, and only vertical alignment is configurable. Use
`scrollTo`/`scrollBy` if you need a specific offset instead of alignment.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-args](mx-ref-args.md) — wrong argument count or non-object options
