# mx-js-syntax — Unhandleable Syntax Construct

**Severity:** error | **Blocks `morph build`:** yes

> **Status:** reported by `morph check`. The gate exits non-zero, so a
> clean `morph check` means no rejected syntax remains. Only probe-verified
> breakage is rejected — common JS spellings that lower correctly stay
> allowed.

## What this error means

Your code uses a syntax construct the translator cannot represent in C++.
The current set is:

- generators / `yield`
- the `with` statement
- labeled `break` / `continue`
- `import.meta` outside `import.meta.env` / `import.meta.env.KEY`, and
  dynamic `import()`. `import.meta.env` is a build-time constant object from
  `morph.config.json`; writes and updates to it are rejected.
- `namespace` blocks
- decorators
- regular expression literals (`/ab+c/`)
- rest parameters outside top-level module functions and class constructors,
  and destructuring rest patterns (`...[a, b]`)
- tagged templates whose tag is a member or computed expression, a dynamic
  function value other than a local function declaration/const arrow, a
  function expression, an `async`/generic function, a component, or carries
  explicit type arguments; fixed tags with more substitutions than
  parameters, and `String.raw(...)` calls without a template literal
- `arguments` outside a non-arrow function or class constructor that
  declares a rest parameter, in parameter defaults or `super(...)`
  arguments, when bound/assigned/updated, or when a fixed parameter's type
  cannot be boxed into a `JsValue`
- fixed-position spreads (`f(...a, b)`), spread into fixed-arity
  functions/constructors, calls missing fixed arguments, and a rest
  callable forwarded as a value (the variadic array helpers
  `push`/`unshift`/`splice`/`concat` and `Math.min`/`Math.max` are
  supported)
- JSX spread attributes whose keys are not statically known (call results,
  imported objects, parameters other than the component's typed `props`),
  any spread on a native element, and object-literal spreads with computed
  keys, methods, accessors, or nested spreads. Spread an inline object
  literal, the component's typed `props`, or a `const` initialized with an
  object literal; otherwise pass each attribute explicitly.
- `import * as ns` from runtime modules such as `morph`; namespace imports
  from source modules are supported for member reads, calls, `new`,
  statics, enum members, `typeof`, and `instanceof`, while bare namespace
  values, member writes, and namespaced JSX tags are rejected elsewhere
  (`mx-js-op` / `mx-tag`)
- C++ keywords used as binding names or class member names (`double`,
  `template`, `delete`, …)
- class expressions outside a module-scope direct `const`/`let` initializer
  (module-scope initializers lower to a named class; function-local and
  every other position are rejected)
- class declarations directly in a component body, duplicate function-local
  class names, a function-local class that shadows a module-scope class,
  and module-scope bindings initialized from a function-local class factory
  (the class type is local to its function; move the class to module scope
  or initialize the binding inside a function)
- class static initialization blocks (`static { … }`), `accessor`
  auto-accessor fields, and `#private in obj` brand checks
- computed reads/writes on a class instance (`instance[key]`,
  `instance[key] = value`), and `super` inside an object-literal method
- string/iterable destructuring (`const [a, b] = "hi"`), object rest from
  a class instance (`const { x, ...rest } = instance`), and destructuring
  in a classic `for` initializer (`for (const { a } = obj; …)`)
- async function-valued object properties (`{ cleanup: async () => … }` —
  stored functions are called synchronously and cannot return a `Task`)
- rest-parameter or generic function-valued object properties
  (`{ f: (...xs: number[]) => … }`, `{ f<T>(x: T) { … } }`)
- references to functions without typed parameters when stored as object
  values (`const f = (x) => x; const o = { f }`) — annotate the parameters
  or inline the closure at the property
- module-scope object properties that reference a function without a
  declared return type (`function f() { … } const o = { f }`) — global
  initializers run before the definition, so annotate the return type
- conditionally or logically selected function values
  (`{ f: cond ? a : b }`) — there is no single C++ callable type
- `for...in` with a destructuring binding (bind the key with a plain name,
  then destructure the value inside the loop body)
- Promise `.then` / `.catch` chains outside the supported statement-level
  `fetch(...).then(...).catch(...)` form inside an async function (one
  `.then` and/or one `.catch`, non-async callback with at most one plain
  parameter; use `async`/`await` and `try`/`catch` otherwise)
- Promise static shapes the eager lowering cannot represent:
  `Promise.resolve(fetch(...))`, nested `await`, promise-valued identifiers
  inside combinators, nested combinators, `new Promise(...)` inside
  combinators, `fetch` inside `Promise.race`/`Promise.any`, empty
  `race`/`any` arrays, spread/elided elements, `return Promise.resolve()`
  without a value, `Promise.resolve(...)` as the expression body of a
  fire-and-forget (`Task`/`void`) function, and `Promise.all` /
  `allSettled` / `race` / `any` outside the whole `await` of a `const`/`let`
  declaration or an expression statement inside an async function
- `JSON.parse` reviver and `JSON.stringify` replacer/space arguments
- trailing timer arguments on identifier, function-expression, or
  rest-parameter callbacks, or on arrow callbacks that declare more
  parameters than supplied arguments (use an inline arrow callback with no
  more parameters than trailing arguments; extra arguments are then
  evaluated and ignored)
- `let`/`const` reads before the declaration line (the temporal dead zone),
  including self-referential initializers such as `let x = x`
- destructured `var` declarations (`var { a } = obj`) and late `var`
  initializers that cannot start as `undefined` (arrow, function, class,
  or `new` expressions)
- enum forms that cannot inline exactly: mixed number/string members,
  fractional or computed initializers, `declare enum`, nested enums,
  string-named or computed member names, C++ keyword members or enum names,
  duplicate members, reverse mapping (`Color[0]`), computed/dynamic access,
  unknown members, assignment to a member, and using the enum name as a
  value

```
error : mx-js-syntax : enum object `Color` used as a value
  hint:  Access a member (`Color.Red`) or inline the underlying number/string; enums have no runtime object
  Learn more: https://morph.levizr.com/docs/errors/mx-js-syntax
```

These lower correctly and are **not** errors: optional chaining `?.`
(including a non-null assertion on the chain result, `a?.b!`), nullish
coalescing `??`, `for...in` over objects and arrays / `for...of`, `new.target`
in constructors and functions, `switch` on
strings, numbers, and mixed case values (JavaScript `===` semantics with
fallthrough), array spread, object spread and computed keys, getters and setters,
rest parameters on top-level module functions and class constructors,
plain and spread tails on direct calls to those callables (`f(1, ...xs)`,
including an empty tail), rest callables as `on*` handler refs or inside a
handler arrow,
tagged templates with local function/const-arrow/inline-arrow tags and
`String.raw`, the `arguments` object in rest functions/constructors
(including captured by lexically nested arrows),
plain-TS destructuring declarations, destructuring assignment, `for...of`
declaration and assignment patterns, destructuring at the top of a
component body, `var` hoisting with `undefined` initialization (including
block, loop, and component-body declarations), class declarations / `new`, module-scope class expressions
directly assigned to a `const`/`let`, module-scope TypeScript enums
(numeric and string, including `const enum`; member access inlines to its
value), type-only imports and exports,
default and optional parameters, arrow/function consts, data-only
object-literal consts, statement-level `fetch(...).then(...).catch(...)`
chains inside async functions, trailing timer arguments on inline arrow
callbacks, the supported Promise static shapes (`Promise.resolve(value)`,
awaited `Promise.all`/`allSettled` over array literals, and
`Promise.race`/`any` over already-settled values), and JSX list
expressions. `for...in` destructuring
is rejected; bind the key with a plain name and destructure inside the
loop body. Every JavaScript language and standard-library gap is committed
for implementation in the
[coverage plan](../future/javascript/coverage.md); browser globals remain
out of scope.

## Why Morph raises it

Each rejected construct needs hidden runtime machinery Morph omits on
purpose: generators need resumable frames; `with` needs dynamic scope;
labeled jumps have no C++ equivalent; `import.meta` fields other than the
build-time `env` map, and dynamic `import()`, need a runtime module loader;
namespaces
and decorators vanish in translation; regex literals have no
lowering yet. Enums are supported only when every member is a value the
build can evaluate and inline; a runtime enum object would need reverse
mapping and dynamic lookup, which no C++ type reproduces without changing
program meaning. Rest parameters lower only where call sites are statically
known, so forwarding them as values or declaring them in nested callables
has no C++ equivalent. `.then`/`.catch` outside the supported statement-level
`fetch` chain needs a general promise-chain runtime, JSON extra arguments
would be silently dropped, and timer arguments need an inline arrow
callback whose parameters can receive them. Supporting any of them
approximately would change program meaning — so each is rejected with an
explicit rewrite. See
[translator coverage](../future/javascript/coverage.md) for what is planned.

## Examples that trigger it

```tsx
// ❌ Mixed number/string enum — mx-js-syntax
enum Color { Red = 1, Green = "green" }
```

```tsx
// ❌ Closure stored in an object — mx-js-syntax
export default function App() {
  const save = () => console.log("saved");
  const handlers = { save };
  return <button onClick={handlers.save}>Save</button>;
}
```

```tsx
// ❌ Namespace import from a runtime module — mx-js-syntax
import * as morph from "morph";

export default function App() {
  return <div>{morph.morphState}</div>;
}
```

```tsx
// ❌ Rest parameter outside a module helper — mx-js-syntax
export default function App() {
  const collect = (...items: number[]) => items.length;
  return <div>{collect(1, 2)}</div>;
}
```

```tsx
// ❌ C++ keyword as a binding name — mx-js-syntax
export default function App() {
  const double = 2;
  return <div>{double}</div>;
}
```

```tsx
// ❌ Promise chain used as a value — mx-js-syntax
async function load() {
  const pending = fetch("https://api.example.com/data").then((r) => r.text())
  console.log(pending)
}
```

```tsx
// ❌ Promise combinator outside a supported await position — mx-js-syntax
async function load() {
  const pending = Promise.all([1, 2])
  console.log(pending)
}
```

```tsx
// ❌ Fire-and-forget arrow returning a promise value — mx-js-syntax
const load = async () => Promise.resolve(1)
```

## How to fix

| Instead of | Write |
|---|---|
| a mixed number/string enum, computed members, or `Color[0]` | a numeric or string enum whose members are build-time constants; access members as `Color.Red` |
| `/ab+c/` | plain string checks or a `.cpp` helper |
| `import * as morph from "morph"` | named runtime imports (`import { morphState } from "morph"`) |
| `...args` in an arrow, method, nested function, component, or destructuring pattern | `...args` on a top-level module function or class constructor, or an explicit array parameter |
| `f(...args)` into a fixed-arity function, or `f(...a, b)` with a spread before a fixed argument | a direct call to a rest-parameter function with spreads after every fixed argument, or pass each argument explicitly |
| a rest callable forwarded as a value (`const fn = f`, `return f`) | call it directly, use it as an `on*` handler ref, or call it inside a handler arrow |
| `const C = class { … }` | a module-scope direct `const`/`let` initializer (supported), or a class declaration |
| `{ handler: fn }` | keep `fn` as its own const and call it directly |
| `for (const [k] in object)` | `for (const k in object) { … }` — bind the key plainly; destructure the value inside the body |
| `for (const { a } = obj; …)` | declare `const { a } = obj` before the loop |
| `const [a, b] = "hi"` | index the string (`"hi"[0]`) or destructure an array |
| `const { x, ...rest } = instance` | read fields individually or copy them into a `JsObject` |
| `class C { static { … } }` | a static method called from module initialization |
| `class C { accessor x = 1 }` | an explicit getter/setter pair |
| `#x in obj` | `obj instanceof C` |
| `instance[key]` / `instance[key] = value` | read or assign a declared field (`instance.x`) |
| `super` inside an object-literal method | a class method that calls `super` |
| `fetch(...).then(...)` as a value | a statement-level chain inside an async function (supported), or `const r = await fetch(...)` inside `try`/`catch` |
| `Promise.all([...])` as a value | `const xs = await Promise.all([...])` inside an async function (supported), with `fetch(...)`, `Promise.resolve(value)`, or plain elements |
| `async () => Promise.resolve(value)` | `async (): Promise<T> => Promise.resolve(value)`, or `async function f(): Promise<T> { return Promise.resolve(value) }` |
| `JSON.parse(text, reviver)` | parse once, then transform the value |
| `JSON.stringify(value, replacer, 2)` | stringify the value, then format the result |
| `setTimeout(handler, ms, a, b)` (identifier callback) | `setTimeout((a, b) => handler(a, b), ms, a, b)` |
| generator / `yield` | a state machine with `morphState` |
| `with (o) { ... }` | explicit `o.` qualification |
| labeled `break`/`continue` | a flag variable or early return |
| `import.meta` (non-`env`) / `import()` | static imports and constants; use `import.meta.env.KEY` for configured build-time values |
| `namespace N { ... }` | exported functions and constants |
| a C++ keyword binding or member (`double`, `template`, `delete`, …) | rename the binding/field/method |
| decorators | inline the decorator's effect |

```tsx
// ✅ Supported enum: members inline to their values
enum Color { Red = 1, Green = 2 }
enum Tone { Warm = "warm", Cool = "cool" }

export default function App() {
  return <div>{Color.Red} {Tone.Warm}</div>;
}
```

Steps:

1. Match the flagged construct to the table rewrite.
2. For object-heavy or string-heavy logic, consider moving it to `.cpp`
   (see [native C++](../guides/native-cpp.md)).
3. Re-run `morph check`; only a clean check should be followed by a build.

## Tuning this rule

Do not disable this rule. These constructs have no native representation.

## See also

- [mx-js-op](mx-js-op.md) — unsupported operators
- [mx-js-global](mx-js-global.md) — browser globals and timers
- [mx-transpile](mx-transpile.md) — the general rule
- [How Morph Compiles JavaScript](../javascript/overview.md)
