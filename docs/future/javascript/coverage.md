# TypeScript App-Logic Coverage

**Status:** development · **Priority:** high

> **Note:** This is the working plan, not a promise. Items move as implementation teaches us what is safe to lower; every shipped item must lose its `morph check` gate and gain a runtime fixture.

Morph should be able to tell a user: **“Write your app logic in TypeScript.”** This page defines what that promise requires, what already works, and the dependency-ordered parts that close the gap.

`morph check` is the contract. A clean check means the translator has a native representation for everything in the file — and that the generated program preserves JavaScript semantics for the accepted subset. If either half is false, the construct belongs in this plan, not in the supported baseline.

**Scope commitment (2026-11-06):** every gap in this plan that belongs to the JavaScript language or its standard library — Parts 1C through 5G — is committed to implementation. The “implement or keep rejected” choices in those parts are resolved in favor of implementation. Browser DOM and browser globals (`document`, `window`, `location`, `history`, `navigator`, event constructors) remain explicit non-goals; Morph exposes native equivalents where an app needs that capability.

## The promise

“App logic” means the code behind a normal desktop application, not browser parity:

- state, events, forms, validation, and conditional rendering;
- lists, filtering, sorting, grouping, and object updates;
- `fetch`, JSON, dates, regular expressions, and error/loading states;
- collections (`Map`/`Set`), string/number helpers, and URL handling;
- persistent settings, clipboard, next-frame animation, and native dialogs.

It does **not** mean the DOM, full npm, full `Intl`, TypedArrays, `Proxy`, generators, or decorators. Those are listed as non-goals below unless a concrete app requirement changes the decision.

The promise is honest only when all three contract rules hold.

## The contract

1. **Clean check ⇒ C++ compiles.** No construct may pass `morph check` and then fail in the generated C++.
2. **Accepted code ⇒ same observable behavior.** No accepted construct may silently change meaning. Wrong binaries are worse than errors.
3. **Every accepted construct is tested.** Each one gets a runtime/translator test and a conformance pass fixture. Each rejected construct gets a precise `mx-*` error and a conformance fail fixture.

Public API names follow [Name Follows Behavior](../../api/naming.md). A browser or framework name is reused only when the observable contract is identical; a strict subset may keep the name only when `morph check` rejects every unsupported input.

Status labels used on this page:

| Label | Meaning |
|---|---|
| ✅ | Shipped and covered by fixtures |
| ⚠️ | `morph check` passes, generated C++ fails |
| 🟥 | `morph check` passes, generated program is silently wrong |
| ⛔ | Rejected by `morph check` with a precise error |
| 🚧 | Not available yet; no native representation |
| 📋 | Documentation/registry work only |

## Definition of done

Morph's TypeScript subset is usable when these apps build with **no native helpers** and no manual memory management:

| Reference app | Must cover |
|---|---|
| **CRUD/list app** | Create/edit/delete, filter/sort/search, object updates, component-body destructuring, form validation, empty/error states. |
| **API dashboard** | `fetch` GET/POST with method/headers/body, real `response.json()`, `Promise.all`, dates, regex validation, loading/error/retry states. |
| **Settings app** | Persistent key-value storage, clipboard, next-frame animation, native dialogs, window handles. |

Until those pass, coverage work is measured against them rather than against the size of the JavaScript spec.

## Current baseline

Already shipped and **not** on the missing list:

- **Statements:** `if`/`else`, `while`, `for`, `do-while`, `switch` (string, number, and mixed case values), `try`/`catch`, `throw`, `return`, `break`, `continue`.
- **Expressions:** binary/unary/ternary/sequence/update/assignment, template literals, tagged templates with local/const-arrow/inline-arrow tags and `String.raw`, array literals with spread and elisions, object literals with spread and computed keys, `new`, member access, calls, optional chaining `?.`, nullish coalescing `??`, `await`.
- **Functions/classes:** declarations, expressions, arrows, default/optional parameters, the `arguments` object in rest functions/constructors (captured by nested arrows), class declarations with inferred or annotated fields, `static` and `#private` members, constructor parameter properties, class expressions in module-scope direct `const`/`let` initializers, inheritance, `super`, getters/setters with inferred backing fields, interfaces, generics.
- **Destructuring declarations and assignments:** callable/event payloads, defaults (`{ a = 1 }`), rest elements (`{ ...rest }`, `[head, ...tail]`), computed keys, and nested patterns. Assignment patterns (`[a, b] = ...`, `({ c } = o)`, member targets) and `for...of` declaration/assignment patterns are shipped in 1C. `for...in` destructuring is rejected.
- **Per-iteration closures:** `let`/`const` bindings in `for`, `for...of`, and `for...in` get a fresh binding per iteration, so closures stored during the loop capture that iteration's value. Captured scalar bindings lower to per-iteration `shared_ptr` boxes; closures sharing one iteration's binding still observe each other's mutations. Class and container values keep their existing carriers and per-iteration capture behavior.
- **Component-body flow:** branches, loops, and calls between declarations lower into the setup effect; reassigned `let` becomes a signal; the functional state updater (`setCount(c => c + 1)`) works.
- **Late-assigned and widened values:** `let x; x = 5; x = "hi"` works through `JsLateValue` in module and component scope, and initialized bindings widen when a later assignment changes value class (`let x = 0; x = "hi"`, `let x: number | string`, `let x: any`). Mixed numeric classes widen to `JsNumber`; Window handles lower through `window_wid`.
- **Builtins:** `fetch` (request options plus `Response.text`/`json`/`arrayBuffer`/`clone`, `ok`, `status`, headers), `console.*` (`log`/`warn`/`error`/`info`/`debug`/`assert`), timers, `Promise` constructor + `await`, `Error`, JS global helpers (`isNaN`, `isFinite`, URI/base64, `structuredClone`, `queueMicrotask`, `crypto.randomUUID`), `morphState`/`morphEffect`/`morphShared`/`morphEvent`.
- **Builtin namespaces:** `Math` constants plus `min`/`max`, rounding, logs, exponentials, trig, `hypot`, `fround`, and `random`; `JSON.parse`/`stringify` (single-argument forms), `Number.isFinite`/`isNaN`/`isInteger`, `Object.keys`/`values`/`entries`, `Array.isArray`, `String`/`Number`/`Boolean` conversions, `parseInt`/`parseFloat`; `Date` construction, `Date.now`/`Date.parse`, `getTime`/`valueOf`, `toISOString`, and local/UTC getters (Part 4A).
- **RegExp:** literals with no flags or `i`, bound to a local and used directly or through an alias; `.test(text)` returns `bool` and `.exec(text)` returns `null` or an array-like `JsValue` (`m[0]`, captures, `length`, `index`, `input`). Patterns match UTF-16 code units, `.` excludes every JS line terminator, and `\s` covers the JS whitespace set (Part 4B).
- **Map/Set:** `new Map()`/`new Set()` with an optional array literal; insertion-ordered `get`/`set`/`add`/`has`/`delete`/`clear`/`size`; `keys`/`values`/`entries` snapshots; direct `for...of`; and `forEach` with zero, one, or two callback parameters. Keys use SameValueZero (`NaN` matches `NaN`, objects by identity); copies share storage like JS references (Part 4C).
- **Strings:** broad method coverage including `toUpperCase`, `toLowerCase`, `trim*`, `indexOf`, `substring`, `slice`, `replace*`, `split`, `includes`, `startsWith`, `endsWith`, `pad*`, `repeat`, `match*`, `search`, `normalize`.
- **Arrays:** `push`/`pop`, `join`, `slice`, `concat`, `includes`, `indexOf`, `lastIndexOf`, `at`, `reverse`, `toString`, plus `map`, `filter`, `forEach`, `reduce`, `find`, `findIndex`, `some`, `every`, `sort`, `splice`, `shift`, `unshift`, `fill`, `flat`, `flatMap` (multi-argument `push` and spread arguments on supported methods included). Receivers that call these lower to `JsArray`; `std::vector` stays the fast path for loops and indexing. A JSX-producing `.map` is still only valid as a direct JSX child.
- **Objects:** `has`, `keys`, `get`, `values`, `entries`.
- **Operators with JS semantics:** `==`/`!=`, `===`/`!==`, relational, `in`, `**`/`**=`, `&&=`/`||=`/`??=`, `typeof`, `instanceof`, truthiness, string concatenation, `ToNumber` in numeric contexts.
- **JSX:** elements, fragments, and list `.map` in direct JSX-child position.

`Response.json()` returns a `JsValue`; dot access lowers to the same bracket lookup as `["key"]` (Part 3A), while `await response.json()` lowers to the synchronous reader. Statement-level `fetch(...).then(...).catch(...)` chains inside an async function lower to an awaited fetch plus callbacks in a try/catch (Part 3C); other `.then`/`.catch` shapes and JSON `parse`/`stringify` extra arguments are rejected by `morph check`. Trailing timer arguments are forwarded to inline arrow callbacks (Part 3D). `fetch` request options (`method`/`headers`/string `body`) and the `Response` API are documented and fixture-covered (Part 3F). The `Date` subset (Part 4A) covers construction, `Date.now`/`Date.parse`, `toISOString`, and local/UTC getters; timezone-aware formatting and setters are rejected. The `RegExp` subset (Part 4B) covers literals with no flags or `i`, `.test`/`.exec`, and array-like exec results; flags beyond `i`, lookbehind, named groups, backreferences, property escapes, and generic value positions are rejected. The `Map`/`Set` subset (Part 4C) covers `new Map()`/`new Set()` from array literals, insertion-ordered `get`/`set`/`add`/`has`/`delete`/`clear`/`size`, chainable `set`/`add`, `keys`/`values`/`entries`, direct `for...of`, and `forEach`; annotations, parameters, returns, exports, class fields, copy-construction, mutation during iteration, and generic value positions are rejected. Class expressions are accepted only as module-scope direct `const`/`let` initializers; every other position is rejected.

## Part map

Parts are ordered so that a later part never changes a representation owned by an earlier one. Part 0 is the gate: no feature part starts until every known contract violation is either lowered or rejected.

| Part | Scope | Depends on | Owns | Exit criterion |
|---|---|---|---|---|
| **0** | Contract integrity: silent-wrong and check-pass/build-fail cases, capability tables, fail fixtures | — | linter capability tables, conformance policy | Zero known ⚠️/🟥 cases; every rejection has a fail fixture |
| **1A** | Widening bindings: initialized `let`, unions, `any`, late values | 0 | `var_types`, `JsLateValue`, `Signal<T>` | `let x = 0; x = "hi"` builds and matches JS |
| **1B** | Class model: unannotated/static/private fields, parameter properties, class expressions, getter/setter backing fields | 1A | class emitter | Unannotated and private fields compile |
| **1C** | Destructuring assignment and loop bindings | 0 | assignment/pattern emitter | ✅ Shipped: `[a,b] = ...`, `({c} = o)`, `for (const [k,v] of ...)` lower |
| **1D** | Per-iteration closures | 0 | loop emitter | ✅ Shipped: `for`, `for...of`, and `for...in` bindings re-box per iteration |
| **2A** | String `switch` | 0 | statement emitter | ✅ Shipped: dispatch uses JS `===` and preserves fallthrough/`default` |
| **2B** | `new.target` | 0 | expression emitter | ✅ Shipped: constructors see the most-derived target; field initializers, methods, and plain functions see `undefined` |
| **2C** | `for...in` over arrays | 0 | statement emitter | ✅ Shipped: array receivers enumerate own index keys as strings; object `for...in` unchanged |
| **2D** | Hoisting and TDZ | 1A | declaration analysis | `var` is `undefined`; `let`/`const` use-before-declaration errors |
| **2E** | Imported module side effects | 0 + module-bindings design | module builder | ✅ Shipped: bare top-level statements and late `var` declarations run once, dependency-first, with cycle guards |
| **3A** | JSON return typing and dot access | 0 | `JsValue` member lowering | ✅ Shipped: `JSON.parse(...).name` and `response.json().name` read fields through the bracket lookup |
| **3B** | `await response.json()` | 3A | Response emitter | Await form compiles and returns parsed data |
| **3C** | `.then`/`.catch` compatibility chain | 0 | Promise chain lowering | ✅ Shipped: statement-level `fetch(...).then(cb).catch(cb)` inside an async function awaits the response and runs the callbacks in a try/catch; unsupported chain shapes are rejected |
| **3D** | Timer extra arguments | 0 | timer emitter | ✅ Shipped: trailing `setTimeout`/`setInterval` arguments are captured at scheduling time and forwarded to an inline arrow callback |
| **3E** | Promise statics | 0 | Promise runtime | ✅ Shipped: `resolve`/`all`/`allSettled`/`race`/`any` build and match JS result order for the supported eager shapes |
| **3F** | `fetch` request/response docs | 0 | docs/tests | ✅ Shipped: `fetch(url, { method, headers, body })` and the `Response` API documented and covered by a runtime fixture |
| **4A** | `Date` subset | 0 | date runtime | ✅ Shipped: construction, `now`, `parse`, `getTime`, `toISOString`, local/UTC getters; timezone-aware formatting/setters rejected |
| **4B** | `RegExp` literals + `.test`/`.exec` | 0 | regex runtime | ✅ Shipped: no flags or `i`, `.test`/`.exec`, array-like exec results; unsupported patterns/flags rejected |
| **4C** | `Map`/`Set` | 0 | collection runtime | ✅ Shipped: insertion order, SameValueZero keys, `get`/`set`/`add`/`has`/`delete`/`clear`/`size`, `keys`/`values`/`entries`, `for...of`, `forEach`; generic positions rejected |
| **4D** | `Object`/`Array` statics | 0 | collection runtime | ✅ Shipped: `Object.assign`/`fromEntries`/`hasOwn`, `Array.from`/`of`; mapping callbacks, spread, and unsupported source shapes rejected |
| **4E** | String/Number/URL/object methods | 0 | runtime helpers | ✅ Shipped: `String`/`Number` helpers, `Object.hasOwnProperty`, `URL`/`URLSearchParams`, and the newer array methods; native-type receivers and unsupported shapes rejected |
| **5A** | Rest parameters and general spread | 0 | call/expression emitter | ✅ Shipped: rest parameters on top-level helpers/constructors pack one `JsArray`; plain/spread tails and handler refs lower, unsupported positions rejected |
| **5B** | TypeScript enums | 0 | enum emitter | ✅ Shipped: numeric and string enum members inline to their JS values; `const enum` lowers the same; unsupported forms rejected |
| **5C** | `typeof`/`instanceof` | 0 | operator emitter | ✅ Shipped: runtime tags classify primitives/objects/functions; RTTI-free class tokens cover inheritance, imports, and barrel re-exports; unsupported operands rejected |
| **5D** | Namespace imports | 0 | module graph | ✅ Shipped: `import * as ns` resolves values, calls, rest calls, classes, statics/accessors, enum members, `typeof`, and `instanceof` through the module namespace; re-exports followed, unsupported shapes rejected |
| **5E** | Function values in object literals | 0 | closure storage | ✅ Shipped: `{ f: () => 1 }` stores a callable carrier; captures, arguments, method `this`, `typeof`, identity, spread/computed keys, and direct/extracted calls lower; async/rest/generic/untyped-reference shapes rejected |
| **5F** | Tagged templates and `arguments` | 0 | expression emitter | ✅ Shipped: tags evaluate before strings/substitutions; cooked + `.raw` segments; rest/fixed tags; `arguments` packs call values in rest functions/constructors and is captured by arrows |
| **5G** | Lower-priority operators and build-time constants | 0 | operator/docs | ✅ Shipped: `void`, `>>>`/`>>>=`, `delete` on plain objects, and `import.meta.env` constants from `morph.config.json` |
| **6A** | Persistent storage | 0 | platform API | ✅ Shipped: `morphStorage` is a method-only, per-app, file-backed string store with atomic writes, a 1 MiB cap, and corrupt-file recovery; the `localStorage` name is not reused because the contract differs (Name Follows Behavior) |
| **6B** | Clipboard | 0 | platform API | ✅ Shipped: `morphClipboard` is synchronous, method-only, permission-free, and supports plain text plus HTML (`readText`/`writeText`, `readHtml`/`writeHtml`, `hasHtml`); no-window access degrades to `""`/`false`; the `navigator.clipboard` name is not reused |
| **6C** | `requestAnimationFrame` | 0 | platform API | ✅ Shipped: callbacks run once at the start of the next frame with a shared millisecond timestamp, numeric handles, next-frame scheduling, and cancellation; multi-parameter callbacks, first-class uses, and non-handle cancellation arguments are rejected |
| **6D** | Native dialogs | 0 | platform API | ✅ Shipped as `morphDialog`: synchronous file/message/confirm/prompt dialogs with validated option objects; native Linux (`zenity`), macOS (AppKit), and Windows (Win32) backends, with the documented fallback for headless/before-first-window calls |
| **6E** | Global helpers | 0 | runtime helpers | ✅ Shipped: coercing `isNaN`/`isFinite`, URI helpers, `atob`/`btoa`, `structuredClone` (cycles/aliases, catchable `DataCloneError`), `queueMicrotask` (FIFO checkpoints), `crypto.randomUUID`, and `console.debug`/`assert`; unsupported arities, spreads, first-class uses, and callback shapes are rejected |
| **6F** | JSX spread props | 0 + prop analysis | component prop analysis | ✅ Shipped: statically known spreads expand to explicit props; `<Card {...props} />` passes required-prop analysis; unsupported shapes fail `morph check` |
| **6G** | Component children | 0 | JSX contract | ✅ Shipped as a compile-time slot: components declaring `children: MorphChildren` render `{children}`/`{props.children}` with caller JSX substituted at build time (gating and forwarding included); nesting without a slot, or reading the slot as a value, fails `mx-component-children` |
| **7** | Docs and claims | each part | docs + registry | User docs match behavior; registry stays in sync |

Parts 1–5 and 6A–6G are shipped. Part 0's silent-wrong and check-pass/build-fail rows (0.1 and 0.2) are closed; the shared capability tables (0.3) remain, and Part 7 is continuous.

## Part 0 — Contract integrity

**This is the gate.** Every item below is a known violation of the contract. Part 0 either lowers it correctly or rejects it with a precise `morph check` error. Each later part removes its own rejection and adds a pass fixture; no part is allowed to leave a check-pass/build-fail gap in between.

The statuses below were probed on 2026-11-26 with `morph check`, `morph --to cpp`, and `g++ -std=c++23 -fsyntax-only`. Re-probe before changing a row. Rows marked ⛔ now fail `morph check` with a precise error and a conformance fail fixture; rows marked ✅ are lowered and covered by a pass fixture. The remaining ⚠️/🟥 rows are owned by the part named in the table and stay on the contract-gate checklist.

### 0.1 Silent-wrong behavior

| ID | Construct | Today | Target |
|---|---|---|---|
| 0.1.1 | `for (const i in [10, 20])` | ✅ Fixed in 2C: array receivers lower to an index loop and yield `"0"`, `"1"` as strings; object `for...in` keeps enumerating object keys. | 2C |
| 0.1.2 | `console.log(x); var x = 1` | ✅ Fixed in 2D: the binding hoists and prints `undefined`; the declaration site assigns. | 2D |
| 0.1.3 | `console.log(x); let x = 1` | ✅ Fixed in 2D: `morph check` rejects the read with a temporal-dead-zone error. | 2D |
| 0.1.4 | `JSON.stringify(v, replacer, 2)` | ⛔ Rejected with a hint. | Implement `replacer`/`space` when needed. |
| 0.1.5 | `JSON.parse(text, reviver)` | ⛔ Rejected with a hint. | Implement `reviver` when needed. |
| 0.1.6 | Top-level statements in an imported `.ts` | ✅ Fixed in 2E: bare statements and late `var` declarations run from a per-module guarded initializer, dependency-first and exactly once (cycles included). | 2E |
| 0.1.7 | Codegen placeholders (`/* destructuring not supported */`, `/* spread */`, …) | ✅ Fixed: every emission site lowers or is rejected. `a?.b!` unwraps the non-null assertion; static blocks, auto-accessors, `#x in obj`, computed class-instance reads and writes, object-literal `super`, string/iterable destructuring, class-instance object rest, and for-init destructuring fail `morph check` with `mx-js-syntax`. Dead fallbacks are gone, and a shared `__MORPH_UNSUPPORTED` sentinel is scanned in IR, generated output, and the conformance sweep. | 1B |

### 0.2 Check-pass/build-fail behavior

| ID | Construct | Generated failure | Owning part |
|---|---|---|---|
| 0.2.1 | `let x = 0; x = "hi"`; `let x: number \| string`; `let y: any` | ✅ Fixed in 1A: the binding widens to `JsLateValue` or `JsNumber`. | 1A |
| 0.2.2 | `class A { x = 0 }`; `static count = 0`; `private _x = 0`; getter/setter backing fields | ✅ Fixed in 1B: fields infer from initializers and writes, widening to `JsLateValue` on conflict; accessors lower through methods. | 1B |
| 0.2.3 | `switch (someString)` | ✅ Fixed in 2A: dispatch evaluates case expressions in order with JS `===` semantics, then runs the selected body through a native tagged switch so fallthrough, `break`, `continue`, and a mid-body `default` keep their JS meaning. | 2A |
| 0.2.4 | `for (let i = 0; ...) fns.push(() => i)` | ✅ Fixed in 1D: captured scalar `let`/`const` loop bindings re-box each iteration for `for`, `for...of`, `for...in`, destructuring patterns, and `continue`. | 1D |
| 0.2.5 | `[a, b] = [b, a]`; `({ c } = o)` | ✅ Fixed in 1C: the right-hand side is staged once and array/object patterns lower with defaults, rest, computed keys, nested patterns, and member targets. | 1C |
| 0.2.6 | `const C = class { ... }` | ✅ Fixed in 1B: module-scope direct `const`/`let` class expressions lower to a named class declaration; function-local and component-body initializers are rejected. | 1B |
| 0.2.7 | `constructor(public x: number)` | ✅ Fixed in 1B: parameter properties become fields. | 1B |
| 0.2.8 | `#private` fields | ✅ Fixed in 1B: mangled to a private member with `->`/`::` access. | 1B |
| 0.2.9 | `fetch(...).then(...)`; `r.text().then(...)` | ✅ Fixed in 3C for statement-level `fetch(...).then(cb).catch(cb)` chains inside async functions (one `.then` and/or one `.catch`, non-async arrow callback with at most one plain parameter). Assignment/return positions, non-`fetch` roots, duplicate steps, `.then` with an onRejected second argument, and async/function-expression/destructured callbacks stay rejected. | 3C |
| 0.2.10 | `setTimeout(fn, 0, 1, 2)` | ✅ Fixed in 3D: trailing arguments are captured at scheduling time and forwarded to an inline arrow callback; extras beyond its parameters are evaluated and ignored. Identifier/function-expression/rest-parameter callbacks and callbacks that declare more parameters than supplied arguments (including omitted defaulted parameters) stay rejected. | 3D |
| 0.2.11 | `new.target` | ✅ Fixed in 2B: constructors observe the most-derived target (including parameter defaults, initializer lists, and arrows lexically nested in the constructor); field initializers, methods, and plain functions observe `undefined`; class identifiers compare as constructor values. | 2B |
| 0.2.12 | `for (const [k, v] of Object.entries(o))` | ✅ Fixed in 1C: declaration and assignment patterns lower through a synthetic loop item; `for...in` destructuring is rejected by `morph check`. | 1C |
| 0.2.13 | `JSON.parse(s).name`; `response.json().name` | ✅ Fixed in 3A: JSON producers infer `JsValue`, and dot access on them lowers to the same bracket lookup as `["name"]`. | 3A |
| 0.2.14 | `await response.json()` | ✅ Fixed in 3B: awaited body readers lower to synchronous calls without `co_await`. | 3B |
| 0.2.15 | `<Card {...props} />` with required props | ✅ Fixed in 6F: statically known spread shapes (object literals, the typed `props` parameter, and module/component `const` object literals) expand before lint and IR; required-prop analysis sees the keys. Opaque and native-element spreads are rejected by `morph check`. | 6F |
| 0.2.16 | `JSON.parse(...)` as the only JSON use | ✅ Fixed in 3A: `JSON.parse`/`stringify` pull the runtime header. | 3A |
| 0.2.17 | `function make() { class C { x = 0 } return new C() }` then `make().x` outside the function | ✅ Fixed in 1B follow-up: function-local class declarations feed the enclosing translation-unit metadata; factories returning `new C()` infer `shared_ptr<C>` so `make().x`, getters/setters, methods, and `const c = make(); c.x` lower outside the declaring function, including caller-before-callee order and reusable-component consts. Module-scope bindings from local-class factories, duplicate local class names, local classes shadowing module classes, and component-body class declarations are rejected by `morph check`. | 1B |

### 0.3 One capability table

The linter and translator currently duplicate supported-method/builtin lists. Part 0 extracts shared tables so a feature cannot be half-shipped:

- supported globals and namespace members;
- supported methods per receiver kind;
- operators with native lowering;
- syntax constructs with native lowering;
- rejected constructs and their `mx-*` codes.

Every later part adds rows to these tables; no part creates a second list.

### 0.4 Exit criteria

- Zero known ⚠️ and 🟥 cases.
- Every rejected construct has a precise `mx-*` error and a conformance fail fixture.
- Every accepted construct has a conformance pass fixture.
- `cargo test --workspace`, `check-js-types.sh`, `check-conformance.sh`, and `run-selftests.sh` are green.
- If the repo-wide clippy baseline is already red, record the baseline and require no new diagnostics.

## Part 1 — Types and bindings

### 1A — Widening bindings

**Shipped:** initialized bindings now widen when a later assignment changes value class:

```ts
let x = 0;
x = "hello";        // emits JsLateValue x = 0; x = "hello";
```

`number | string`, `any`, and `unknown` annotations widen even when an initializer would otherwise fix a native type. Mixed value classes use `JsLateValue`; mixed numeric classes use `JsNumber`; compatible native/JS pairs use `JsString`/`JsArray`. Module, function, and component-body declarations share the same widening map; the reference apps remain the end-to-end signal gate.

**Target:** a binding whose later assignments or annotation widen its type uses `JsLateValue`; explicit annotations keep their native type until a widening assignment requires the general representation. Numeric/string/boolean/object/array/Window values keep working, and arithmetic lowers through `morph::js_late_*`.

**Scope:** module scope, function scope, component bodies, `let`/`var`, unions, `any`, nullish initialization, compound/logical assignments, and `++`/`--`.

**Depends on:** Part 0. Reuses the late-value machinery shipped in `7b9774e`.

**Owns:** `var_types`, `JsLateValue`, `Signal<T>`.

**Exit:** `let x = 0; x = "hi"` and `let x: number | string` build and match Node output; component-body signals seed correctly.

### 1B — Class model

**Shipped:** the class emitter now covers the ordinary class shapes app logic uses:

- unannotated fields infer their type from the initializer and from `this.<field>` / `ClassName.<field>` writes; conflicting value classes widen to `JsLateValue`;
- `static` fields and methods, including static `this` resolving to the class (`Class::member`);
- `#private` fields and methods mangle to `__private_<Class>_<field>` and use `->` on instances / `::` on the class;
- constructor parameter properties (`public`/`private`/`readonly`) become real fields;
- module-scope class expressions in direct `const`/`let` initializers lower to a named class declaration; class expressions in function-local and component-body initializers stay `mx-js-syntax`;
- class declarations inside functions emit in place and contribute their field/accessor metadata to the enclosing translation-unit analysis, so a factory that returns `new C()` supports `make().x`, `const c = make(); c.x`, getters/setters, and methods outside the declaring function; module-scope bindings initialized from local-class factories, duplicate local class names, and local classes shadowing module classes are rejected by `morph check`;
- getters/setters lower to accessor methods, including compound assignment and `++`/`--`, with the receiver evaluated once;
- fields annotated `any`/`unknown`/unions/intersections store a JS carrier (`JsValue`/`JsLateValue`) instead of `auto`.

Class metadata (names, field types, accessors) crosses translation units through `TranslateOptions.classes`, so `new C()` and member access lower correctly in module functions, imported modules, and snippets translated outside the class-declaration unit.

**Depends on:** 1A.

**Owns:** class emitter.

**Exit:** ✅ `class A { x = 0 }`, `static count = 0`, `#x`, `constructor(public x: number)`, a module-scope `const Pair = class { ... }`, and getter/setter classes compile and run. `tests/runtime/conformance/pass-class-escape` covers local fields, getters/setters, methods, `make().x`, `const c = make(); c.x`, caller-before-callee, and component consts; `pass-classes` covers the module-level shapes. `fail-local-class-module-scope`, `fail-local-class-duplicate`, `fail-local-class-shadow`, and `fail-class-component-body` pin the rejections. The runtime probe output matches Node (`0:0`, `12`, `7`, `1:0`), and `check-parity.py` builds the escape/caller-first cases.

### 1C — Destructuring assignment and loop bindings

**Shipped:** assignment patterns and `for...of` binding patterns now lower with JavaScript semantics:

- `[a, b] = [b, a]` and `({ c } = o)` stage the right-hand side once inside an immediately-invoked lambda, so swaps and computed keys see a single evaluation;
- defaults apply only when the value is `undefined`; rest elements, computed keys, nested patterns, and member targets (`[box.label] = ...`) work in assignment position;
- `for (const [k, v] of Object.entries(o))` and assignment forms (`for ([a, b] of pairs)`) bind through a synthetic loop item;
- destructuring writes widen native locals to `JsLateValue`; component-body `let` bindings written through a pattern become dynamic `Signal<JsValue>` locals instead of coercing to their initializer type;
- `for...in` destructuring is rejected by `morph check` with `mx-js-syntax` and a rewrite hint.

Module-scope assignments use a captureless lambda because C++ forbids a capture-default outside a function; function and component bodies use `[&]`.

**Depends on:** Part 0.

**Owns:** assignment/pattern emitter.

**Exit:** ✅ `tests/runtime/conformance/pass-destructuring-assignments` covers array/object/default/rest/computed/nested/member targets plus `for...of` declaration and assignment patterns; `fail-for-in-pattern` covers the rejection. Translator and analyzer tests cover the emitted staging lambda, loop temporaries, dynamic signals, and native-local widening.

### 1D — Per-iteration closures

**Today:** ✅ each loop iteration gets its own binding. Captured scalar `let`/`const` bindings lower to `std::shared_ptr<T>` boxes: classic `for` allocates the box before the loop and copies it before the update runs, while `for...of`/`for...in` box the hidden loop item inside each iteration (including destructured patterns). `continue` in a captured classic `for` performs the same box copy + update before jumping. Closures sharing one iteration's box observe each other's mutations, but a later iteration never overwrites an earlier closure's value. Class/container bindings keep their existing `shared_ptr` carriers or per-iteration C++ variables.

**Target:** closures created in the body capture that iteration's value for `for`, `for...of`, and `for...in` where the binding is `let`/`const`.

**Depends on:** Part 0.

**Owns:** loop emitter.

**Exit:** ✅ `tests/runtime/conformance/pass-per-iteration-closures` covers classic `for`, `for...of`, `for...in`, destructured `for...of`, and `continue`; translator tests assert the emitted boxes and Python runtime tests cover `3`, `60`, `ab`, `30`, `4`, and `65`. The fixture stores closures in native `std::function` vectors because JS array storage for closures remains a separate unsupported gap.

## Part 2 — Semantics and control flow

### 2A — String `switch`

**Today:** ✅ `switch` accepts string, number, and mixed case values. The discriminant is evaluated once into a `JsValue`; case expressions run in source order through `morph::js_cmp::strict_eq`, and the first match (or `default`) sets an integer tag. A native C++ switch on that tag then runs the body, so fallthrough, `break`, `continue` inside an enclosing loop, and a `default` placed anywhere all keep their JavaScript meaning.

**Target:** lower to an if/else chain or a tagged `JsValue` switch with JavaScript `===` semantics, including fallthrough and `default`.

**Depends on:** Part 0.

**Exit:** ✅ `tests/runtime/conformance/pass-string-switch` builds; `tests/translate/test_switch_semantics.py` covers string fallthrough, `default` first/middle, numeric and mixed-type cases, string-vs-number strict equality, and `break`/`continue` inside a switch.

### 2B — `new.target`

**Today:** ✅ Shipped. Class construction routes through `morph::js_new<T>` / `morph::js_new_unique<T>`, which push the most-derived constructor identity for the constructor call. `new.target` reads that stack inside constructors (including parameter defaults, initializer lists, and arrows lexically nested there); field initializers, methods, function expressions, and plain functions read `undefined`. Class identifiers in comparisons lower to `morph::js_constructor_value<T>`, so `new.target === Base` keeps JS identity semantics.

**Committed target:** implement constructor identity for `new.target` checks. Do not emit an undeclared placeholder, and do not leave the construct permanently rejected.

**Depends on:** Part 0.

**Exit:** ✅ `new.target` inside a constructor and inside a called function behave like JS. `tests/translate/test_new_target.py` covers base/derived identity, parameter defaults, field initializers, methods, plain functions, nested arrows, truthiness, loose/strict equality, and printing; `tests/runtime/conformance/pass-new-target` builds in project mode.

### 2C — `for...in` over arrays

**Today:** ✅ Shipped. Array receivers lower to an index loop over `.size()` and yield each present index as a `std::string` (holes are skipped); object `for...in` uses own-property order (integer-index keys ascending, then insertion order).

**Committed target:** iterate own enumerable string keys in JavaScript order. The temporary rejection stays only until the correct lowering exists.

**Depends on:** Part 0 (silent-wrong fix).

**Exit:** `for (const i in [10, 20])` yields `"0"`, `"1"`; object `for...in` remains correct.

### 2D — Hoisting and TDZ

**Shipped:** `var` bindings hoist to their function/program scope and start as `undefined`; the declaration site becomes an assignment. Native types are preserved when every reference follows the declaration; early or nested-closure reads widen to `JsLateValue`. Nested function declarations move to their earliest required slot (including sibling dependencies and recursion through `std::function` cells), so a call before the declaration sees the hoisted function. `for (var ...)` initializers and `for...in`/`for...of` declarations assign the hoisted binding instead of shadowing it, and top-level `var` declarations in component bodies lower to signals seeded with `undefined`. `let`/`const` reads before the declaration line — including `let x = x` — are rejected by `morph check` with `mx-js-syntax`; references inside nested functions stay quiet. Destructured `var` declarations and late `var` initializers that cannot start as `undefined` (arrows, functions, classes, `new`) are rejected precisely.

**Target:** `var` is hoisted and initialized to `undefined`; `let`/`const` use-before-declaration produces a TDZ error (or a check error where runtime TDZ is not representable).

**Depends on:** 1A (binding model).

**Exit:** `console.log(x); var x = 1` prints `undefined`; `console.log(x); let x = 1` fails like JS or is rejected before codegen.

### 2E — Imported module side effects

**Shipped:** every graph module emits one `__morph_module_init()` behind a per-module done flag. The entry initializer calls its direct imports first (source order), so dependencies run before importers and a cycle re-enters a module that is already marked done. Bare top-level statements execute from that initializer; a `var` read before its declaration moves its declaration into the initializer so the early read sees `undefined`. Module initializers run from `main` before the `--morph-self-test` branch, so headless runs execute side effects too.

**Target:** execute top-level statements once, in import order, with correct cycle behavior. Keep initialization in functions as the fallback only if the module system cannot represent it.

**Depends on:** Part 0 + the module-bindings design.

**Exit:** a module that registers state, logs, or initializes a table at top level runs exactly once when imported.

## Part 3 — Async, fetch, and JSON

### 3A — JSON return typing and dot access

**Shipped:** `JSON.parse(...)`/`JSON.stringify(...)` and Response body readers infer `JsValue` (including through `await`, type assertions, and inline call results). Dot access on a `JsValue` receiver lowers to the same `["key"]` lookup, so `JSON.parse(text).name`, `response.json().name`, and `data.name` build and read the field. `["name"]` remains equivalent.

**Target:** lower dot access on `JsValue` to the same lookup as bracket access, or reject it with a hint to use `["key"]` until typed JSON exists. Keep the JSON runtime header dependency explicit.

**Depends on:** Part 0.

**Owns:** `JsValue` member lowering.

**Exit:** `JSON.parse(text).name` and `response.json().name` build and read the field; `["name"]` remains equivalent.

### 3B — `await response.json()`

**Today:** ✅ Shipped. `await response.json()`, `.text()`, `.arrayBuffer()`, and `.clone()` lower to the synchronous call without `co_await`.

**Target:** the browser-shaped `await` form must not produce invalid C++ and must return the same value as the synchronous form.

**Depends on:** 3A.

**Exit:** `const data = await response.json()` compiles and matches the synchronous form.

### 3C — `.then`/`.catch` compatibility chain

**Shipped:** a statement-level `fetch(...)` chain inside an async function lowers inline: `co_await morph::net::fetch_response(...)` supplies the response, the `.then` callback receives it as `morph::net::Response`, and a trailing `.catch` receives a `JsValue` in a `catch` clause. Supported shapes are `fetch(...)`, `fetch(...).then(cb)`, `fetch(...).catch(cb)`, and `fetch(...).then(cb).catch(cb)`, with a non-async arrow callback of at most one plain parameter. Because the `.then` callback runs inside the `try`, a throw from it reaches `.catch`, matching JS. Unsupported forms (assignment/return position, `await fetch(...).then(...)`, non-`fetch` roots, duplicate steps, `.catch` before `.then`, async, function-expression, or destructured callbacks) keep the precise `mx-js-syntax` rejection. No general Promise-chain runtime is introduced.

**Target:** supported `fetch(...).then(...).catch(...)` chains build and match JS ordering and error propagation; unsupported chain forms fail `morph check`.

### 3D — Timer extra arguments

**Shipped:** `setTimeout(fn, ms, ...args)` and `setInterval(fn, ms, ...args)` evaluate the trailing arguments once at scheduling time and forward them to the callback on every fire. Supported callbacks are inline arrow functions without a rest parameter and with no more parameters than trailing arguments; extras beyond the parameter list are evaluated and ignored. Identifier/function-expression callbacks, rest-parameter callbacks, and callbacks that declare more parameters than supplied arguments (including omitted defaulted parameters) keep the precise `mx-js-syntax` rejection. Due timers fire deadline-first with scheduling-id ties; timers below 1 ms are due immediately (`setInterval` periods clamp to 1 ms); zero-argument `clearTimeout()`/`clearInterval()` are no-ops.

**Target:** capture the trailing arguments in the callback for `setTimeout` and `setInterval`; keep `clearTimeout`/`clearInterval` behavior unchanged.

**Exit:** `setTimeout((a, b) => console.log(a + b), 0, 1, 2)` prints `3`; `tests/runtime/check-tasks.sh` covers deadline ordering, cancellation between due timers, and zero-delay intervals.

### 3E — Promise statics

**Shipped:** `Promise.resolve(value)` lowers to an eager runtime helper for plain values, `Promise.resolve(...)`, `new Promise(...)`, and already-resolved promise bindings. `return Promise.resolve(value)` adopts the settled value in async functions, sync `Promise<T>` functions, and annotated arrows. `Promise.all` and `Promise.allSettled` lower only as the whole `await` of a `const`/`let` declaration or an expression statement inside an async function, with an array literal whose elements are `fetch(...)`, `Promise.resolve(value)`, or plain expressions. `fetch` elements contribute the response body text (Morph's `fetch` promise value), and input order is preserved. `Promise.allSettled` produces `{ status: "fulfilled", value }` / `{ status: "rejected", reason }` objects. `Promise.race` and `Promise.any` accept only already-settled plain values or `Promise.resolve(value)`; the first element wins while later elements are still evaluated for side effects.

Sequential evaluation is accepted — parallel execution is an optimization, not a requirement for the first version. Pending work and shapes the eager lowering cannot represent stay rejected by `morph check`: `Promise.resolve(fetch(...))`, nested `await`, promise-valued identifiers inside combinators, nested combinators, `new Promise(...)` inside combinators, `fetch` inside `race`/`any`, empty `race`/`any` arrays, spread/elided elements, `return Promise.resolve()` without a value, `Promise.resolve(...)` as the expression body of a fire-and-forget (`Task`/`void`) function, and every combinator position other than the supported `await` forms. `Promise.reject` and other statics remain `mx-js-member`.

**Target:** correct result ordering and rejection behavior; parallel execution is an optimization, not a requirement for the first version.

**Depends on:** Part 0.

**Owns:** Promise runtime.

**Exit:** a dashboard that awaits multiple requests through `Promise.all` builds and returns results in input order.

### 3F — `fetch` request/response docs

**Shipped:** `fetch(url, { method, headers, body })` and the full `Response` API are documented and covered by `tests/runtime/conformance/pass-fetch-request` plus `tests/translate/test_fetch_request.py`. The fixture exercises GET, POST, request headers/body, `status`/`ok()`/`statusText`, response `headers.get`/`has`, `json()`, `bodyUsed`, `clone()`, and `arrayBuffer()`. While verifying the codegen path, `data.ok` on a `JsValue` from `response.json()` was fixed to keep bracket access instead of colliding with `Response.ok`; `.then` callback parameters still lower `r.ok()` correctly.

**Target:** verify the codegen path, add examples for POST/headers/body and `response.headers.get(...)`, and add a conformance fixture.

**Depends on:** Part 0.

**Exit:** ✅ docs and fixtures cover GET, POST, headers, body, status, and JSON.

## Part 4 — Standard library

Each subpart is additive and owns its runtime header. Do not change `JsArray`/`JsObject` representation from a standard-library part; add overloads/helpers instead.

### 4A — `Date`

**Shipped:** `new Date()` / `new Date(ms)` / `new Date(text)` / `new Date(year, month, day?, hours?, minutes?, seconds?, ms?)` lower to the native `morph::Date` value type (`runtime/cpp/types/js_date.h`). `Date.now()` and `Date.parse(text)` produce `JsNumber`; `getTime`/`valueOf`, `toISOString`, and the local/UTC calendar getters lower to runtime methods. Invalid dates report `NaN`; `toISOString()` throws a catchable `RangeError`, and the build scan enables exceptions for generated `toISOString(` calls. ISO parsing covers `YYYY-MM-DD` (UTC) and `YYYY-MM-DDTHH:MM[:SS[.sss]][Z|±HH:MM|±HHMM]` (no offset = local), including 24:00 rollover and day overflow within 1–31. Timezone-aware formatting (`toString`, `toLocaleString`), `getTimezoneOffset`, and setters are out of scope and rejected with `mx-js-method`; unsupported statics are `mx-js-member`; `Date()` without `new`, spreads, and over-arity calls are `mx-js-syntax`. Date values also need exact `: Date` annotations at boundaries (parameters, returns, class fields, and locals); unannotated boundaries, destructuring, assignments to untyped targets, and module exports of Dates or Date-producing functions/classes are rejected. Generic JS value positions — `String`/`Number`/`Boolean`/`parseInt`/`parseFloat`, `Math`/`Number.is*`, `JSON.stringify`/`Date.parse`, template interpolation, operators, conditions, `switch`, array/object literals, JSX text, iteration, and unsupported members — are rejected too, so a Date value never reaches C++ that cannot compile.

**Target:** construction, `Date.now`, `Date.parse`, `getTime`, `toISOString`, and calendar/time getters. Timezone-aware formatting is out of scope; document the supported subset.

**Depends on:** Part 0.

**Owns:** date runtime.

**Exit:** ✅ `tests/runtime/conformance/pass-date` plus `tests/translate/test_date.py` cover construction, parsing, getters, invalid dates, and the catchable `RangeError`; fail fixtures cover `Date()` without `new`, unsupported statics, spread, over-arity, unsupported instance methods, and Date values in generic JS positions (conversions, operators, and members).

### 4B — `RegExp`

**Shipped:** regex literals lower to the native `morph::RegExp` value type (`runtime/cpp/types/js_regexp.h`), a `std::wregex` wrapper that matches UTF-16 code units — the same units JavaScript uses without the `u` flag. Literals accept no flags or `i` (ASCII-only case folding); every other flag is `mx-js-syntax`. Patterns are validated and translated before codegen (`crates/morph-parser/src/regexp.rs`): `.` becomes `[^\n\r\u2028\u2029]`, `\s`/`\S` expand to the JS whitespace set, `\uXXXX`/`\xHH`/`\cX` and identity escapes are normalized, and bare `}`/`]` are escaped. Lookbehind, named groups, backreferences, Unicode property escapes, `\u{...}`, surrogate and octal escapes, `\S` inside classes, class ranges built from escape classes, malformed/out-of-order quantifiers, quantifiers on lookaheads, and repeated quantifiers are rejected with `mx-js-syntax`.

`.test(text)` returns a `bool`; `.exec(text)` returns `null` or an array-like `JsValue` with numeric keys (`m[0]` full match, `m[1]`… captures), `length`, `index`, `input`, and `groups`/`indices` as `undefined`. Exec results are restricted to indexing, those properties, `null` comparisons, truthiness, aliases, and assignment to another exec-result local; every generic sink (call arguments, returns, templates, operators, arrays/objects, JSX, exports) is rejected rather than emitting a value that cannot compile. Regex values support only direct `.test`/`.exec` calls — no member reads, computed access, operators, conditions, reassignment, class fields, parameter defaults, or exports. `new RegExp(...)` and bare `RegExp` are `mx-js-member`; `: RegExp` annotations are `mx-js-syntax`. Module-scope `const` regexes lift to reactive lambdas; `morph/api.h` includes the regex runtime only when a RegExp binding exists.

**Target:** regex literals plus `.test` and `.exec`; document unsupported flags/features. Validation and text search are the target, not full regex parity.

**Depends on:** Part 0.

**Owns:** regex runtime.

**Exit:** ✅ `tests/runtime/conformance/pass-regexp` plus `tests/translate/test_regexp.py` cover literals, flags, aliases, captures, misses, UTF-16 dot/astral/class behavior, whitespace escapes, lazy quantifiers, lookaheads, exec-result properties, and reassignment; 20 `fail-regexp-*` fixtures cover flags, unsupported patterns, `new`/bare `RegExp`, value/member/operator/condition/export/return sinks, destructuring, assignment, class fields, annotations, arity, spread, exec sinks, calls, parameter defaults, templates, and JSX.

### 4C — `Map` / `Set`

**Shipped:** `new Map()`/`new Set()` lower to the native `morph::Map`/`morph::Set` types (`runtime/cpp/types/js_collections.h`). Storage is a shared `std::vector<JsValue>` in insertion order; copying a collection shares storage, matching JS reference semantics. Map keys use `js_same_value_zero`: `NaN` matches `NaN`, `+0`/`-0` are the same key, and objects/arrays compare by identity. An optional array literal seeds the collection; Map entries must be exactly `[key, value]` pairs, and Set arrays cannot contain holes.

Methods: Map `get`/`set`/`has`/`delete`/`clear`/`keys`/`values`/`entries`/`forEach`; Set `add`/`has`/`delete`/`clear`/`keys`/`values`/`entries`/`forEach`. `.size` is the only readable member (JS property, emitted as `.size()`). `delete` returns `bool`; `set`/`add` return the collection so calls chain; `clear`/`forEach` return `void`, so they must be standalone statements. `keys`/`values`/`entries` return insertion-ordered `JsArray` snapshots; direct `for...of` over a Map yields `[key, value]` pairs and over a Set yields values. `forEach` accepts inline arrow/function callbacks with zero, one, or two parameters — the third JS argument (the collection) is rejected. Aliases and same-kind reassignment are supported. Module-scope and component-level `const` collections keep one identity via static-returning lambdas; `morph/api.h` includes the collection runtime only when a Map/Set binding exists.

`morph check` rejects annotations (`: Map<...>`/`: Set<...>`), parameters, parameter defaults, returns, exports, class fields, call arguments, JSX, templates, spread, array/object literals, operators, conditions, computed access, destructuring, `for...in`, calling a collection, bare `Map`/`Set` and static members (`mx-js-member`), compound assignment (`mx-js-op`), copy-construction from an existing collection, `forEach` callbacks that are not inline or that take three parameters, and mutating a collection from inside its own `for...of` body or `forEach` callback (directly or through a declaration alias). The native iterator cannot reproduce JS mutation-during-iteration behavior, so that shape is rejected instead of returning wrong entries.

**Exit:** ✅ `tests/runtime/conformance/pass-collections` plus `tests/translate/test_collections.py` cover construction, duplicate keys/values, SameValueZero `NaN` and object keys, all methods, insertion-ordered iteration, `forEach` arities, aliases, reassignment, module-scope collections, and component consts; 21 `fail-collection-*` fixtures and 14 `check-parity.py` cases cover annotations, fields, parameters, defaults, value/member/operator/condition sinks, copy construction, bad entries, unknown methods, computed access, destructuring, JSX, templates, spread, `for...in`, `forEach` arity, mutation during iteration, assignment, and exports.

### 4D — `Object` / `Array` statics

**Shipped:** `Object.assign`, `Object.fromEntries`, `Object.hasOwn`, `Array.from`, and `Array.of` lower to runtime helpers in `runtime/cpp/types/js_value.h`; `Object.keys`/`values`/`entries` and `Array.isArray` keep their existing lowering. `Object.assign` copies the target, applies each source in order, and returns the copy (so the target binding is mutated in place and `same === target` holds); sources may be objects, arrays, or `JsValue`s. `Object.fromEntries` accepts arrays of `[key, value]` pairs, `Map`s, `Set`s, and `JsValue`s. `Object.hasOwn` accepts objects, arrays, and `JsValue` receivers with string, number, boolean, or JS-value keys; array receivers answer `true` for `"length"` and in-range indices. `Array.from` accepts arrays, strings (split by code point), array-likes with `length`, `Map`s (entries), `Set`s (values), and `JsValue`s; the mapping-callback form is rejected. `Array.of` builds a `JsArray` from its arguments and keeps an array argument as one nested value. Module-scope results keep their inferred type at every use site (dot access lowers to bracket lookups and numeric indexing works), and `Object.assign` lowers to a plain runtime function rather than a capturing lambda so it is valid at namespace scope.

`Object.keys`/`values`/`entries`, `for...in`, and `JSON.stringify` share JavaScript OwnPropertyKeys order: integer-index keys ascending, then other keys in insertion order. Array literals preserve elisions as holes; reads see `undefined`, hole-aware algorithms skip them, `for...of` yields `undefined`, enumeration omits them, and JSON writes `null`.

`morph check` rejects non-object `Object.assign` targets, primitive sources, spread arguments on all five statics, `Object.fromEntries` arity other than one or non-array/Map/Set/`JsValue` inputs, `Object.hasOwn` arity other than two or non-object/array/`JsValue` receivers and non-primitive keys, `Array.from` mapping callbacks or unsupported inputs, and using any static as a value or through computed access (`Object["assign"]`). `Array.of(...items)` stays blocked by the general call-spread gate (Part 5A).

**Exit:** ✅ `tests/runtime/conformance/pass-object-array-statics` plus `tests/translate/test_object_array_statics.py` cover assign sources/identity/module scope, `fromEntries` arrays/Map/Set, `hasOwn` object/array/JS-value receivers, `Array.from` arrays/strings/array-likes/Map/Set/JS values, and `Array.of` values/nesting/module scope; 15 `fail-statics-*` fixtures and 17 `check-parity.py` cases cover the rejected shapes.

### 4E — String, Number, URL, and object methods

**Shipped:** `String.at`/`codePointAt`/`concat` and `String.fromCharCode` lower through `runtime/cpp/types/js_string_extras.h`; `String.raw` lowers only as a tagged template. `at`/`codePointAt` index UTF-8 code points, which matches JS for BMP text; astral characters count as one index and `codePointAt` returns `undefined` past the end instead of a surrogate half. All other string indices (`length`, bracket access, `charAt`, `indexOf`, `slice`/`substring`/`substr`, `split("")`, padding) use UTF-16 code units like JavaScript; WTF-8 preserves lone surrogate halves through slicing, and printed output maps them to U+FFFD. `Number.MAX_SAFE_INTEGER`/`MIN_SAFE_INTEGER`/`EPSILON`/`MAX_VALUE`/`MIN_VALUE`/`POSITIVE_INFINITY`/`NEGATIVE_INFINITY`/`NaN`, `Number.isSafeInteger`, and `Number.parseInt`/`parseFloat` lower through `js_number_extras.h`; the remaining safe `Math`/`Number` members were audited against the runtime tables (no new gaps). `Object.hasOwnProperty` reuses the 4D `js_object_has_own` helper for objects, arrays, vectors, strings, and `JsValue` receivers.

`new URL(input, base?)` and `new URLSearchParams(init?)` lower to `morph::URL`/`morph::URLSearchParams` (`runtime/cpp/types/js_url.h`). URLs parse absolute input and relative references against a base; URL fields (`href`, `protocol`, `username`, `password`, `hostname`, `host`, `port`, `pathname`, `search`, `hash`, `origin`) are read-only, while `url.searchParams` is live, so `append`/`set`/`delete`/`sort` update the serialized URL. URLSearchParams accepts a query string, `[name, value]` pairs, an object, another params object, or nothing, and supports `size`, `get`, `getAll`, `has`, `append`, `set`, `delete`, `sort`, `keys`, `values`, `entries`, `forEach`, and `toString`. `delete` lowers to the C++ `remove` method.

The new array methods (`findLast`, `findLastIndex`, `reduceRight`, `toSorted`, `toReversed`, `toSpliced`, `with`, and `copyWithin`) lower through `js_array_extras.h`, with `std::vector<T>` overloads. `copyWithin` mutates in place and returns the array; every other new method copies first, leaving the receiver unchanged. `with` and `toSpliced` accept negative indices.

`morph check` rejects direct `String.raw(...)` calls, `String`/`Number` statics used as values, unsupported URL members, URL field assignment, URL/URLParams constructor arity or spread, bad params method arity, `hasOwnProperty` on primitive receivers, and array-extra methods on non-array receivers. Method arity errors report `mx-js-syntax`; unsupported members/methods report `mx-js-member`/`mx-js-method`.

**Exit:** ✅ `tests/runtime/conformance/pass-string-number-url` plus `tests/translate/test_string_number_url.py` cover string/number helpers, `hasOwnProperty` receivers, absolute/relative URLs, live `searchParams`, all params constructors/mutations, every new array method (copy vs in-place), and module-scope URL/array values read from JSX; 15 `fail-*` fixtures and 21 `check-parity.py` cases cover the rejected shapes.

## Part 5 — Language surface

Every Part 5 item is committed. The decisions that previously offered “implement or keep rejected” are resolved in favor of implementation; any residual rejection is limited to a form whose JavaScript semantics cannot be preserved.

### 5A — Rest parameters and general spread

**Shipped:** a rest parameter lowers to one trailing `JsArray` on top-level module function declarations and class constructors. Fixed parameters may precede the rest element; the constructor body can read both fixed and rest parameters by their source names. Calls and `new` expressions pack the entire tail after the fixed arguments into one `JsArray` via `morph::js_array_pack`, including an empty tail, plain values, spreads, and mixed sequences. The tail is built from a braced initializer list so plain and spread elements evaluate left to right; fixed arguments keep their normal evaluation. Imported rest signatures are resolved through the module graph for both `morph build` and `morph check`, and the lint cache fingerprint includes them so a changed target module cannot leave stale diagnostics. Rest callables are callable directly, through `on*` JSX handler refs, and inside handler arrows. Event handlers carry their own rest-shape metadata because codegen translates stored handler text after the IR pass.

`morph check` rejects rest parameters in arrows, methods, nested functions, function expressions, and components; destructuring rest patterns (`...[a, b]`); fixed-position spreads (`f(...a, b)`); spread into fixed-arity functions or constructors; calls missing fixed arguments; and a rest callable used as a first-class value (assignment, argument, return, class value, or JSX spread prop). All rejections report `mx-js-syntax`. Rest shape metadata travels on every IR node and event, so calls in JSX text, conditions, list sources, non-event attributes, and handlers pack their tails exactly like module snippets.

**Exit:** ✅ `tests/runtime/conformance/pass-rest-spread` plus `tests/translate/test_rest_spread.py` cover zero/plain/spread/mixed tails, fixed+rest parameters, rest-only constructors, fixed constructor parameters in the body, left-to-right tail evaluation, and handler refs/arrows; 9 `fail-rest-*` fixtures and 15 `check-parity.py` cases cover the rejected shapes.

### 5B — TypeScript enums

**Shipped:** a module-scope enum declaration emits no C++ type and no runtime object. Every `Color.Red` access inlines to the member's JavaScript value — a number or a string — so arithmetic, comparison, template interpolation, annotations, and JSX text/handler expressions keep JavaScript semantics. Numeric members accept integer constants inside the safe-integer range, unary `+`/`-`/`~`, arithmetic/bitwise/shift operators, and references to earlier numeric members; bare numeric members auto-increment. String members take string literals or references to earlier string members. `const enum` lowers exactly like a regular enum (values inline; no runtime object either way). Numeric enum annotations map to `int64_t` and string enum annotations to `JsString`. Enum imports resolve through `export { ... } from` and `export *` re-export chains as metadata, not C++ symbols, and the lint cache includes the imported enum values.

`morph check` rejects mixed number/string members, fractional or computed initializers, `declare enum`, nested enums, string-named or computed member names, C++ keyword members/enum names, duplicate members, reverse mapping (`Color[0]`), computed/dynamic access, unknown members, assignment to a member, and using the enum name as a value. All rejections report `mx-js-syntax`.

**Exit:** ✅ `tests/runtime/conformance/pass-enums` plus `tests/translate/test_enums.py` cover auto-increment, unary/arithmetic/shift/bitwise initializers, string enums, `const enum`, annotations, cross-file imports, barrel re-exports, and enum access in JSX text/handlers; 9 `fail-enum-*` fixtures and 7 `check-parity.py` cases cover the rejected shapes.

### 5C — `typeof` / `instanceof`

**Shipped:** `typeof` returns JavaScript's tag through `morph::js_typeof(...)` for dynamic values. Tags distinguish `undefined`, `boolean`, `number`, `bigint`, `string`, `function`, and `object`; `null`, arrays, objects, class instances, date/regexp/collection/URL natives, and window handles report `"object"`; classes and builtin constructors report `"function"`. Side-effect-free leaves (literals, `undefined`, `NaN`, `Infinity`, global builtins, class names, state setters, and `this` in instance/static methods) are classified statically, while compound or reassigned operands evaluate once through the runtime helper.

`instanceof` checks builtin constructors (`Object`, `Array`, `Function`, `String`, `Number`, `Boolean`, `Date`, `RegExp`, `Map`, `Set`, `URL`, `URLSearchParams`) through `morph::JsBuiltinTag` and declared or imported classes through RTTI-free class tokens. Every emitted class carries a virtual `__morph_instanceof_impl` token check and delegates to its base, so a derived instance matches both derived and base names; `-fno-rtti` stays enabled. Imported classes and `export { X as Y } from` aliases resolve through the module graph, so construction and `instanceof` agree on the underlying C++ class. Both operators lower in normal expressions, JSX text, conditions, and event handlers, including narrowing shapes such as `if (typeof value === "string")`.

`morph check` rejects `typeof` operands that have no runtime value (interfaces, type aliases, type-only imports, namespaces, enums, and unsupported JS builtins) and `instanceof` right-hand sides that are not a declared/imported class or a supported builtin constructor. Type-only names do not silently become runtime objects.

**Exit:** ✅ `tests/runtime/conformance/pass-typeof-instanceof` plus `tests/translate/test_typeof_instanceof.py` cover literal/`undefined`/`null`/`NaN`/`Infinity` tags, classes, builtins, instances, window handles, `typeof this`, side-effect order, builtin/class/imported/inherited `instanceof`, barrel re-exports, narrowing conditions, JSX text, and handlers. `fail-typeof-op` and `fail-instanceof-op` cover rejected operands, and the operator unit tests cover static classification, runtime-tag fallback, and class-token emission.

### 5D — Namespace imports

**Shipped:** `import * as ns from './lib.ts'` is a first-class binding resolved through the module graph. Every exported name of the target is seeded under a dotted metadata key (`ns.value`, `ns.fn`, `ns.Class`, `ns.Enum`), so namespace members resolve exactly like named imports without rewriting source text:

- values and consts (`ns.token`), function calls (`ns.greet("x")`), default exports (`ns.default(...)`), and shared signals;
- rest-parameter functions and constructors pack their call tails into one `JsArray`, including plain/spread/mixed tails;
- classes support `new ns.Class(...)`, methods, static fields, static methods, and static getters/setters; imported aliases keep their field/accessor/constructor metadata so `instanceof` and construction agree;
- enum members inline to their JavaScript values (`ns.Kind.Red`, `ns.Kind.Green`);
- `typeof ns.fn`/`typeof ns.Class` classify as `"function"` and `instanceof ns.Class` uses the class token, including inheritance;
- `export { X as Y } from` and `export *` re-export chains are followed, and namespace member type inference (`ns.obj.field`) keeps dot/bracket access correct.

Namespace members work in module initializers, JSX text, conditions, list sources, non-event attributes, and event handlers. Codegen threads each node/handler's namespace aliases plus class-accessor and rest metadata, because those JSX expressions are translated after the IR pass.

`morph check` rejects namespace imports from non-source modules (`morph`/runtime modules), bare namespace values (only member access has a C++ meaning), writes and updates to namespace members (`ns.x = …`, `ns.x++`), namespaced JSX tags (`<ns.Card />`, reported as `mx-tag`), `typeof ns.Enum` (enums have no runtime object), and `instanceof` against a namespace member that is not a class. All except the JSX-tag form report `mx-js-op`; runtime-module imports report `mx-js-syntax`.

**Exit:** ✅ `tests/runtime/conformance/pass-namespace-import` covers module values, default exports, rest calls, enums, classes, inheritance, statics/accessors, `typeof`, `instanceof`, `export *`/renamed re-exports, and JSX text/handlers/list/conditional paths; `check-parity.py` builds the `namespace_import` case; linter unit tests cover supported members and every rejected shape.

### 5E — Function values in object literals

**Decision:** implement `{ f: () => 1 }` with explicit closure storage rather than leaving the construct rejected. Data-only objects keep `JsObject`; function-valued properties use a callable carrier so captures and `this` semantics survive storage and invocation. Never pass a closure through as a method name.

**Shipped:** function values use a shared, type-erased `JsFunction` carrier (`runtime/cpp/types/js_value.h`). Arrows wrap with `morph::js_function`; function expressions and method shorthand wrap with `morph::js_method`, which appends the call-site receiver as `_jsThis`. Copies share the implementation pointer, so `o.f === o.f` holds and `typeof o.f` reports `"function"`. Calls on a `JsObject`/`JsValue` receiver pass that receiver as `this`; extracting a member into a local and calling it passes `undefined`, matching JS non-strict behavior. Object spread and computed keys route through the same property emitter, so nested objects and merged function fields keep their carriers.

Inline arrows/function expressions and method shorthand work without annotations; unannotated parameters become `JsValue` because stored closures receive dynamic arguments. Referenced identifiers (local function declarations, arrow/function consts, and module functions) resolve through callable traits. `morph check` rejects async function values (stored calls cannot await a `Task`), rest-parameter and generic closures (the adapter cannot recover their signatures), references to functions with unannotated parameters, module-scope references to functions without a declared return type (global initializers run before the definition), and conditional/logical function values (no single callable type). Calling a fresh object literal's method stays rejected because the receiver would be evaluated twice.

**Exit:** ✅ `tests/runtime/conformance/pass-object-fn` stores arrows, method shorthand, nested objects, shorthand references, captures, and spread/computed fields, then verifies arguments, `this`, `typeof`, identity, extracted calls, and computed receiver calls at runtime; `fail-object-fn` covers the async rejection; `check-parity.py` builds `object_method` and `object_fn_capture`; codegen and linter unit tests cover wrapping, receiver calls, and each rejected shape.

### 5F — Tagged templates and `arguments`

**Decision:** implement tagged templates and the `arguments` object. Tagged templates preserve call order plus raw/cooked string arrays; `arguments` reflects the actual call arguments with JavaScript's non-arrow/arrow distinction. Forms that cannot preserve those semantics are rejected precisely rather than approximated.

**Shipped:** a tagged template evaluates its tag first (the tag stays a direct identifier/arrow call so default arguments and declarations keep their shape), then builds the strings array, then evaluates substitutions left to right inside an IIFE before invoking the tag. The strings array carries cooked segments and a `.raw` array of raw segments through `morph::js_template_strings`; `.raw` reads normalize through `morph::js_array_view`. Supported tags are local function declarations, `const` arrow/function values, inline arrows, and the builtin `String.raw`. Fixed tags receive the strings array plus their substitutions; rest tags (`fixed == 0`) receive one packed `[strings, ...substitutions]` array, and tags with fixed parameters plus a rest receive the strings array, the fixed substitutions, and the packed rest. Substitutions beyond a fixed tag's arity, member/computed/dynamic/function-expression/async/generic/component tags, explicit type arguments, and non-template `String.raw(...)` calls report `mx-js-syntax`.

`arguments` is a real `JsArray` inside non-arrow functions and class constructors that declare a rest parameter: it packs each fixed parameter (boxed with `morph::js_value_from`) followed by the rest tail (spread with `morph::js_spread`), so `.length`, indexing, `.join`, and every other array method keep JS semantics. Lexically nested arrows capture the enclosing `arguments` binding. Constructors inject the pack at the top of the body so field initializers and reads agree. `morph check` rejects `arguments` outside a rest function/constructor, in parameter defaults, in `super(...)` arguments, any binding/assignment/update of the name, and fixed parameters whose C++ type cannot be boxed into `JsValue`.

Declared `string[]`/`Array<string>` values (parameters, rest parameters, `.raw` locals, and string-only array literals) now track their element type, so indexed reads concatenate through `morph::js_string_concat` instead of assuming a numeric `JsNumber`. Unknown element types keep the historical numeric coercion.

**Exit:** ✅ `tests/runtime/conformance/pass-tagged-template` covers rest tags (with and without substitutions), fixed tags with defaults, const-arrow tags, evaluation order, cooked/raw segments, and `String.raw`; `tests/runtime/conformance/pass-arguments` covers fixed+rest packing, zero-argument calls, arrow capture, and constructors. `fail-tag-*` (7 fixtures) and `fail-arguments-*` (8 fixtures) cover every rejected shape; `check-parity.py` builds the tagged-template/arguments cases and expects each rejection; codegen and linter unit tests cover strings/staging, `.raw`, rest packing, constructor bodies, and arrow capture.

### 5G — Lower-priority operators and build-time constants

`void expr` evaluates its operand once and yields `undefined`. `>>>` and `>>>=` lower through `morph::js_unsigned_right_shift`, which applies ToUint32 to both operands and returns a non-negative number in `0..2^32-1`; native numeric assignment targets narrow explicitly.

`delete obj.key` and `delete obj[key]` lower to `morph::js_delete_property` when the receiver is a binding initialized with an object literal (or annotated `{}` / `object`) and never reassigned. The linter rejects arrays (element deletion is not lowered), class/unknown receivers, nested member chains, bare variables, and reassigned bindings with precise `mx-js-op` messages.

`import.meta.env` reads build-time constants from the `env` map in `morph.config.json`. Static `.KEY` access inlines the configured string or `undefined`; the bare `import.meta.env` object builds a sorted `JsObject`; JSX text and event-handler snippets receive the same map. Other `import.meta` fields, dynamic access, and writes/updates are rejected by `morph check`.

**Exit:** ✅ `tests/runtime/conformance/pass-js-5g` covers `void` effects, shift edge cases and `>>>=`, static/computed/missing-key deletion, known/missing/bare env values, and JSX/handler env reads. `fail-js-delete-*` (4 fixtures) cover rejected delete shapes; `check-parity.py` builds `delete_op`, `unsigned_shift`, `void_op`, and `import_meta_env`, and expects `delete_array_op`, `delete_nested_op`, `delete_reassigned_op`, and `import_meta_url` to reject. Linter and codegen unit tests cover the accepted shapes and emissions.

## Part 6 — Platform and JSX

### 6A — Persistent storage

Shipped as `morphStorage`, a `'morph'` runtime export. The surface is method-only and string-only: `getItem` (`string | null`), `setItem` (`boolean`), `removeItem`, `clear`, `key(index)` (`string | null`), and `length()`. Keys and values coerce with JavaScript `String()`. `localStorage` remains an `mx-js-global` rejection because property syntax, bracket access, the `storage` event, origin scope, and quota exceptions are part of its contract.

Each app gets one file (`$MORPH_STORAGE_DIR/<app>/storage.dat` in tests, otherwise the platform data directory). Writes are atomic and roll back on failure; a missing file is empty, and a corrupt file degrades to empty instead of aborting. The store is capped at 1 MiB of key + value bytes, and `setItem` returns `false` on cap or write failure rather than throwing. Unsupported members, property/bracket syntax, wrong arity, spreads, constructors, and bare-value use are rejected by `morph check` (`mx-js-member` / `mx-js-syntax`); using the API without `import { morphStorage } from 'morph'` reports `mx-no-morph-import`.

**Exit:** ✅ `tests/runtime/conformance/pass-js-6a` covers every method, coercion, insertion order, whitespace/newline values, the cap boundary, and includes a two-run persistence probe (the second headless run prints `storage-runs 2`). `fail-storage-*` (6 fixtures) cover rejected members, property syntax, bracket access, arity, spreads, and bare values. `tests/runtime/check-storage.sh` exercises empty/missing files, reload, corrupt-file recovery, cap refusal, save-failure rollback, and binary-safe values with and without exceptions. `check-parity.py` builds `storage_api`, expects the six rejection cases, and rejects `storage_missing_import`.

### 6B — Clipboard

Shipped as `morphClipboard`, a `'morph'` runtime export. The surface is method-only: `readText()` returns `string`, `writeText(value)` returns `boolean`, `readHtml()` returns `string`, `writeHtml(value)` returns `boolean`, and `hasHtml()` returns `boolean`. Writes coerce with JavaScript `String()`, so numbers, booleans, `null`, and `undefined` write their JS text forms. HTML is the rich-text interchange format: `writeHtml` stores the payload with a generated plain-text companion, and `readText()` derives text from HTML when no text target exists. `navigator.clipboard` remains an `mx-js-global` rejection because its permission prompt, Promise rejection, secure-context requirement, and arbitrary `ClipboardItem` MIME types are part of its contract; the synchronous OS clipboard cannot keep that promise, so the name changes under Name Follows Behavior.

The runtime uses native platform backends instead of GLFW's text-only clipboard. X11 owns `CLIPBOARD` on a dedicated connection/thread and answers `TARGETS`, `UTF8_STRING`, `text/plain`, and `text/html` requests; Wayland creates a `wl_data_source` offering `text/plain;charset=utf-8` and `text/html`, and reads the selection offer's MIME list; macOS uses `NSPasteboard` (`public.html` + `public.utf8-plain-text`); Windows uses the registered `HTML Format` (`CF_HTML`) plus `CF_UNICODETEXT`. `core/window.cpp` installs the backend when the first window is created; `core/clipboard.h` keeps the surface injectable for headless tests. With no backend or no live window, reads return `""` and writes/probes return `false` — module initializers run before window creation, so this degradation is observable at module scope. On Wayland, writes require a recent input serial, so a background timer running while the window is unfocused can report `false`. Reads returning `""` deliberately do not distinguish an empty clipboard from an unavailable one. Unsupported members, property/bracket syntax, wrong arity, spreads, and bare-value use are rejected by `morph check` (`mx-js-member` / `mx-js-syntax`); using the API without `import { morphClipboard } from 'morph'` reports `mx-no-morph-import`.

**Exit:** ✅ `tests/runtime/conformance/pass-js-6b` covers module-scope no-window behavior for text and HTML, argument coercion, direct string chaining (`readText().toUpperCase()`), and handler roundtrips. `fail-clipboard-*` (9 fixtures) cover rejected members, property syntax, bracket access, arity, spreads, bare values, and the HTML variants. `tests/runtime/check-clipboard.sh` exercises no-backend degradation, text/HTML write/read, empty/multiline/unicode text, HTML-to-text conversion, failure reporting, and backend replacement with and without exceptions. `tests/runtime/check-clipboard-x11.sh` exercises live X11 selection ownership and conversion on a separate connection. `check-parity.py` builds `clipboard_api` and `clipboard_html_api`, expects the nine rejection cases, and rejects `clipboard_missing_import`.

### 6C — `requestAnimationFrame`

Shipped as the browser names `requestAnimationFrame` and `cancelAnimationFrame`. The scheduling contract matches the browser for the accepted subset: callbacks are one-shot, run at the start of the next frame, receive a millisecond timestamp measured from app start, share one timestamp per frame, return positive numeric handles, and can be cancelled before they run. A callback scheduled from inside a frame callback waits for the next frame. Cancelling from an earlier callback in the same batch wins.

The runtime lives in `core/animation_frame.h`/`.cpp` and is feature-gated by `MORPH_FEATURE_ANIMATION_FRAME`; the generated main loop pumps `run_animation_frames()` before tasks and effects, and apps that never request a frame do not link the scheduler. The linter accepts synchronous inline functions/arrows with zero or one parameter and named callables whose single parameter is annotated with a numeric type; untyped named parameters, parameter defaults, and async callbacks are rejected. Multi-parameter callbacks, spreads, first-class uses, reassigned callback or handle variables, and cancellation arguments that do not provably hold an integer handle are rejected with `mx-js-syntax`/`mx-js-member`.

**Exit:** ✅ `tests/runtime/conformance/pass-js-6c` builds module-scope and component callbacks, zero/one-parameter callbacks, named callbacks, next-frame chains, handle storage, and cancellation. Fourteen `fail-animation-frame-*` fixtures cover arity, spreads, bare values, non-callable arguments, multi-parameter, async, and untyped named callbacks, nested named callbacks, non-handle and fractional cancellation, and reassigned callbacks or handles. `tests/runtime/check-animation-frame.sh` covers no requests, zero/one-parameter invocation, shared timestamps, next-frame scheduling, pre-run cancellation, and cancellation from an earlier callback, with and without exceptions. `check-parity.py` builds `animation_frame_api` and expects the rejection cases.

### 6D — Native dialogs

Shipped as `morphDialog`, a `'morph'` runtime export with `isAvailable()`, `showOpen(options)`, `showSave(options)`, `showMessage(options)`, `showConfirm(options)`, and `showPrompt(options)`. The API is synchronous: a call blocks the main thread until the OS dialog closes and returns a path, boolean, or entered text. Options are object literals with fixed keys per method (`title`, `filter`, `defaultName`, `message`, `defaultValue`); unknown keys, computed keys, spread properties, non-object arguments, wrong arity, call spread, and bare/property/bracket uses are rejected by `morph check`; using the API without `import { morphDialog } from 'morph'` reports `mx-no-morph-import`.

The runtime lives in `core/dialog.h` with the dispatcher in `core/dialog_native.h`, platform backends in `core/dialog_native_linux.h`, `core/dialog_macos.mm`, and `core/dialog_native_windows.h`, and shared filter parsing in `core/dialog_filter.h`. Linux launches `zenity` directly with `execvp` (no shell), so titles, filters, and paths cannot inject command syntax; macOS and Windows call their OS dialog APIs directly, also without a shell. The backend installs when the first window is created; module-initializer calls, headless runs, and unsupported configurations observe the fallback (`""` paths/prompts, `false` message/confirm, `isAvailable() === false`).

The browser names stay rejected: native OS dialogs take a separate title/message, block synchronously, expose filters/default names, and report cancellation as an empty string rather than `null`. `morphDialog` is therefore a distinct name under Name Follows Behavior.

**Exit:** ✅ `tests/runtime/conformance/pass-js-6d` builds every method, module-scope fallback, and handler usage. Ten `fail-dialog-*` fixtures cover unknown members, property/bracket/bare values, arity, call spread, non-object options, unknown option keys, option spread, and computed keys. `tests/runtime/check-dialog.sh` covers shared filter parsing, no-backend fallback, backend installation, argument forwarding, cancel behavior, confirm/message results, and backend clearing with and without exceptions. On Linux it drives the zenity backend through a fake helper; on macOS and Windows it exercises the native backend installation path without opening UI. `check-parity.py` builds `dialog_api`, expects the rejection cases, and rejects `dialog_missing_import`.

### 6E — Global helpers

Shipped under the JavaScript names: `isNaN`, `isFinite`, `encodeURI`, `encodeURIComponent`, `decodeURI`, `decodeURIComponent`, `atob`, `btoa`, `structuredClone`, `queueMicrotask`, `crypto.randomUUID`, and `console.debug`/`assert`. The shared names stay honest under Name Follows Behavior because every accepted input produces the JavaScript result; anything Morph cannot reproduce fails `morph check` instead of compiling to a different behavior.

`isNaN`/`isFinite` coerce with `Number()`, so they match the globals rather than the strict `Number.isNaN`/`Number.isFinite` predicates. The URI helpers percent-encode/decode UTF-8 with the JavaScript reserved sets and throw a catchable `URIError` for malformed escapes or invalid UTF-8. `btoa` encodes Latin-1 code points and throws `InvalidCharacterError` above U+00FF; `atob` implements forgiving base64 (whitespace ignored, optional padding, invalid input throws) and emits UTF-8 for decoded code points so `atob(btoa(text))` round-trips Morph's UTF-8 strings while preserving the JavaScript text contract.

`structuredClone` deep-clones primitives, arrays, plain objects, and `Error`/`Object` instances, preserving cycles and shared references. Function values, class instances, and native value types (`Date`, `URL`, `URLSearchParams`, `RegExp`, `Map`, `Set`) throw a catchable `DataCloneError`; direct `new` instances, zero/multiple arguments, spreads, and transfer options are rejected at check time. `queueMicrotask` takes one synchronous zero-parameter inline callback or module-scope named callable, returns `undefined`, and drains FIFO until empty at every task boundary: module init, input callbacks, timer callbacks, animation-frame callbacks, reactive effects, and each main-loop turn. Nested microtasks run in the same checkpoint.

`crypto` is method-only and exposes `randomUUID()` (canonical lowercase UUID v4); `getRandomValues` remains rejected because typed arrays are unsupported. `console.debug` shares the log destination, and `console.assert(condition, ...data)` prints `Assertion failed` / `Assertion failed: <data>` to stderr only when the condition is falsy, returning `undefined`. Other console methods remain rejected.

**Exit:** ✅ `tests/runtime/conformance/pass-js-6e` covers UUID shape, `typeof` tags for helpers and `crypto`, coercion, URI reserved sets, base64 Unicode round-trips, clone fields/cycles, module and handler microtasks, assertion-argument evaluation, module-scope assertions, and debug output. `pass-js-globals-shadow` proves a module binding named like a native helper shadows it instead of being typed or lowered as the built-in. Ten `fail-js-*` fixtures cover first-class helper use, spread, arity, clone arity/native instances, microtask callback shape/async callbacks/local named callables, crypto members, and unsupported console methods. `tests/runtime/check-js-globals.sh` runs 56 checks with exceptions and 51 without, covering coercion, malformed UTF-8, base64 errors, clone aliases/cycles, UUID shape, and FIFO microtasks. `check-parity.py` builds `js_globals_api`/`js_globals_shadow` and expects the rejection cases.

### 6F — JSX spread props

Shipped as parse-time expansion of statically known spread shapes. Inline object literals, the component's typed `props` parameter, module-scope `const` object literals, and component-top-level `const` object literals expand to explicit props before lint and IR. Module/component const keys lower to member reads (`base["title"]`) so later object mutation stays visible. Attribute order is preserved: later attributes override earlier spread keys, matching JSX.

`<Card {...props} />` expands to the current component's declared keys, so required-prop analysis passes and the wrapper forwards exactly its props contract. Expanded keys still go through ordinary prop checks: extras report `mx-component-prop`, missing required keys `mx-component-required`.

Unsupported shapes fail `morph check` with `mx-js-syntax`: any native-element spread, opaque expressions (call results, imported objects, parameters other than `props`), object literals with computed keys/methods/accessors/nested spreads, and local bindings that shadow an object but are not `const` object literals.

**Exit:** ✅ `tests/runtime/conformance/pass-jsx-spread` covers module/component const spreads, inline object literals, `{...props}` forwarding, override order, optional props, and a state-backed spread value. Six `fail-jsx-spread-*` fixtures cover native, opaque, object-shape, shadowed-binding, unknown-prop, and missing-required cases. `check-parity.py` builds the literal/module/local/props/override/import cases and expects six rejections, including a list-callback parameter that shadows a same-named module object. Parser tests pin expansion, issue reporting, and nested-binding shadowing; a codegen test pins `::`-qualified prop bindings against double qualification.

### 6G — Component children

Shipped as a compile-time slot model. A component that declares `children: MorphChildren` (or destructures `children` untyped) renders `{children}` or `{props.children}`; the caller's JSX tree is substituted at build time under the caller's lexical bindings, while conditions around the slot use the wrapper's frame — `{signedIn && children}` and `{signedIn ? children : <Login />}` gate correctly, and wrappers forward their slot (`<Inner>{props.children}</Inner>`). `layout.mx` files are the same mechanism applied to routes. The slot has no runtime value: member access, truthiness tests, list sources, `children=` attributes, and prop-value uses fail `mx-component-children` in the linter and the IR builder.

`morph check` reports `mx-component-children` for nested content on a component that declares no slot (graph-resolved for imports), before the IR builder's defensive rejection. Empty and comment-only children normalize to no children and stay allowed. Content that is data still passes through typed props.

**Exit:** ✅ `pass-component-children` builds wrapping, gating, and forwarding; `pass-layout-groups` builds root/group layouts over grouped routes; `fail-component-children` still rejects nesting on a slotless component and `fail-component-children-value` rejects reading the slot as a value; `pass-component-children-empty` builds with empty and comment-only children. Linter, parser-route, and IR-builder tests cover local, cross-file, forwarded, gated, and layout-wrapped shapes. Docs describe the slot contract, layouts, route groups, and subtree-scoped CSS.

## Part 7 — Docs and claims

Docs ship with the feature, not after it:

- `docs/guides/deployment.md` — ✅ the updater example uses `async`/`await`, and `import.meta.env.APP_VERSION` is now a real build-time constant configured in `morph.config.json` (Part 5G).
- `docs/javascript/async.md` — ✅ documents `fetch` request options, synchronous `response.json()` with bracket access, timer argument limits, and the unsupported Promise forms.
- `docs/javascript/overview.md` — ✅ “What’s Not Supported Yet” is accurate and links to this plan for known contract gaps.
- `docs/errors/*` — add or update the error page for every new rejection.
- `docs/docs.registry.json` and `docs/future/index.md` — keep titles, descriptions, keywords, and sidebar order in sync.
- Reference apps — add the CRUD/list, API dashboard, and settings fixtures as the acceptance gate.

## Dependency graph

```text
Part 0 (contract gate)
├─ 1A ──> 1B
│      └> 2D
├─ 1C
├─ 1D
├─ 2A, 2B, 2C
├─ 2E (after module-bindings design)
├─ 3A ──> 3B
├─ 3C, 3D, 3E, 3F
├─ 4A, 4B, 4C, 4D, 4E
├─ 5A, 5B, 5C, 5D, 5E, 5F, 5G
└─ 6A, 6B, 6C, 6D, 6E, 6F, 6G
```

After Part 0, the independent branches can run in parallel. Only the arrows above impose ordering.

## Shared seams and ownership

A part may **add** to a seam, not change its representation. If a representation change is unavoidable, it lands in the owning part first with all consumers' fixtures green.

| Seam | Owner | Other parts may |
|---|---|---|
| `var_types`, `JsLateValue`, `Signal<T>` | 1A | read; add variants only through 1A |
| Class emitter | 1B | add class features only through 1B |
| Assignment/pattern emitter | 1C | add patterns only through 1C |
| Loop emitter | 1D | add loop forms only through 1D |
| Statement/expression emitter | 2A–2C | add new arms; no rewrites of existing arms |
| Declaration analysis | 2D | read; TDZ rules only through 2D |
| Module builder | 2E | coordinate with 5D; no parallel edits |
| `JsValue` member lowering | 3A | use it; no duplicate lowering |
| `morph::net::Response` | 3B/3F | add methods; no signature changes |
| Promise runtime | 3E | additive helpers only |
| Runtime containers (`JsArray`, `JsObject`, `Map`, `Set`) | 4C/4D | additive overloads only |
| Enum emitter | 5B | no parallel edits |
| Operator emitter | 5C/5G | add operators; no rewrites |
| Component prop analysis | 6F (shipped) | read; no parallel edits |
| Linter capability tables | 0 | add rows; no second copy of the table |
| Docs registry | 7 | update with each part |

## Per-part acceptance

Every part must provide:

1. A runtime/helper unit test where a runtime type is involved.
2. A translator/codegen test for the emitted C++.
3. A conformance pass fixture under `tests/runtime/conformance/`.
4. A conformance fail fixture for every form the part still rejects.
5. Docs and registry updates.

Run from the repo root:

```bash
cargo fmt --all
cargo test --workspace
cargo clippy --all-targets --all-features -- -D warnings
./tests/runtime/check-js-types.sh
./tests/runtime/check-tasks.sh
./tests/runtime/check-conformance.sh
./tests/runtime/run-selftests.sh
```

A part is not done until the reference app it unblocks builds without a `.cpp` helper.

## Explicit non-goals

Do **not** chase browser parity:

- DOM (`document`, `window`, `location`, `history`, `navigator`), event constructors, `addEventListener`.
- Full `Intl`, locale/timezone formatting, TypedArrays, `Proxy`, `Reflect`, `WeakMap`, `WeakSet`, `BigInt`, `Symbol`.
- Generators/`yield`, `with`, labeled jumps, dynamic `import()`, decorators, `eval`, the `Function` constructor.
- A general `Promise.then` chain runtime — Morph uses `async`/`await` coroutines. Part 3C implements only the supported `fetch`/`Response` and `Promise` compatibility surface.
- Full npm/Node compatibility; that is a separate plan ([Node.js Support](nodejs.md)).
- Browser network APIs beyond HTTP `fetch` (`WebSocket`, `EventSource`, `XMLHttpRequest`) until a concrete app requires them.

Morph should expose native equivalents (`useWindow`, clipboard, storage) instead of pretending to be a browser.

## Current state

| Piece | State |
|---|---|
| Current baseline (above) | ✅ Shipped |
| Late-assigned JS values (`JsLateValue`, Window handles) | ✅ Shipped in `7b9774e` |
| General array methods, object spread, component-body destructuring | ✅ Shipped |
| `Response.json()` detection and full `Response` runtime | ✅ Shipped; dot access shipped in 3A |
| `morph check` diagnostics for rejected constructs | ✅ Shipped; grows with each part |
| App-logic contract and docs truth-up | ✅ This pass |
| Part 0 — contract integrity | 🚧 In progress — shipped rejections for unsupported `.then`/`.catch` forms, JSON extra args, timer args, JSX spreads, component children, and function-local class escapes; the remaining 🟥 row (0.1.7 codegen placeholders) stays on the contract-gate checklist |
| Part 1A — widening bindings | ✅ Shipped |
| Part 1B — class model | ✅ Shipped; function-local class metadata (0.2.17) shipped |
| Part 1C — destructuring assignment and loop bindings | ✅ Shipped |
| Part 1D — per-iteration closures | ✅ Shipped |
| Part 2A — string `switch` | ✅ Shipped |
| Part 2B — `new.target` | ✅ Shipped |
| Part 2C — `for...in` over arrays | ✅ Shipped |
| Part 2D — hoisting and TDZ | ✅ Shipped |
| Part 2E — imported module side effects | ✅ Shipped |
| Part 3A — JSON return typing and dot access | ✅ Shipped |
| Part 3B — `await response.json()` | ✅ Shipped |
| Part 3C — `.then`/`.catch` compatibility chain | ✅ Shipped |
| Part 3D — Timer extra arguments | ✅ Shipped |
| Part 3E — Promise statics | ✅ Shipped; supported eager shapes only |
| Part 3F — `fetch` request/response docs | ✅ Shipped |
| Part 4A — `Date` subset | ✅ Shipped |
| Part 4B — `RegExp` literals + `.test`/`.exec` | ✅ Shipped; no flags or `i`, array-like exec results |
| Part 4C — `Map`/`Set` | ✅ Shipped; insertion order, SameValueZero keys, array snapshots, gated generic positions |
| Part 4D — `Object`/`Array` statics | ✅ Shipped |
| Part 4E — String/Number/URL/object methods | ✅ Shipped |
| Part 5A — Rest parameters and general spread | ✅ Shipped |
| Part 5B — TypeScript enums | ✅ Shipped |
| Part 5C — `typeof`/`instanceof` | ✅ Shipped |
| Part 5D — Namespace imports | ✅ Shipped |
| Part 5E — Function values in object literals | ✅ Shipped; callable carriers preserve captures, arguments, method `this`, identity, and `typeof` |
| Part 5F — Tagged templates and `arguments` | ✅ Shipped; tags evaluate before strings/substitutions, cooked/raw segments, rest/fixed tags, and `arguments` packed from rest calls |
| Part 5G — Lower-priority operators and build-time constants | ✅ Shipped |
| Part 6A — Persistent storage (`morphStorage`) | ✅ Shipped; method-only, per-app file, atomic writes, 1 MiB cap |
| Part 6B — Clipboard (`morphClipboard`) | ✅ Shipped; synchronous, method-only, text + HTML, no permissions, `""`/`false` without a window |
| Part 6C — `requestAnimationFrame` | ✅ Shipped; one-shot next-frame callbacks, shared timestamps, numeric handles, cancellation |
| Part 6D — Native dialogs (`morphDialog`) | ✅ Shipped; synchronous native file/message dialogs, validated option objects, Linux `zenity` / macOS AppKit / Windows Win32 backends, headless fallback |
| Part 6E — Global helpers | ✅ Shipped; coercing number checks, URI/base64 helpers, `structuredClone`, `queueMicrotask`, `crypto.randomUUID`, `console.debug`/`assert` |
| Part 6F — JSX spread props | ✅ Shipped; statically known object/props/const spreads expand to explicit props, order-preserving overrides, unsupported shapes rejected |
| Part 6G — Component children | ✅ Shipped as a compile-time slot: components declaring `children: MorphChildren` render `{children}`/`{props.children}` with caller JSX substituted at build time (gating and forwarding included); nesting without a slot, or reading the slot as a value, fails `mx-component-children` |
| Part 7 — docs and claims | 📋 Continuous |

## How to use this page

1. Pick the lowest-numbered part whose dependencies are green.
2. Do not edit a seam owned by another part.
3. Make every new acceptance or rejection visible in `morph check` and in a conformance fixture.
4. Update this page and the registry when a part ships.
