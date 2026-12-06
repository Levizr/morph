# DOM Events FAQ

## What event object do handlers receive?

A React-style event object with mouse, keyboard, wheel, and input fields. Both inline handlers and function refs work:

```tsx
<div onClick={(e) => console.log(e.clientX, e.clientY)} />
<button onClick={handleClick} />
```

A zero-parameter function ref is called as `f()`, otherwise as `f(e)`.

## Why is `e.target` the same as `e.currentTarget`?

Morph's event model has no bubbling: both are the dispatch target. For inputs they include `value`.

## How do I read an input's value?

```tsx
<input value={name} onChange={(e) => setName(e.target.value)} />
```

`e.value` and `e.target.value` both hold the current field value for `input`/`change`.

## Which mouse fields are available?

`clientX`/`clientY` (`x`/`y` aliases), `offsetX`/`offsetY`, `pageX`/`pageY`, `button`, `buttons`, and `detail` (click count). Right-click fires `contextmenu` without changing focus.

## Which keyboard fields are available?

`key` (printable key name), `code` (physical key), `repeat` (auto-repeat), and `ctrlKey`/`shiftKey`/`altKey`/`metaKey`.

## Do pointer handlers work too?

Yes. `onPointerDown`/`onPointerMove`/`onPointerUp` fire alongside the matching mouse handlers. The current engine is single-mouse: `pointerId` is `1`, `pointerType` is `"mouse"`, `isPrimary` is `true`.

## When does a click fire?

On release, when press and release hit the same node. Press-drag-release elsewhere is a drag, not a click.

## How do I handle wheel scrolling?

Use `onWheel` (or `onScroll`); both receive wheel scrolls with `deltaX`/`deltaY`.

## Do events bubble?

No. `target` and `currentTarget` are the same dispatch target, and there is no parent/sibling propagation. Attach handlers to the node that should handle the event.

## Why doesn't my event fire on a child inside a clickable parent?

Because there is no bubbling. Attach the handler to the node that should handle the event, or use pointer/mouse handlers on that node directly.

## Does `onChange` fire on every keystroke?

Yes, for inputs. Morph follows React's model: `onInput` and `onChange` both fire per edit and both carry the current value. There is no browser-style "change on blur" behavior.

```tsx
<input onInput={(e) => console.log("input", e.value)} />
<input onChange={(e) => console.log("change", e.value)} />
```

## Is `stopPropagation` / `preventDefault` available?

The documented event surface is read-only fields plus the handler itself: there is no bubbling to stop and no documented cancelable default action. Keep handlers on the node that should handle the event and return normally. Check the API reference for the exact supported surface before relying on browser event methods.

## What handler forms are supported?

Inline arrow/function expressions and function refs. A function ref that declares zero parameters is called as `f()`; any other ref is called as `f(e)`. Non-function values fail with [`mx-event-value`](../../errors/mx-event-value.md).
