# morphClipboard FAQ

## Why not `navigator.clipboard`?

`navigator.clipboard` is permission-gated, Promise-based, and tied to secure browser contexts. It also supports arbitrary MIME types and change events. Morph's clipboard is backed directly by the OS: synchronous, permission-free, and focused on text plus HTML. Using the same name would promise an async failure model Morph does not have, so the name changes under [Name Follows Behavior](../naming.md).

## Is it synchronous?

Yes.

```tsx
import { morphClipboard } from 'morph'

const text = morphClipboard.readText()
const ok = morphClipboard.writeText("hello")
const html = morphClipboard.readHtml()
```

`writeText` and `writeHtml` return a `boolean`, not a `Promise`.

## How do I copy and paste text?

```tsx
const copied = morphClipboard.writeText(shareLink)
const pasted = morphClipboard.readText()
```

`writeText` returns `true` when the OS accepted the write and `false` when the clipboard backend is unavailable. `readText()` returns `""` when the clipboard is empty or unavailable.

## How do I copy and paste rich text?

```tsx
const copied = morphClipboard.writeHtml("<p>Hello <b>world</b></p>")
const html = morphClipboard.readHtml()
const hasRichText = morphClipboard.hasHtml()
```

`writeHtml` writes the HTML and a generated plain-text companion, so plain-text fields paste readable text while rich editors paste the markup. `readHtml()` returns `""` when the clipboard has no HTML payload; `hasHtml()` answers the same question without fetching the payload.

## Why does `readText()` return `""` in module scope?

Clipboard access requires a live native window; module initializers run before the first window is created. The same fallback applies in headless tests with no backend. Call clipboard APIs from event handlers or effects instead.

## Why does a write return `false` on Wayland?

Wayland requires a recent input serial before a client may take selection ownership. A click or key handler has one; a background timer running while the window is unfocused may not. In that case `writeText`/`writeHtml` report `false` instead of silently racing the compositor. Reads have a related limit: Wayland delivers the current selection offer with keyboard focus, so reading before the window has been focused can return `""`/`false`. After the first focus the offer stays valid until another app replaces the selection.

## Can I tell an empty clipboard from an unavailable one?

No. Native clipboard APIs do not expose a reliable error channel here, so both cases return `""`. If the difference matters, disable paste/copy UI using your own availability check or require non-empty input.

## Does it support images or files?

No. `morphClipboard` supports plain text and HTML. There is no `ClipboardItem`, no arbitrary MIME types, and no `clipboardchange` event. Copying images, file lists, and application-specific formats is not exposed.

## Is the HTML sanitized?

No. `writeHtml` stores the string you give it and `readHtml` returns another app's payload unchanged. Treat clipboard HTML as untrusted: sanitize it before inserting it into any HTML sink, and never use it as code or a shell command.

## Does it work without permission?

Yes. It is a native desktop app API, not a browser permission prompt. The OS clipboard is accessed directly through the native window backend.

## Can it run in headless tests?

There may be no clipboard backend in a headless test, so `readText()`/`readHtml()` return `""` and `writeText(...)`/`writeHtml(...)`/`hasHtml()` return `false`. It never throws.

## Is it safe to log clipboard contents?

Treat clipboard text and HTML as untrusted input. They may contain anything the user copied. Validate/normalize them before using them as code, a file path, a URL, or HTML.

## Cross-platform status?

- Linux: native X11 selection ownership on a dedicated connection/thread, and a `wl_data_source` on Wayland.
- macOS: `NSPasteboard` with `public.html` and `public.utf8-plain-text`.
- Windows: `CF_HTML` and `CF_UNICODETEXT`.

If the OS/backend cannot provide clipboard access, the fallback is `""`/`false` rather than an error.
