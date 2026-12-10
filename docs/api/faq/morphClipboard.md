# morphClipboard FAQ

## Why not `navigator.clipboard`?

`navigator.clipboard` is permission-gated, Promise-based, and tied to secure browser contexts. It also supports MIME types and change events. Morph's clipboard is backed by the OS through GLFW: synchronous, text-only, and without a permission prompt. Using the same name would promise an async failure model Morph does not have, so the name changes under [Name Follows Behavior](../naming.md).

## Is it synchronous?

Yes.

```tsx
import { morphClipboard } from 'morph'

const text = morphClipboard.readText()
const ok = morphClipboard.writeText("hello")
```

`writeText` returns a `boolean`, not a `Promise`.

## How do I paste text into an input?

```tsx
const paste = () => {
  const text = morphClipboard.readText()
  setDraft(text)
}
```

`readText()` returns `""` when the clipboard is empty or unavailable.

## How do I copy text?

```tsx
const copied = morphClipboard.writeText(shareLink)
```

It returns `true` when the OS accepted the write and `false` when the clipboard backend is unavailable.

## Why does `readText()` return `""` in module scope?

Clipboard access requires a live native window; module initializers run before the first window is created. The same fallback applies in headless tests with no backend. Call clipboard APIs from event handlers or effects instead.

## Can I tell an empty clipboard from an unavailable one?

No. Native clipboard APIs do not expose a reliable error channel here, so both cases return `""`. If the difference matters, disable paste/copy UI using your own availability check or require non-empty input.

## Does it support rich content / images?

No. `morphClipboard` is plain text only. There is no `ClipboardItem`, no MIME types, and no `clipboardchange` event.

## Does it work without permission?

Yes. It is a native desktop app API, not a browser permission prompt. The OS clipboard is accessed directly through the window backend.

## Can it run in headless tests?

There may be no clipboard backend in a headless test, so `readText()` returns `""` and `writeText(...)` returns `false`. It never throws.

## Is it safe to log clipboard contents?

Treat clipboard text as untrusted input. It may contain anything the user copied. Validate/normalize it before using it as code, file path, URL, or HTML-like content.

## Cross-platform status?

Clipboard access is backed by the native window stack (GLFW), so the supported surface is the platform window backend. If the OS/backend cannot provide clipboard access, the fallback is `""`/`false` rather than an error.
