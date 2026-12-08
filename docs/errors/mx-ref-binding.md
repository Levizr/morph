# mx-ref-binding — Invalid morphRef Assignment Target

**Severity:** error | **Blocks `morph build`:** yes

## What this error means

`morphRef()` must be assigned to a plain `const` identifier so codegen has one
stable storage location for the handle. Destructuring and member assignment are
rejected:

```
error : mx-ref-binding : `morphRef()` must be assigned to a plain identifier
  hint: Destructuring and member targets are not supported
```

## Example that triggers it

```tsx
const { list } = morphRef()
const handles = {}
handles.list = morphRef()
```

## How to fix

```tsx
const list = morphRef()
const row = morphRef()
```

Declare one handle per element you need to scroll and attach each with
`ref={handle}`.

## See also

- [Scrolling with refs](../elements/refs.md)
- [mx-ref-scope](mx-ref-scope.md) — declaration in a nested scope
