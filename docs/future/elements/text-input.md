# Text Input — Caret, Focus, Selection, Keyboard

**Status:** shipped (core) · **Priority:** high

> **Note:** The core below is shipped, not a proposal — `InputNode` is a real text field, and `select` / `textarea` shipped on top of it. The `:focus` pseudo-class remains future.

> **Shipped → main docs.** `<input>`/`<textarea>` behavior (caret, selection, undo/redo, clipboard, attributes) is documented for users in [Elements Overview](../../elements/overview.md#input-attributes). Scroll handles are in [Scrolling with refs](../../elements/refs.md). This page keeps what remains.

Making `<input>` a real text field. Shipped: `InputNode` (`runtime/cpp/ui/input.h`) renders text via the FreeType pipeline with caret, selection, undo/redo, clipboard, and full keyboard editing — key events route to the focused node (`MorphNode::s_focusedNode`, `runtime/cpp/core/window.cpp`). `<textarea>` reuses the same node with soft-wrapped visual lines, an internal vertical scroller, and a trailing scrollbar; `<select>` is a `SelectNode` with a native option popup.

## Why it matters

The text controls are registered and implemented, so users can type into them. Keyboard events dispatch to the **focused** node (`s_focusedNode`), falling back to the node under the cursor when nothing has focus.

## Current state

| Piece | State |
|---|---|
| `InputNode` widget (styled box + scroll + scrollbar) | ✅ Shipped (`runtime/ui/input.h`) |
| `MorphNode::focused` / `s_focusedNode` focus lifecycle + `focus()`/`blur()` | ✅ Shipped (`runtime/cpp/core/node.h`, routed in `window.cpp`) |
| Keyboard routing to focused node + `onKeyEvent`/`onTextChar` consumption | ✅ Shipped (`window.cpp`) |
| Text rendering / caret (blink, measurement-positioned) / selection (click-drag, Shift+arrows, highlight) | ✅ Shipped (`drawTextAndCaret`, `measureTextWidth`) |
| Editing — typing, backspace/delete, arrows, Home/End, Ctrl+A/X/C/V, undo/redo, clipboard, `maxLength`/`password` | ✅ Shipped |
| `EventType::Focus` / `Blur` + `onFocus`/`onBlur` | ✅ Dispatched through `requestFocus()` (`event.h`, `node.h`) |
| `:focus` CSS pseudo-class | ❌ Not built |
| `select` element + option popup | ✅ Shipped (`SelectNode`, `runtime/cpp/ui/select.h`) |
| `textarea` element + wrapping/scroll/scrollbar | ✅ Shipped (`InputNode::multiline`, `morphRef()` scroll surface) |

## Planned behavior (remaining)

1. ~~**Focus model** — clicking an input sets `focused`; a `focus()`/`blur()` API; `Focus`/`Blur` events dispatched through the existing event system; keyboard events route to the focused node instead of the hovered one~~ ✅ Shipped
2. ~~**Text rendering** — reuse the FreeType text pipeline (`morph_text.h`) for the input value~~ ✅ Shipped
3. ~~**Caret** — blinking cursor at the insertion point, positioned via the same text-measurement used for layout~~ ✅ Shipped
4. ~~**Selection** — click-drag + Shift+arrow selection with a highlight rect~~ ✅ Shipped
5. ~~**Editing** — typing (ASCII + modifiers), backspace/delete, arrows, Home/End, Enter (form semantics), Ctrl+A/X/C/V~~ ✅ Shipped (undo/redo + clipboard included)
6. ~~**`select` / `textarea`** — once the focus + text plumbing exists, these become small variations (single-line vs multi-line wrap)~~ ✅ Shipped

## Open questions

- **Keymap** — standard Linux/Windows editing shortcuts only, or configurable?
- **Composition / IME** — CJK input needs an IME hook; out of scope initially?
- **Focus ring** — CSS `:focus` pseudo-class is a natural pairing (currently unsupported)
- **Clipboard** — native Ctrl+C/V across X11, Wayland, macOS, and Windows (shipped via `clipboard_native_*`); rich HTML clipboard primitives shipped through `morphClipboard`

## Beyond plain input: rich text (future, full support later)

Plain fields cover forms; docs, notes, and chat need *rich* text — bold/italic, links, lists, inline images, and ideally markdown in/out. Full support means a `<richtext>` element with a document model (block + inline spans, not a string with aspirations), selection across blocks, IME-safe composition, and copy/paste that preserves structure (the HTML clipboard primitives through `morphClipboard` are already shipped; a rich editor still needs a document model). Explicitly *not* v1: collaborative editing — that's a server with opinions, and this is a text box. It builds on the shipped caret/selection/clipboard plumbing above; the new work is the document model and the clipboard fidelity.

## Build steps (remaining)

1. ~~Focus model: `focused` lifecycle, Focus/Blur events, key routing to focused node~~ ✅ (except event dispatch)
2. ~~Text + caret rendering in `InputNode`~~ ✅
3. ~~Selection + editing shortcuts~~ ✅
4. `:focus` CSS pseudo-class (Focus/Blur event dispatch is already shipped)
5. ~~`textarea` (multi-line) + `select` (dropdown)~~ ✅
6. `<richtext>` document model + structured clipboard (full support, later)
