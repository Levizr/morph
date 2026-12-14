# mx-js-op — Unemittable Operator

**Severity:** error | **Blocks `morph build`:** yes

> **Status:** reported by `morph check`. `in`, `**`/`**=`, `&&=`/`||=`/`??=`, `>>>`/`>>>=`, and `void` lower to runtime helpers and stay allowed. `delete` is allowed on plain object properties with a provable receiver. `typeof` and `instanceof` lower for representable operands; unsupported operands and unsupported `delete` receivers error here.

## What this error means

Your code uses an operator shape the C++ translator cannot emit with
JavaScript semantics:

- `delete` on an array element, a bare variable, a nested member chain, an
  object literal, or a receiver that is not a provably plain, never-reassigned
  object binding;
- `typeof` on a name that has no runtime value (an interface, type alias,
  type-only import, bare namespace object, enum, or unsupported JS global);
- `typeof ns.Enum` on a namespace enum or writes/updates to namespace
  members (`ns.x = …`, `ns.x++`) — namespace members are read-only and
  enums inline to values;
- a bare namespace reference (`ns` without a member) — only member access
  has a C++ meaning;
- `instanceof` with a right-hand side that is not a declared/imported class
  or a supported builtin constructor, including a namespace member that is
  not a class.

```
error : mx-js-op : `typeof Shape` cannot be emitted: `Shape` is a type, not a value
  hint: Enums inline to their member values and interfaces/types have no runtime object
  Learn more: https://morph.levizr.com/docs/errors/mx-js-op
```

```
error : mx-js-op : `instanceof Promise` has no runtime counterpart
  hint: Right-hand side must be a class name or one of: Object, Array, Function, String, Number, Boolean, Date, RegExp, Map, Set, URL, URLSearchParams
```

## What is supported

`typeof value` works for values and constructors. It returns the JavaScript
tag for `undefined`, booleans, numbers, bigints, strings, functions, and
objects. `null`, arrays, objects, class instances, native types (Date,
RegExp, Map/Set, URL), and window handles report `"object"`; classes and
builtin constructors report `"function"`. Literal and otherwise statically
known operands are folded, and dynamic operands go through
`morph::js_typeof(...)` once, preserving evaluation order.

`value instanceof Target` works when `Target` is a class declared or
imported in the module, including inheritance and barrel re-exports, or one
of `Object`, `Array`, `Function`, `String`, `Number`, `Boolean`, `Date`,
`RegExp`, `Map`, `Set`, `URL`, or `URLSearchParams`. A namespace member
that is a class (`value instanceof ns.Class`) works the same way. Class
identity is RTTI-free: each emitted class carries a virtual token check and
delegates to its base class.

`typeof ns.member` works for namespace values, functions, and classes.
`ns.Enum.Member` inlines to the member's value, so the enum name itself has
no `typeof` tag.

Both operators lower in expressions, JSX text, conditions, list sources,
and event handlers.

`void expr` evaluates its operand exactly once for its side effects and
yields `undefined`; the value is usable in a binding, argument, or JSX
expression.

`>>>` and `>>>=` apply ToUint32 to both sides and yield a non-negative
number in `0..2^32-1`, matching JavaScript for negative, fractional, and
out-of-range inputs. Native numeric targets narrow the result explicitly.

`delete obj.key` and `delete obj[key]` work when `obj` is a `const`/`let`
binding initialised with an object literal (or annotated `{}` / `object`)
and never reassigned. Deletion reports `true`, including for a missing key.
Array element deletion stays rejected: `delete` is only lowered on plain
object bindings, and the checker does not track hole state through array
aliases and later assignments.

## Why rejected shapes stay rejected

- A TypeScript interface, type alias, type-only import, or enum name has no
  runtime object in Morph. Inventing one for `typeof` would return a tag
  for a value that JavaScript does not create at that point.
- `instanceof` needs a constructor identity. A value binding or an
  unsupported constructor such as `Promise` has no class token to compare
  against, so there is no correct native answer.
- `delete` needs a receiver whose C++ type is known to be a plain `JsObject`
  for the whole lifetime of the binding. Arrays can hold holes, but their
  deletion path is not lowered, class instances may not expose a removable
  property map, and a reassigned binding could hold a different shape later.
- Property deletion is not a memory operation in Morph: plain objects own a
  key/value map, while classes, arrays, collections, and native types have
  their own ownership rules.

Refusing is safer than approximating: numeric and identity bugs from
approximated operators would be nearly impossible to trace.

## Example that triggers it

```tsx
interface Shape {
  radius: number;
}

export default function App() {
  // ❌ Shape is a type, not a runtime value — mx-js-op
  const kind = typeof Shape;
  // ❌ Promise has no runtime constructor identity — mx-js-op
  const ok = 1 instanceof Promise;
  // ❌ Array element deletion is unsupported — mx-js-op
  const xs = [1, 2, 3];
  delete xs[0];
  return <div>{kind}</div>;
}
```

## How to fix

| Instead of | Write |
|---|---|
| `typeof SomeInterface` / `typeof SomeType` | test a real value, or use a discriminant field |
| `typeof SomeEnum` | use a member value (`SomeEnum.Member`) or a separate string discriminant |
| `x instanceof UnsupportedCtor` | a discriminant field / explicit kind flag |
| `delete xs[i]` | `xs.splice(i, 1)`, or `xs.filter((_, j) => j !== i)` |
| `delete obj.inner.k` | delete from a dedicated object binding (`const inner = obj.inner; delete inner.k`) |
| `delete target.k` on an unknown/class receiver | restructure state, or assign a sentinel value |

```tsx
// ✅ Discriminant instead of instanceof
type Shape = { kind: string; radius: number; side: number };

export default function App({ shape }: { shape: Shape }) {
  const area = shape.kind === "circle" ? 3.14159 * shape.radius ** 2 : shape.side ** 2;
  return <div>{area}</div>;
}
```

Steps:

1. Find the flagged operator and pick the rewrite from the table.
2. For array removal, use `splice`/`filter`; for plain objects, delete a
   property on a dedicated object binding.
3. Re-run `morph check`.

## Tuning this rule

Do not disable this rule. The rejected shapes have no correct native
emission; `typeof`/`instanceof` operands and `delete` receivers are checked
precisely so supported values, classes, and plain objects are never blocked.

## See also

- [mx-js-syntax](mx-js-syntax.md) — unsupported syntax constructs
- [mx-transpile](mx-transpile.md) — the general rule
- [Intent-Based Codegen](../guides/intent-based-codegen.md)
