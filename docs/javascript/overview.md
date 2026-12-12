# JavaScript / TypeScript Overview

Morph compiles component logic from TypeScript/JavaScript to C++ at build time. There is no interpreter — code runs as native machine code.

## How It Works

When you write:

```tsx
const [count, setCount] = morphState(0)
```

Morph's TS→C++ translator (the `morpher` crate) converts this to equivalent C++ using Oxc. The translated code uses Morph's native runtime types (`JsValue`, `JsString`, `Signal<T>`, etc.) and runs directly in the compiled binary.

In **dev mode**, the translated logic is compiled to a shared library (`logic.<hash>.so`) loaded via `dlopen`. Hot reload re-wires signals and effects in place without restarting the window.

In **build mode**, the translated logic is compiled directly into the production binary.

## Importing the Morph Module

Every `.mx` file starts by importing from `morph`:

```tsx
import { CSS, morphState, morphEffect, morphRef } from 'morph'
```

Other common imports include `morphShared`, `morphEvent`, `morphRef`, `useWindow`, and runtime APIs such as `morphStorage` / `morphClipboard` / `morphDialog`:

```tsx
import { morphRef, morphShared, useWindow } from 'morph'
```

This module is provided by `node_modules/morph/index.d.ts` — it ships with every `morph new` project and gives the editor autocomplete and type checking.

Common APIs include `morphState`, `morphEffect`, `morphRef`, `morphShared`, `morphEvent`, `CSS`, window APIs, and platform helpers such as `morphStorage`, `morphClipboard`, and `morphDialog`.

## Supported TypeScript Surface

### Declarations

- `const`, `let`, `var` with type annotations
- `var` hoisting: a `var` binding is function-scoped and starts as
  `undefined`, so `console.log(x); var x = 1` prints `undefined` and then
  `1`; block and `for` declarations stay visible after their block
- Imported module side effects: bare top-level statements and late `var`
  declarations run once when the module initializes, dependency-first and
  in import order; cycles re-enter a module as a no-op
- Temporal dead zone: `let`/`const` reads before the declaration line are
  rejected by `morph check` (JS throws a `ReferenceError`), including
  self-referential initializers such as `let x = x`
- Late-assigned bindings: `let x;` and `let x = null/undefined` read
  `undefined` until the first assignment, then hold any JS value — number,
  string, boolean, object, array, or window handle — with real operator
  semantics and no type annotation. Late-assigned window handles keep
  resolving the current window on every use (see
  [Window handles](../api/windows.md#late-assigned-handles))
- `function` declarations and expressions
- Rest parameters on top-level module functions and class constructors
  (`function f(...args)`, `constructor(base, ...items)`), with fixed
  parameters allowed before the rest element. Rest parameters must bind a plain
  identifier (`...args`, not a destructuring pattern) and are rejected in
  arrows, methods, nested functions, and components.
- Tagged templates whose tag is a top-level function declaration, a const
  arrow/function, or an inline arrow (`tag\`a${x}b\``). The tag is evaluated
  first, then the strings array (cooked segments plus `.raw` raw segments),
  then each substitution left to right. Tags may take fixed parameters, a
  rest parameter, or both; rest tags receive the strings array followed by
  the packed substitutions. `String.raw` is supported as a builtin tag.
  Member/computed/dynamic tags, function-expression/async/generic tags,
  component tags, explicit type arguments, and substitutions beyond a fixed
  tag's arity are rejected by `morph check`.
- `arguments` inside non-arrow functions and class constructors that declare
  a rest parameter: it is a real `JsArray` of the call's values (fixed
  parameters followed by the rest tail), so `.length`, indexing, `.join`,
  and other array methods keep JS semantics. Arrows capture the enclosing
  function's `arguments`; parameter defaults, binding/assignment to the
  name, `arguments` in `super(...)` arguments, and functions without a rest
  parameter are rejected by `morph check`.
- `import * as ns` namespace imports from source modules: member reads,
  calls, `new ns.Class(...)`, static fields/methods/accessors, enum members,
  `typeof ns.fn`/`typeof ns.Class`, and `instanceof ns.Class` resolve to the
  defining module's C++ namespace. Re-exports, including `export *` and
  renamed exports, are followed. Namespace members work in module
  initializers, JSX text/conditions/lists/attributes, and event handlers.
  Bare namespace values, member writes/updates (`ns.x = …`, `ns.x++`),
  namespaced JSX tags (`<ns.Card />`), `typeof ns.Enum`, and `instanceof`
  against a non-class member are rejected; namespace imports from runtime
  modules (`morph`) are also rejected.
- Call/constructor spread on rest callables: `f(...args)` and
  `new C(...args)` pass plain values and spreads after every fixed
  argument and pack the whole tail into one `JsArray` in source order.
  A rest callable may be called directly, used as an `on*` handler ref,
  invoked inside a handler arrow, or called from JSX text/condition/list
  expressions; it cannot be forwarded as a value.
  Fixed-position spreads (`f(...a, b)`) and spread into fixed-arity
  functions/constructors are rejected.
- Arrow functions (`() => {}`)
- Arrow/function expressions assigned to consts (inside components and at
  module scope)
- `async` / `await` (C++20 coroutines; see [Async & Networking](async.md))
- `fetch()` with `method`/`headers`/string `body` request options and the
  full `Response` API (`status`, `ok()`, `statusText`, `headers.get/has`,
  `text()`, `json()`, `arrayBuffer()`, `clone()`); see
  [Async & Networking](async.md#request-options)
- Destructured object/array parameters in function declarations, expressions,
  arrows, methods, function-prop callbacks, and `.on()` event handlers
  (lowered to one synthetic argument plus local bindings)
- Destructuring assignments (`[a, b] = ...`, `({ c } = o)`) with defaults,
  rest elements, computed keys, nested patterns, and member targets
- `for...of` declaration and assignment patterns, such as
  `for (const [key, value] of Object.entries(object))`
- Object/array literal consts, including nested object member access
- Classes with constructors, methods, `super()`, `this`, inferred or annotated fields, `static` and `#private` members, constructor parameter properties, getters/setters, and module-scope class expressions in direct `const`/`let` initializers. Class static initialization blocks, `accessor` auto-accessors, `#private in obj` brand checks, computed reads/writes on class instances, and `super` in object-literal methods are rejected by `morph check`
- Interfaces and type aliases
- Type-only imports and exports (`import type`, inline `type`, `export type`)
- Module-scope TypeScript `enum` declarations (numeric and string), including
  `const enum` and re-exported enums. Members lower to their JavaScript
  values at every use site: there is no runtime enum object, reverse
  mapping (`Color[0]`), dynamic lookup, unknown member, or assignment to a
  member. Enum annotations map to `int64_t` (numeric) or `JsString`
  (string), and every member initializer must be a whole number or string
  constant evaluable at build time (see
  [coverage](../future/javascript/coverage.md#5b--typescript-enums))

### Type Annotations

| TypeScript | C++ |
|---|---|---|
| `int`, `int32`, `int64` | `int32_t` / `int64_t` (stack, proven range) |
| `float`, `double` | `float` / `double` (stack) |
| `string` | `std::string` (stack) or `JsString` if dynamic |
| `boolean` | `bool` (stack) |
| `any` | `JsValue` |
| `MouseEvent` | `MorphEvent*` |
| `Element`, `HTMLElement` | `MorphNode*` |
| `Promise<T>` | `morph::Result<T>` |
| `Promise<void>` | `morph::Task` |

### Statements

`if`/`else`, `while`, `for`, `do-while`, `switch`/`case`/`default` (string, number, and mixed case values with JavaScript `===`, fallthrough, and `default`), `try`/`catch`/`throw`, `return`, `break`, `continue`

Inside a component body, statements written between the declarations (branches, loops, calls) lower into a setup effect that re-runs when the state it reads changes — see [Locals Reassigned in the Component Body](./state.md#locals-reassigned-in-the-component-body).

### Expressions

Binary (`+`, `-`, `*`, `/`, `**`, `===`, `!==`, `==`, `!=`, `<`, `>`, etc.), unary (`!`, `-`, `++`, `--`), ternary (`? :`), template literals, array/object literals (including object spread `{ ...base }` and computed keys `{ [key]: value }`), `new`, member access, function calls, rest-argument spread tails (`f(1, ...xs)` on rest callables), optional chaining / nullish coalescing (including a non-null assertion on the chain result, `a?.b!`), and logical assignments `&&=`, `||=`, `??=`. Object literals can store functions (`{ handler: save }`, `{ greet() { return this.name } }`): values become callable carriers, so captures, arguments, and method `this` survive storage and invocation. Inline arrows/function expressions and method shorthand work directly; referenced functions need typed parameters (and a declared return type at module scope), while async, rest-parameter, generic, and conditionally selected function values are rejected with [mx-js-syntax](../errors/mx-js-syntax.md).

### JS Runtime Semantics

- Truthiness (same rules as JS — `0`, `NaN`, `""`, `null`, `undefined`, `false` are falsy)
- Exponentiation (`**`, `**=`) coerces both sides with `ToNumber`; logical assignments (`&&=`, `||=`, `??=`) short-circuit and only test `null`/`undefined` for `??=`
- `==` / `!=` with JS coercion rules, `===` / `!==`, relational operators — on native and `Js*` types alike (see [How JavaScript Comparisons Work in Morph](./js-comparisons.md))
- String concatenation (`"" + x`)
- Late-assigned bindings (`let x; … x = ...`) keep JS value semantics
  through every operator: `+` concatenates when either side is a string,
  `-` / `*` / `/` / `%` coerce with `ToNumber`, and `++` / `--`, compound
  assignment, unary `+` / `-` / `~`, and bitwise/shift operators follow JS
  conversions instead of requiring a native numeric slot
- Initialized bindings widen when a later assignment changes value class
  (`let x = 0; x = "hi"`), including `number | string`, `any`, and
  `unknown` annotations; mixed numeric classes widen to `JsNumber`
- Class fields infer their type from initializers and `this.field` /
  `ClassName.field` writes; conflicting assignments widen the field to
  `JsLateValue`, and static/private members and accessors keep JS access
  rules
- Array `push`/`pop`/index access, plus `map`, `filter`, `forEach`, `reduce`, `reduceRight`, `find`, `findIndex`, `findLast`, `findLastIndex`, `some`, `every`, `sort`, `toSorted`, `toReversed`, `toSpliced`, `with`, `copyWithin`, `splice`, `shift`, `unshift`, `fill`, `flat`, `flatMap` on arrays and `JsArray` (callbacks receive `(item)`, `(item, index)`, or `(item, index, array)`)
- Rest parameters lower to one `JsArray`; every call site packs the entire tail (plain values and spreads, including an empty tail) left to right. Fixed parameters before the rest keep their normal argument slots, and a constructor's fixed parameters stay in scope in its body.
- Tagged templates lower the tag first, build the strings array with `morph::js_template_strings` (cooked values plus `.raw`), then evaluate substitutions in order before calling the tag. Rest tags receive the strings array plus a packed `JsArray` of substitutions. `arguments` lowers to a packed `JsArray` in rest functions/constructors; arrows capture the enclosing binding. `string[]`/`Array<string>` values track their element type, so indexed reads concatenate like JS instead of assuming a number.
- Object `has`/`keys`/index access
- String methods on both `JsString` and native `std::string`: `trim`, `toUpperCase`, `toLowerCase`, `indexOf`, `substring`, `slice`, `replace`, `charAt`, `at`, `codePointAt`, `concat`, plus `split`, `startsWith`, `endsWith`, `includes`, `repeat`, `padStart`, `padEnd`; `String.fromCharCode` and `String.raw` tagged templates are supported on the builtin. Natives lower to `morph::str::*` helpers, chains nest (see [Native C++ Types](./native-types.md#js-methods-on-natives))
- Number `.toString()` on native `int`/`double` (lowers to `morph::str::to_string`)
- `Math` constants (`PI`, `E`, `LN2`, `LN10`, `LOG2E`, `LOG10E`, `SQRT1_2`, `SQRT2`) and functions (`min`, `max`, `abs`, `floor`, `ceil`, `round`, `trunc`, `sign`, `pow`, `sqrt`, `cbrt`, `exp`, `expm1`, `log`, `log2`, `log10`, `log1p`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sinh`, `cosh`, `tanh`, `hypot`, `fround`, `random`); arguments coerce through `Number()` (see [Runtime Types](./types.md#math))
- `Date`: `new Date(...)` (epoch milliseconds, ISO text, or local calendar parts), `Date.now()`, `Date.parse(text)`, `getTime`/`valueOf`, `toISOString`, and local/UTC getters. Invalid dates report `NaN` and `toISOString()` throws a catchable `RangeError`; timezone-aware formatting and setters are rejected (see [Runtime Types](./types.md#date))
- `RegExp`: literals with no flags or `i`, bound to a local and used directly or through an alias; `.test(text)` and `.exec(text)`, with array-like exec results (`m[0]`, `m.index`, `m.input`, `m.length`). Patterns match UTF-16 code units, `.` excludes all JS line terminators, and `\s` covers JS whitespace. Lookbehind, named groups, backreferences, property escapes, other flags, and generic value positions are rejected (see [Runtime Types](./types.md#regexp))
- `Map`/`Set`: `new Map()`/`new Set()` with an optional array literal, insertion-ordered `get`/`set`/`add`/`has`/`delete`/`clear`/`size`, `keys`/`values`/`entries`, `for...of`, and `forEach`. Keys use SameValueZero (`NaN` matches, objects by identity); aliases share storage. Annotations, parameters, returns, exports, class fields, and generic value positions are rejected (see [Runtime Types](./types.md#map--set))
- TypeScript enums: `Color.Red` inlines to the member's number or string, so arithmetic, comparison, template interpolation, annotations, imported/re-exported enums, and use inside JSX text/handlers all keep JavaScript semantics. Numeric members auto-increment and may use unary `+`/`-`/`~`, arithmetic, shifts/bitwise operators, and earlier member references; string members take string literals. `const enum` lowers exactly like a regular enum. Rejected forms are listed under [What's Not Supported Yet](#whats-not-supported-yet)
- `Object.assign`/`fromEntries`/`hasOwn` and `Array.from`/`of`: assign object, array, and `JsValue` sources in order; build objects from `[key, value]` pairs, `Map`s, and `Set`s; test own properties on objects, arrays, and `JsValue`s; copy arrays, strings, array-likes, `Map`s, `Set`s, and `JsValue`s; and build arrays from values. Mapping callbacks and spread on these statics are rejected (see [Runtime Types](./types.md#object--array-statics))
- `String`/`Number` helpers: `String.at`/`codePointAt`/`concat`, `String.fromCharCode`, `String.raw` tagged templates, `Number.MAX_SAFE_INTEGER`/`MIN_SAFE_INTEGER`/`EPSILON`/`MAX_VALUE`/`MIN_VALUE`/`POSITIVE_INFINITY`/`NEGATIVE_INFINITY`/`NaN`, `Number.isSafeInteger`, `Number.parseInt`/`parseFloat`, and `Object.hasOwnProperty` (see [Runtime Types](./types.md#string--number-extras))
- `URL`/`URLSearchParams`: parse absolute URLs and relative references, read URL fields (`href`, `protocol`, `host`, `pathname`, `search`, `hash`, `origin`, …), and mutate `url.searchParams` with `append`/`set`/`delete`/`sort`. URL field assignment and unsupported members are rejected (see [Runtime Types](./types.md#url--urlsearchparams))
- `Array.push` on both `JsArray` (`.push`) and `std::vector` (`.push_back`); multi-argument `push`, `unshift`, and `splice` accept spread elements. `.length` on vectors, arrays, and strings alike (`.size()` where native)
- Console output: `console.log` / `console.warn` / `console.error` / `console.info` / `console.debug` print natively (visible in the DevTools **Logs** tab); `console.assert` prints only when its condition is falsy and returns `undefined`
- `morphStorage` (imported from `'morph'`): synchronous per-app persistent string storage through `getItem`/`setItem`/`removeItem`/`clear`/`key`/`length()`. The API is method-only, writes are atomic, and the store is capped at 1 MiB. `localStorage` remains a rejected browser global (see [`morphStorage`](../api/morphStorage.md))
- `morphClipboard` (imported from `'morph'`): synchronous OS clipboard text and HTML through `readText()`/`writeText(value)` and `readHtml()`/`writeHtml(value)`, plus `hasHtml()`. The API is method-only and permission-free; with no live window reads return `""` and booleans report `false`. `navigator.clipboard` remains a rejected browser global (see [`morphClipboard`](../api/morphClipboard.md))
- `morphDialog` (imported from `'morph'`): synchronous native file and message dialogs through `isAvailable`, `showOpen`, `showSave`, `showMessage`, `showConfirm`, and `showPrompt`. Options are validated object literals, results are strings/booleans, and headless runs or a missing window report the documented fallback. Native backends cover Linux (`zenity`), macOS (AppKit), and Windows (Win32). Browser `alert`/`confirm`/`prompt` remain rejected (see [`morphDialog`](../api/morphDialog.md))
- `requestAnimationFrame` / `cancelAnimationFrame`: one-shot callbacks scheduled for the next runtime frame. Callbacks receive a millisecond timestamp from app start, share the frame timestamp, and can be cancelled by handle. Synchronous inline and named zero/one-parameter callbacks lower; async callbacks, multi-parameter callbacks, spreads, first-class uses, and non-handle cancellation arguments are rejected (see [`requestAnimationFrame`](../api/requestAnimationFrame.md))
- JS global helpers: coercing `isNaN`/`isFinite`, `encodeURI`/`encodeURIComponent`/`decodeURI`/`decodeURIComponent`, `atob`/`btoa`, `structuredClone` with cycle and alias preservation, `queueMicrotask` with FIFO checkpoints, `crypto.randomUUID`, and `console.debug`/`assert`. Accepted inputs keep JavaScript coercion, return values, and error objects; unsupported arities, spreads, first-class uses, and callback shapes are rejected (see [JavaScript Global Helpers](../api/javascriptGlobals.md))
- Destructuring declarations (including at the top of a component body) and callable/event payloads, including defaults (`{ a = 1 }`), rest elements (`{ ...rest }`, `[head, ...tail]`), and computed keys (`{ [key]: value }`). Defaults are lazy and apply only when the value is `undefined`; computed keys evaluate once.
- Destructuring assignments and `for...of` binding patterns. The right-hand side is evaluated once, so `[a, b] = [b, a]` swaps correctly; defaults, rest, computed keys, nested patterns, and member targets (`[box.label] = ...`) all lower. `for...in` destructuring is rejected — bind the key with a plain name and destructure inside the loop body.
- Per-iteration `let`/`const` bindings in `for`, `for...of`, and `for...in`. A closure created during the loop keeps that iteration's value (`for (let i = 0; i < 3; i++) { fns[i] = () => i }` records `0`, `1`, `2`), and closures sharing one iteration's scalar binding see each other's mutations. `continue` preserves the same per-iteration copy semantics. Class and container values keep their existing carriers.
- Array `for...in` enumerates own index keys as strings (`for (const i in [10, 20])` yields `"0"`, `"1"`); object `for...in` keeps enumerating object keys.
- `new.target` inside a constructor resolves to the most-derived constructor (so a base constructor sees the subclass target), including parameter defaults, initializer lists, and arrows lexically nested in the constructor. Field initializers, methods, function expressions, and plain functions see `undefined`; class identifiers compare as constructor values.
- `typeof` and `instanceof`: `typeof` yields the JavaScript tag for literals, numbers, strings, booleans, `undefined`, `null`, arrays, objects, functions, classes and builtin constructors (`"function"`), class instances and window handles (`"object"`), and dynamic values through the runtime tag helper. `instanceof` checks builtin constructors (`Object`, `Array`, `Function`, `String`, `Number`, `Boolean`, `Date`, `RegExp`, `Map`, `Set`, `URL`, `URLSearchParams`) and declared or imported classes, including inheritance and barrel re-exports. Both lower in expressions, JSX text, conditions, and event handlers; type-only operands, unsupported constructors, and non-identifier right-hand sides are rejected by `morph check`.
- `void expr` evaluates the operand for effects and yields `undefined`; `>>>`/`>>>=` use ToUint32 and produce a number in `0..2^32-1`, including for negative and out-of-range inputs.
- `delete obj.key` / `delete obj[key]` on a plain object binding (object literal or `{}`/`object` annotation, never reassigned). Array-element and unknown/class receivers are rejected (see [mx-js-op](../errors/mx-js-op.md)).
- `import.meta.env`: read build-time constants configured under `env` in `morph.config.json`. Known keys inline as strings; unknown keys are `undefined`. `import.meta.env` used as a value builds a `JsObject` of the configured keys. Other `import.meta` fields and writes are rejected.

## What's Not Supported Yet

- Call/constructor spread outside rest callables: fixed-arity functions and
  constructors still reject `f(...args)` / `new C(...args)`, as do
  fixed-position spreads (`f(...a, b)`) and calls missing fixed arguments.
  Rest parameters in arrows, methods, nested functions, and components are
  rejected, as are destructuring rest patterns (`...[a, b]`). Spread
  arguments remain supported on
  `push`/`unshift`/`splice`/`concat` and `Math.min`/`Math.max`.
- `Promise.reject` and Promise statics outside the supported eager shapes:
  `Promise.resolve(value)` (including `return Promise.resolve(value)` in
  async and `Promise<T>`-annotated functions), plus
  `Promise.all`/`allSettled` awaited over an array literal of
  `fetch(...)`, `Promise.resolve(value)`, or plain values, and
  `Promise.race`/`any` over already-settled values. Unsupported shapes
  are rejected by `morph check`; `await` and `new Promise(...)` lower to C++
  coroutines. See [Async & Networking](./async.md#promise-statics).
- `.then`/`.catch` forms outside the supported statement-level
  `fetch(...).then(...).catch(...)` chain in an async function (rejected by
  `morph check`)
- `typeof` operands with no runtime value (interfaces, type aliases,
  type-only imports, bare namespace objects, enums) and `instanceof`
  right-hand sides that are not a declared/imported class or a supported
  builtin constructor (rejected by `morph check`)
- Tagged templates with member/computed/dynamic tags, function-expression/
  async/generic tags, component tags, explicit type arguments, or more
  substitutions than a fixed tag accepts; `String.raw(...)` without a
  template literal (rejected by `morph check`)
- `arguments` outside a non-arrow function or constructor that declares a
  rest parameter, in parameter defaults, in `super(...)` arguments, when
  bound/assigned/updated, or when a fixed parameter's type cannot be boxed
  into a `JsValue` (rejected by `morph check`)
- `Date` timezone-aware formatting (`toString`, `toLocaleString`), setters,
  `getTimezoneOffset`, non-ISO parsing, and statics other than
  `Date.now`/`Date.parse` (rejected by `morph check`)
- `RegExp` flags other than `i`, Unicode case folding, `lastIndex`/global
  matching, lookbehind, named groups, backreferences, property escapes,
  `new RegExp(...)`, and `: RegExp` annotations (rejected by `morph check`)
- Enum forms that cannot inline exactly: mixed number/string members,
  fractional or computed initializers, `declare enum`, nested enums,
  string-named or C++-keyword members, reverse mapping (`Color[0]`),
  computed/dynamic access, unknown members, assignment to a member, and
  using the enum name as a value (rejected by `morph check`)
- `import.meta` forms other than `import.meta.env` / `import.meta.env.KEY`, including assignments to env constants
- Browser globals (`document`, `window`, `localStorage`, …)
- Class expressions outside a module-scope direct `const`/`let` initializer
  (module-scope initializers lower to a named class; function-local and
  every other position are rejected)
- Class declarations directly in a component body, duplicate function-local
  class names, a function-local class that shadows a module-scope class,
  and module-scope bindings initialized from a function-local class factory
  (the class type is local to its function; move the class to module scope
  or initialize the binding inside a function)
- Destructuring in `for...in` (bind the key with a plain name and
  destructure inside the body)
- Destructuring in a classic `for` initializer
  (`for (const { a } = obj; …)`) — declare the binding before the loop
- String/iterable destructuring (`const [a, b] = "hi"`) — index the string
  explicitly or destructure an array
- Object rest from a class instance (`const { x, ...rest } = instance`) —
  read fields individually or copy them into a `JsObject`
- C++ keywords used as JS binding or class member names (`double`,
  `template`, `delete`, …)
- Assigning URL fields (`url.href = ...`), direct `String.raw(...)`
  calls, and calling array/string helpers whose receiver is a provably
  native type in an unsupported shape (rejected by `morph check`)

The linter (`morph check`) rejects the constructs listed above with a
precise error and exits non-zero. A clean `morph check` is the preflight
for `morph build`; the two commands share the same parser, graph, lint, and
IR pipeline.

> **Known contract gaps:** some constructs still pass `morph check` and
> fail in generated C++ — closures stored in JS arrays
> (`Array<() => T>`; use a native `std::function` vector alias), and
> others. The
> [TypeScript App-Logic Coverage](../future/javascript/coverage.md) plan
> tracks every case and gates them behind Part 0.
>
> **Scope:** every JavaScript language and standard-library gap in that
> plan (Parts 1C–5G) is committed to implementation. Browser DOM and
> browser globals (`document`, `window`, `location`, `history`,
> `navigator`, event constructors) remain out of scope; use Morph's native
> equivalents imported from `'morph'`, such as `useWindow` and `morphStorage`, instead.

## Rules `morph check` Enforces

Beyond the supported-syntax list, these structural rules are checked before
codegen. Errors block `morph build`; warnings are reported but do not:

- **One component entry point** — a UI module exports exactly one
  `export default function` (`mx-export`).
- **Images need a source** — every `<img>` has a non-empty `src`
  (`mx-img-src`).
- **Handlers are functions** — event props receive a function reference or
  arrow, not a call, string, or boolean (`mx-event-value`).
- **`key` only in lists** — `key` belongs on the root of a `.map()` item;
  outside a list it is dead markup (`mx-key-misuse`, warning).
- **One class source** — do not combine `class` and `className`
  (`mx-dup-class`, warning).
- **Real imports** — names imported from `'morph'` must be actual runtime
  exports imported under their canonical names, and module imports must
  target `.css`, `.cpp`, `'morph'`, or a source module
  (`mx-import-morph`, `mx-import-type`).
- **Literal window config** — `windowConfig` keys are known and values are
  literals of the documented type (`mx-windowconfig-key`,
  `mx-windowconfig-type`).
- **Effects receive no-argument functions** — the first `morphEffect`
  argument is a function, never a call result or a receiver-qualified method,
  and its callback declares no parameters (`mx-effect-cb`).
- **State is declared at component top level** — `morphState` inside a
  helper, handler, loop, conditional, or nested block is rejected
  (`mx-state-scope`).

Each rule links to its full explanation and fix in the
[error reference](../errors/index.md).

## Codegen Mode

| Aspect | Command | Behavior |
|---|---|---|
| **Default** | `morph file.ts` | Intent-based: escape analysis → stack/`unique_ptr`/`shared_ptr`, native types (`int32_t`, `std::string`, `std::vector`), type widening only when needed |
| **Types** | `morph file.ts --type strict` / `--type infer` | Respect annotations, or infer from code (default) |

Orthogonal to the mode, `--type` controls annotations:

| Flag | Behavior |
|---|---|
| `--type infer` (default) | Ignore annotations, infer the cheapest native type from initializer and usage (trusted number annotations excepted) |
| `--type strict` | Respect annotations (`number` stays `JsNumber`); unannotated variables are still inferred |

```bash
morph app.ts --to cpp --type infer   # native types + escape analysis
morph app.ts --to cpp --type strict  # annotations exactly as written
```

See [Intent-Based Codegen](../guides/intent-based-codegen.md) for the full memory management strategy, and [Native C++ Types](./native-types.md#how---type-picks-native-vs-wrapper) for how the two flags interact.