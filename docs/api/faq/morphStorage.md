# morphStorage FAQ

## Why `morphStorage` instead of `localStorage`?

`localStorage` is a browser API with a browser-specific contract: property/bracket access (`localStorage.theme`), origin-scoped storage, `storage` events across windows, and quota exceptions. Morph is a native runtime and cannot honestly provide that same contract, so the browser name is rejected with `mx-js-global`.

`morphStorage` is Morph's native equivalent: synchronous, per-app, file-backed string storage with an explicit method-only API. See [Name Follows Behavior](../naming.md).

## Is `morphStorage` async?

No. It is synchronous, like `localStorage` reads/writes in browsers.

```tsx
import { morphStorage } from 'morph'

morphStorage.setItem("theme", "dark")
const theme = morphStorage.getItem("theme")
```

## Where is data stored?

One file per app, loaded lazily on first use:

| Platform | Path |
|---|---|
| `MORPH_STORAGE_DIR` set | `$MORPH_STORAGE_DIR/<app>/storage.dat` |
| Linux | `$XDG_DATA_HOME/morph/<app>/storage.dat` or `~/.local/share/morph/<app>/storage.dat` |
| macOS | `~/Library/Application Support/morph/<app>/storage.dat` |
| Windows | `%APPDATA%\morph\<app>\storage.dat` |

`<app>` comes from the cleaned `name` in `morph.config.json`.

## Can I store objects, arrays, or numbers?

Values are stored as strings. `morphStorage` converts keys/values with JavaScript `String()` semantics (`42` becomes `"42"`, `null` becomes `"null"`). For objects/arrays, serialize explicitly:

```tsx
morphStorage.setItem("user", JSON.stringify({ id: 1, name: "Ada" }))
const raw = morphStorage.getItem("user")
const user = raw ? JSON.parse(raw) : null
```

## Why does `setItem()` return `boolean` instead of throwing?

Browsers throw quota errors for `localStorage`. Morph uses an explicit result instead: `setItem()` returns `true` on success and `false` when the write would exceed the cap or the file cannot be written. On failure, the previous value stays intact.

```tsx
const ok = morphStorage.setItem("draft", text)
if (!ok) {
  console.log("could not save")
}
```

## What is the size limit?

The store is capped at **1 MiB** of key + value bytes across all entries. This keeps the API small and predictable for app settings/small state.

## Does it persist across app restarts?

Yes. Data is written to disk after every mutation (atomic write), so it survives restarts. For in-memory-only state, use [`morphState`](../morphState.md) or [`morphShared`](../morphShared.md).

## Is it shared across windows?

Windows in the same Morph app process share the same runtime storage store and the same app storage file. It is not a browser cross-tab `storage` event system; there is no storage change event. If one window writes and another needs to react immediately, use [`morphEvent`](../morphEvent.md) to notify it.

## Is `morphStorage` encrypted? Can I store secrets?

No. The on-disk format is private but not encrypted, and file permissions follow normal OS defaults. Do not store secrets/plaintext credentials unless you add your own encryption and threat model.

## What happens if the storage file is missing or corrupt?

A missing file is treated as an empty store. A corrupt or unreadable file is also treated as empty instead of crashing the app; the next successful write replaces it.

## Can I use it in module scope?

Yes. Import it from `'morph'` and use it in module initializers, component bodies, and event handlers. Reads are lazy on first use.

## Why is there no property syntax or `length` property?

To keep the contract explicit and checkable. `morphStorage.length` (property), bracket access, and aliases are rejected by `morph check` (`mx-js-member`/`mx-js-syntax`). Use:

```tsx
morphStorage.length()
morphStorage.getItem("theme")
morphStorage.key(0)
```

## What if two app instances run at once?

Each process loads the file lazily and writes atomically, but there is no cross-process lock. Concurrent instances can overwrite each other (the last successful write wins). Avoid running multiple instances that write the same keys at the same time.

## How is this different from `morphShared`?

| Need | Use |
|---|---|
| Reactive value during this run | `morphShared` / `morphState` |
| Persist string value across restarts | `morphStorage` |
| Both | Keep reactive state and write through to `morphStorage` |

```tsx
const [theme, setTheme] = morphState(morphStorage.getItem("theme") ?? "light")
const save = () => { morphStorage.setItem("theme", theme) }
```
