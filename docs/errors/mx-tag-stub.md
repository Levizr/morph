# mx-tag-stub — Unimplemented Element (Retired)

**Severity:** warning | **Blocks `morph build`:** no

> **Status:** retired. No registered element is a stub anymore, so `morph check`
> no longer emits this code. It stays documented so old warnings and links make
> sense.

## What this error used to mean

The tag was registered so JSX parsed, but its native control behavior was still
under construction. The build rendered the element as a plain container and
warned:

```
warning : mx-tag-stub : Tag <select> is registered but not fully implemented
  hint: Use <div> with custom handling instead of <select>
  Learn more: https://morph.levizr.com/docs/errors/mx-tag-stub
```

## Current behavior

The former stub tags are implemented:

| Element | Shipped behavior |
|---|---|
| `<input>` | Caret, selection, undo/redo, clipboard, validation attributes |
| `<textarea>` | Soft wrapping, multi-line editing, wheel/scrollbar scrolling, `morphRef()` metrics |
| `<select>` | Native option popup with keyboard navigation |

See [Which HTML Elements Morph Supports](../elements/overview.md) for the full
list and attribute tables. `mx-tag-stub` is no longer reported for any tag; an
unknown tag is still [`mx-tag`](mx-tag.md).

## See also

- [mx-tag](mx-tag.md) — tag does not exist at all
- [Scrolling with refs](../elements/refs.md) — `morphRef()` scroll handles
- [Which HTML Elements Morph Supports](../elements/overview.md)
