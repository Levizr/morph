# morphClipboard

Synchronous, native access to the operating system clipboard, including rich text (HTML). Import `morphClipboard` from the `'morph'` runtime package; it works in module initializers, component bodies, and event handlers.

```tsx
import { morphClipboard } from 'morph'

morphClipboard.writeText("hello")
const text = morphClipboard.readText()   // string

morphClipboard.writeHtml("<p>Hello <b>world</b></p>")
const html = morphClipboard.readHtml()    // string ("" when unavailable)
const rich = morphClipboard.hasHtml()     // boolean
```

## Why not `navigator.clipboard`?

`navigator.clipboard` is permission-gated, Promise-based, and limited to secure browser contexts. Its contract includes asynchronous `writeText`/`readText`, rejection on denial or missing permission, arbitrary MIME types through `ClipboardItem`, and `clipboardchange` events. Morph's clipboard is directly backed by the OS: it is synchronous, permission-free, and offers HTML plus plain text rather than arbitrary MIME types. A same-name API would promise an async failure model Morph does not have, so the name changes under [Name Follows Behavior](naming.md).

| | `navigator.clipboard` | `morphClipboard` |
|---|---|---|
| Access | Async Promise methods | Synchronous methods |
| Permissions | Prompt / rejection | None |
| Text read | `Promise<string>` | `string` (empty when unavailable) |
| Text write | `Promise<void>` | `boolean` |
| Rich content | Arbitrary `ClipboardItem` MIME types | HTML (with a derived plain-text companion) |
| Change events | `clipboardchange` | None |
| Context | Secure browser origin | Native desktop app |

## Signature

`morphClipboard` is a namespace, not a value, and it must be imported from `'morph'`. Only these direct calls lower:

```ts
morphClipboard.readText(): string
morphClipboard.writeText(value): boolean
morphClipboard.readHtml(): string
morphClipboard.writeHtml(value): boolean
morphClipboard.hasHtml(): boolean
```

| Method | Parameters | Returns | Behavior |
|---|---|---|---|
| `readText` | — | `string` | Current clipboard text, or `""` when unavailable. If the clipboard only advertises HTML, the plain-text companion is derived from it |
| `writeText` | `value` | `boolean` | Writes plain text only (clearing any HTML), `true` when the OS accepted the write |
| `readHtml` | — | `string` | Current clipboard HTML, or `""` when the clipboard has no HTML payload |
| `writeHtml` | `value` | `boolean` | Writes HTML plus a generated plain-text companion, `true` when the OS accepted the write |
| `hasHtml` | — | `boolean` | `true` when the clipboard advertises an HTML payload |

`writeText` and `writeHtml` convert their argument with Morph's runtime conversion, which matches JavaScript `String()`: strings pass through, numbers and booleans format as JS does, `null` becomes `"null"`, `undefined` becomes `"undefined"`, arrays become `"[object Array]"`, and objects `"[object Object]"`. `writeText(42)` writes `"42"`.

The read results are ordinary `string`s, so string members chain directly:

```tsx
const upper = morphClipboard.readText().toUpperCase()
const length = morphClipboard.readHtml().length
```

## Rich text

`writeHtml` writes the HTML payload and a plain-text companion in one clipboard entry:

- Linux advertises `text/html` (X11) or `text/html` with `text/plain;charset=utf-8` (Wayland).
- macOS writes `public.html` and `public.utf8-plain-text`.
- Windows writes the registered `HTML Format` (`CF_HTML`) and `CF_UNICODETEXT`.

The companion is generated conservatively: tags are stripped, common entities are decoded, block elements become line breaks, and whitespace is normalized. That means a plain-text editor or `<input>` receives readable text rather than markup. `readText()` uses the same conversion when the clipboard offers HTML but no text target.

`readHtml()` returns the platform's HTML payload as a string. On X11 and Wayland that is the raw `text/html` target; on Windows the `CF_HTML` fragment is extracted from its byte-offset envelope; on macOS the value of `public.html` is returned. Producers differ in whether they put a fragment or a full document on the clipboard, so treat the result as an opaque HTML payload.

Morph does not render or sanitize this HTML. Treat clipboard HTML as untrusted input: sanitize it before inserting it into any HTML sink, and never feed it to code or a shell. Rich text here is HTML only — images, files, and arbitrary `ClipboardItem` MIME types are not supported.

## Availability and failure

Clipboard access requires a live native window. Module initializers run before the first window is created, so at module scope:

- `readText()` and `readHtml()` return `""`
- `writeText(...)`, `writeHtml(...)`, and `hasHtml()` return `false`

The same degradation applies when a headless test installs no backend. The API never throws and never blocks waiting for permission; check the boolean when a failed copy matters:

```tsx
const copied = morphClipboard.writeHtml("<p>Copied</p>")
status = copied ? "Copied" : "Clipboard unavailable"
```

`readText()` returning `""` means either an empty clipboard or an unavailable one — the two are deliberately indistinguishable because the native OS clipboard does not expose a reliable error channel. `readHtml()` returning `""` likewise means "no HTML" rather than a specific failure.

On Wayland, writing a selection requires a recent input serial. Calling `writeText`/`writeHtml` from an event handler after the window has focus works; background timers that run while the window is unfocused can report `false` because the compositor refuses selection ownership without a valid serial. Reads follow the compositor's focus rule too: the current selection offer arrives with keyboard focus, so a read before the window has been focused can return `""`/`false` even when another app owns the clipboard.

## Examples

```tsx
import { morphState, morphClipboard } from 'morph'

export const windowConfig = { title: "Clipboard", width: 640, height: 480 }

export default function ClipboardDemo() {
  const [draft, setDraft] = morphState("")
  const [status, setStatus] = morphState("idle")

  const copy = () => {
    const ok = morphClipboard.writeHtml("<p>" + draft + "</p>")
    setStatus(ok ? "copied" : "unavailable")
  }

  const paste = () => {
    // The plain-text companion is safe to put in an <input>; readHtml()
    // would return the source markup instead.
    const text = morphClipboard.readText()
    const rich = morphClipboard.hasHtml()
    setDraft(text)
    setStatus(text === "" ? "empty" : rich ? "pasted (rich)" : "pasted")
  }

  return (
    <body>
      <input value={draft} onInput={(e) => setDraft(e.target.value)} />
      <text>{status}</text>
      <button onClick={copy}>Copy</button>
      <button onClick={paste}>Paste</button>
    </body>
  )
}
```

```tsx
// Prefer structured HTML, fall back to plain text.
const html = morphClipboard.readHtml()
const text = html !== "" ? html : morphClipboard.readText()
```

## Rejected forms

`morph check` rejects anything outside the method-only surface, so unsupported code never compiles to a different meaning:

| Form | Error |
|---|---|
| `morphClipboard.readTextX()` | `mx-js-member` |
| `morphClipboard.readHtml` (property) | `mx-js-member` |
| `morphClipboard["readHtml"]()` | `mx-js-member` |
| `const clip = morphClipboard` | `mx-js-member` |
| `morphClipboard.writeHtml()` (wrong arity) | `mx-js-syntax` |
| `morphClipboard.writeHtml(...parts)` (spread) | `mx-js-syntax` |
| `morphClipboard` without its import | `mx-no-morph-import` |

`navigator.clipboard` remains a browser API and is rejected with `mx-js-global`.

## See also

- [API Naming: Name Follows Behavior](naming.md)
- [mx-js-global](../errors/mx-js-global.md)
- [mx-js-member](../errors/mx-js-member.md)
- [mx-js-syntax](../errors/mx-js-syntax.md)
- [`morphStorage`](morphStorage.md)
- [TypeScript App-Logic Coverage](../future/javascript/coverage.md)
