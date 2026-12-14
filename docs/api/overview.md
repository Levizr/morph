# Morph API Reference

This section documents all core Morph APIs. Morph-owned APIs are imported from the `'morph'` package; JavaScript globals that Morph supports natively keep their browser names and stay global. API names follow [Name Follows Behavior](naming.md): a borrowed browser or framework name is used only when the contract is identical.

## Core APIs

| API | Purpose | Scope |
|-----|---------|-------|
| [`morphState`](morphState.md) | Local component instance state | Inside component function |
| [`morphShared`](morphShared.md) | Per-window shared module-scoped state | Module scope (top level) |
| [`morphEvent`](morphEvent.md) | App-global fire-and-forget event channels (cross-window bus) | Module scope (top level) |
| [`morphEffect`](morphEffect.md) | Side effects with cleanup | Inside component function |
| [`morphRef`](morphRef.md) | Imperative handle to a native element (scroll metrics/methods today) | Inside component function (top-level declaration) |
| [`morphStorage`](morphStorage.md) | Synchronous per-app persistent string storage | Anywhere (import from `'morph'`) |
| [`morphClipboard`](morphClipboard.md) | Synchronous OS clipboard text and HTML read/write | Anywhere (import from `'morph'`; needs a live window) |
| [`requestAnimationFrame` / `cancelAnimationFrame`](requestAnimationFrame.md) | One-shot callback scheduling on the next native frame | Anywhere (native globals) |
| [JS global helpers](javascriptGlobals.md) | `isNaN`, `isFinite`, URI/base64 helpers, `structuredClone`, `queueMicrotask`, `crypto.randomUUID`, `console.debug`/`assert` | Anywhere (native globals) |
| [`morphDialog`](morphDialog.md) | Synchronous native file and message dialogs | Event handlers / effects (import from `'morph'`; needs a live window) |
| [`Window` / `useWindow`](windows.md) | Runtime windows: open, control, navigate | Component body / event handlers (handles are WID ids) |

## Importing

These APIs are imported from the `'morph'` package:

```tsx
import { morphState, morphShared, morphEvent, morphEffect, morphRef } from 'morph'
import { morphStorage, morphClipboard, morphDialog } from 'morph'
import { Window, useWindow } from 'morph'
```

The platform APIs `morphStorage`, `morphClipboard`, and `morphDialog` follow the same rule: import them from `'morph'`; bare use reports `mx-no-morph-import`. `requestAnimationFrame` and `cancelAnimationFrame` are native globals, not imports: use them directly (for example `requestAnimationFrame(callback)`). The JavaScript global helpers (`isNaN`, `isFinite`, URI/base64 functions, `structuredClone`, `queueMicrotask`, `crypto.randomUUID`, and `console.debug`/`assert`) are native globals too; see [JavaScript Global Helpers](javascriptGlobals.md). `localStorage`, `navigator.clipboard`, and `alert`/`confirm`/`prompt` remain rejected because their event, origin, permission, Promise, and page-modal contracts differ; see [`morphStorage`](morphStorage.md), [`morphClipboard`](morphClipboard.md), and [`morphDialog`](morphDialog.md).

## Scope Rules (Enforced by Linter)

| API | Valid Location | Invalid Location | Lint Code |
|-----|----------------|------------------|-----------|
| `morphState` | Inside component function | Module scope, outside component | `mx-state-scope` |
| `morphShared` | Module scope (top level) | Inside component function | `mx-shared-scope` |
| `morphEvent` | Module scope (top level) | Inside component function | `mx-event-scope` |
| `morphEffect` | Inside component function | — (convention) | `mx-effect-cb`, `mx-effect-deps` |

## Identity Model

All three declarative APIs (`morphShared`, `morphEvent`) use a **module-path + binding-name** identity:

```
Identity = "absolute/module/path.ts::exportedBindingName"
```

- Importing the same binding from the same module → **same identity** (same signal/channel)
- Same binding name in a different module → **different identity**
- Importing two bindings with the same local name from different modules → **ambiguity error** (must rename on import)

This eliminates string keys entirely — the TypeScript module system provides the namespacing.


## FAQ

### Why do `morphState` and `morphEffect` start with `morph` instead of `useState` and `useEffect`?

Because the same name would promise the same behavior — and the behavior is not the same. This is one application of the general [Name Follows Behavior](naming.md) law: a borrowed name is a promise, and these APIs cannot keep React's promise. The `morph` prefix is a constant, unmissable reminder that these only *look* like React hooks. They differ in three ways that matter:

**1. Different performance model.** React hooks run on a VDOM reconciler: a `useState` setter schedules a re-render of the component subtree, which diffs a virtual tree to find what changed. Morph APIs compile to native signals and channels: a setter marks one signal dirty, and only its subscribers update — no tree walk, no diffing. Same call shape, completely different machine underneath. Calling it `useState` would invite VDOM-era performance instincts (memo everything, split components to isolate renders) that the signal model doesn't need.

**2. Different semantics in the details.** React's `useEffect` deps feed the reconciler's change detection *and* the closure captures values, giving you the stale-closure problem and the exhaustive-deps lint. Morph's deps build a change-signature guard over natively tracked signals, and body reads never subscribe — as [`faq/morphEffect.md`](faq/morphEffect.md) details. Named `useEffect`, users would import React mental models (stale closures, cleanup timing relative to paint commits) that simply don't apply, and debug phantoms.

**3. Honest migration.** When porting React code, `useState` → `morphState` renames force you to re-read every call instead of assuming identical behavior. Same-name APIs would be a trap: the code compiles, looks right, and behaves subtly differently in exactly the cases you stopped checking. The prefix makes "similar but not the same" impossible to miss.

### Then why do `useWindow` and `windowConfig` NOT use the `morph` prefix?

Because the prefix marks a borrowed name that had to change, not Morph ownership. `useWindow` manages native OS windows — no browser or framework has that API — so there is no promise to distinguish it from. Its plain name already says what it is: made for Morph, explicitly. The same goes for `windowConfig`.

A Morph-native API can be named anything that describes the concept. `morphShared` and `morphEvent` carry the prefix for family consistency with `morphState` and to avoid confusion with DOM events, which is a valid style choice — but it is not a requirement. Prefixing *everything* would dilute the signal. The prefix is spent only where confusion is possible: when a user could reasonably expect the external API's behavior and get Morph's instead.

The full law, the subset rule, and the register of borrowed names live in [API Naming: Name Follows Behavior](naming.md).


## FAQ - API specific

Per-API frequently asked questions live in [`faq/`](faq/):

- [`faq/morphState.md`](faq/morphState.md) — local state questions
- [`faq/morphShared.md`](faq/morphShared.md) — shared store questions
- [`faq/morphEvent.md`](faq/morphEvent.md) — event channel questions
- [`faq/morphEffect.md`](faq/morphEffect.md) — effect questions
- [`faq/choosing.md`](faq/choosing.md) — which API do I need?