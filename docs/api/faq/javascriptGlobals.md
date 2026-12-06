# JavaScript Global Helpers FAQ

## Why do these keep their JavaScript names?

Because the observable results match JavaScript for the inputs Morph accepts: same coercion, same encoding rules, same `URIError`/`InvalidCharacterError`/`DataCloneError` error names. Inputs Morph cannot reproduce are rejected at `morph check` rather than compiled to a different meaning. See [Name Follows Behavior](../naming.md).

## Are these imports?

No. They are native globals: usable without an import at module scope, in components, and in event handlers.

## Why can't I store `isNaN` in a variable?

Global helpers are direct-call only. `const parse = isNaN` fails with `mx-js-member`. The only allowed value-position use is `typeof`:

```tsx
const kind = typeof isNaN   // "function"
const cryptoKind = typeof crypto // "object"
```

## Why is `isNaN("abc")` true but `Number.isNaN("abc")` false?

Morph implements the coercing globals, not the strict predicates. The argument is coerced with JavaScript `Number()` first, so `isNaN("abc")` is `true`, `isNaN("")` is `false`, and `isNaN(undefined)` is `true`.

## Do URI helpers match JavaScript exactly?

For accepted input, yes: `encodeURI` leaves reserved characters (`;/?:@&=+$,#`) unescaped, `encodeURIComponent` escapes them, and decoders preserve the same rules. Malformed escapes and invalid UTF-8 throw a catchable `URIError`.

```tsx
try {
  decodeURIComponent("%C3")
} catch (error) {
  console.log(error.name) // "URIError"
}
```

## Why does `btoa("é")` fail?

`btoa` encodes Latin-1 code points. Characters above U+00FF throw `InvalidCharacterError`. `atob` is forgiving-base64 and emits UTF-8 code points; `atob(btoa("é"))` round-trips to `"é"`.

## What does `structuredClone` support?

Primitives, arrays, and plain objects, including cycles and shared references. Functions, class instances, and native types (`Date`, `URL`, `URLSearchParams`, `RegExp`, `Map`, `Set`) are not cloneable and throw `DataCloneError`.

```tsx
const copy = structuredClone({ name: "Ada", nested: { count: 1 } })
```

## Why does `structuredClone(new Date())` fail at check time?

`morph check` rejects direct `new` expressions for unsupported native/class instances before codegen. Use plain objects/arrays or write a C++ helper when you need richer types.

## Can I transfer ownership with `structuredClone(value, { transfer })`?

No. The second argument is rejected. `structuredClone` takes exactly one argument.

## How is `queueMicrotask` scheduled?

It appends a zero-parameter callback to a FIFO queue and drains it at the end of the current task (queueMicrotask-in-queueMicrotask runs in the same checkpoint). Checkpoints run after module initializers, input callbacks, timers, animation-frame callbacks, reactive effect passes, and once per main-loop turn.

## Why can't `queueMicrotask` take an async callback or parameters?

Morph's microtask queue is a synchronous checkpoint: callbacks must be zero-parameter and synchronous. Async callbacks and parameter-taking callbacks are rejected with `mx-js-syntax`.

## Is `crypto.getRandomValues` supported?

No. Morph's JS subset does not have typed arrays. Use `crypto.randomUUID()` for UUIDs, or write a C++ helper for raw random bytes.

## Why is `console.table`/`console.group` rejected?

Only `log`, `warn`, `error`, `info`, `debug`, and `assert` are supported. Other console members fail `mx-js-member`. `console.debug` prints like `console.log`; `console.assert(false)` prints `Assertion failed` (with data values appended) to standard error.

## Are error objects real `Error` instances?

They are JavaScript-style error objects with `name` and `message`, so `try`/`catch` code works. Apps using throwing helpers are built with exceptions enabled; if the runtime is compiled without exceptions, the same misuse aborts instead.
