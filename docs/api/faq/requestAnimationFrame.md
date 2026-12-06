# requestAnimationFrame FAQ

## Is it the same as the browser API?

It reuses the browser name because the core scheduling contract matches: a one-shot callback runs on the next frame, receives a timestamp, returns a handle, and can be cancelled. Morph accepts a smaller callback surface and rejects unsupported shapes at `morph check` instead of silently doing something different. See [Name Follows Behavior](../naming.md).

## How often does the callback run?

Once per scheduled frame. For animation, re-schedule from inside the callback:

```tsx
function tick(timestamp: number) {
  requestAnimationFrame(tick)
}
requestAnimationFrame(tick)
```

## What timestamp does the callback receive?

A monotonic millisecond timestamp from app start, not wall-clock time. It never goes backwards. Every callback scheduled for the same frame receives the same timestamp.

## Can I use an `async` callback?

No. `async` callbacks (including `async function` declarations passed by name) are rejected with `mx-js-syntax`. Morph's frame scheduler invokes the callback directly; there is no browser-style promise resumption for this API.

## Can the callback take a parameter?

Zero or one parameter whose type must be numeric. Inline callbacks may leave it unannotated; named module-scope callbacks must annotate it (`timestamp: number`).

## Can I pass extra parameters?

No. Extra parameters, spreads, and more than one callback argument are rejected by `morph check`.

## Why is my named callback rejected?

A named callback function declaration must be at module scope. A declaration nested inside another function captures stack locals that would not survive until the next frame, so it is rejected. Prefer an inline callback or a `const` arrow/function value.

```tsx
// ✓ module scope
function tick(timestamp: number) { ... }
requestAnimationFrame(tick)

// ✗ nested declaration
function outer() {
  function tick(timestamp: number) { ... }
  requestAnimationFrame(tick)
}
```

## How do I cancel a scheduled callback?

Store the handle and pass it directly:

```tsx
const handle = requestAnimationFrame(() => console.log("never runs"))
cancelAnimationFrame(handle)
```

Cancellation is safe even if the handle already ran or was never scheduled in this process.

## Why does `cancelAnimationFrame(handle + 1)` fail?

The checker only accepts values it can prove hold a frame handle: a numeric literal or a variable initialized from `requestAnimationFrame` and never reassigned. Reassigning the handle variable makes it invalid as a handle.

## Does it run before or after rendering?

Callbacks run at the start of the next runtime frame, before windows update and render. State changes made in a frame callback are reflected in the following frame.

## Can I schedule another frame from inside a callback?

Yes, on the **next** frame, not the current one — same next-frame rule browsers use.

## Do timers and `requestAnimationFrame` compete?

They are separate: `setTimeout`/`setInterval` are timer callbacks, `requestAnimationFrame` is frame-aligned. Use `requestAnimationFrame` for visual updates and timers for time-based work.

## Does an app that never uses it pay for it?

No. The scheduler is feature-gated; an app that never calls `requestAnimationFrame` does not link it.

## What about `window.requestAnimationFrame`?

`window` does not exist in Morph; the global must be called directly. `window.requestAnimationFrame(...)` is rejected with `mx-js-global`.
