# morphDialog FAQ

## Which platforms support `morphDialog`?

Linux, macOS, and Windows all have native backends:

| Platform | Backend |
|---|---|
| Linux | `zenity` on `PATH`, with `DISPLAY` or `WAYLAND_DISPLAY` |
| macOS | AppKit `NSOpenPanel`, `NSSavePanel`, and `NSAlert` |
| Windows | Win32 common file dialogs, `MessageBox`, and a native prompt dialog |

`isAvailable()` is `false` before the first app window installs the backend, in headless builds, and on Linux when `zenity` or a display is missing. The documented fallback still applies in those cases.

Check availability before showing UI when your app may run in one of those environments:

```tsx
import { morphDialog } from 'morph'

if (!morphDialog.isAvailable()) {
  return
}
```

## Why not use `alert` / `confirm` / `prompt`?

Browser modals are page-owned, have no title/filter/default-name options, and report cancellation as `null`. Morph's native dialogs are synchronous OS windows, take explicit options, and return `""`/`false` on cancellation or unavailability. The different name keeps the contract honest under [Name Follows Behavior](../naming.md).

## Are dialogs synchronous?

Yes. `showOpen`/`showSave`/`showMessage`/`showConfirm`/`showPrompt` block until the OS dialog closes. They require a live app window (they install with the first window).

## Why do dialogs return `""` in module scope?

Module initializers run before the backend is installed (before the first window exists), so they observe the fallback:

- `isAvailable()` → `false`
- paths/prompts → `""`
- messages/confirms → `false`

Call dialog APIs from event handlers or effects.

## How do I detect cancellation?

`showOpen`/`showSave`/`showPrompt` return `""` for cancellation. `showConfirm`/`showMessage` return `false` for No/Cancel or unavailable. `showPrompt` cannot distinguish "cancelled" from "submitted an empty string": both return `""`.

## Why is the dialog result a `string` or `boolean` instead of `null`?

Morph uses explicit, non-throwing return values: empty string and `false` are the documented failure/cancel values. If `null` mattered, the API would need a different contract.

## What options are allowed?

Only fixed keys per method:

- all: `title`
- `showOpen`: `filter`
- `showSave`: `defaultName`
- `showMessage`/`showConfirm`/`showPrompt`: `message`
- `showPrompt`: `defaultValue`

Unknown keys, computed keys, spreads, and non-object arguments fail `morph check`. Values coerce with JavaScript `String()`.

## Can dialog text inject shell commands?

No. The Linux backend launches `zenity` directly with `execvp` (argument vector), never through a shell. Titles, filters, paths, and defaults cannot inject shell syntax. The macOS and Windows backends call AppKit and Win32 directly, so no shell or command string is involved there either. This matches the documented security model.

## Do I need to import it?

Yes. Like `morphStorage` and `morphClipboard`, `morphDialog` is a runtime export from `'morph'`:

```tsx
import { morphDialog } from 'morph'
```

Using it without the import fails `morph check` with `mx-no-morph-import`.

## Can I show a dialog before the first window?

No, not reliably. The backend installs with the first app window; calls before that use the fallback. Prefer calling dialogs from event handlers or effects.

## What if `zenity` is not installed?

On Linux, `morphDialog.isAvailable()` returns `false` when the backend helper is missing. Calls then use the documented fallback (`""` for paths/prompts, `false` for message/confirm). Install or package `zenity` if dialogs are required. macOS and Windows need no external helper.

## Can I select multiple files at once?

No. `showOpen` returns one selected path (or `""`). Call it again for another file.

## What about file filters?

`showOpen` accepts a `"Name | pattern"` string, for example:

```tsx
morphDialog.showOpen({
  title: "Open image",
  filter: "Images | *.png *.jpg",
})
```

Separate multiple patterns with spaces. macOS and Windows also accept semicolons or commas. `*` and `*.*` mean all files. Linux forwards the filter text to `zenity` (space-separated patterns); macOS maps patterns to allowed file extensions; Windows converts them to a wildcard filter.

## Do dialogs require permissions?

Not in the browser-permission sense. They are native OS dialogs and inherit normal desktop behavior of the platform backend.

## What's next?

The remaining native-module work is menus, tray icons, notifications, and the async static-class dialog proposal. The blocking `morphDialog` surface stays compatible across Linux, macOS, and Windows.
