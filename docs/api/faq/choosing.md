# Which API do I need?

A decision guide for the core state APIs. Full references: [`morphState`](../morphState.md), [`morphShared`](../morphShared.md), [`morphEvent`](../morphEvent.md), [`morphEffect`](../morphEffect.md), [`morphStorage`](../morphStorage.md).

## Start here

| Question | Answer |
|---|---|
| Does exactly one component instance need it? | `morphState` |
| Do distant components in the **same window** need the same value? | `morphShared` |
| Do distant components need to know something *happened* (including other windows)? | `morphEvent` |
| Must the value survive an app restart? | `morphStorage` |
| Do I need to touch something outside Morph (DOM, timers, network)? | `morphEffect` |
| Do two **windows** need the same value? | `morphShared` + `morphEvent` together (store holds it, event syncs it) |

## Common scenarios

**Form input, toggle, counter, local UI** → `morphState`. One instance, one owner, dies with the component.

**Theme, auth user, cart total, modal open-flag** → `morphShared` in a store module. Many readers, many writers, one value.

**"Show a toast", "refresh the list", "user logged out"** → `morphEvent`. Transient, no value to keep, subscribers react and move on. If any subscriber also needs the *data* (not just the nudge), pair the event with a `morphShared` write.

**Saved theme, draft text, last-seen tab** → `morphStorage`. Synchronous string reads/writes that survive restarts; keep the reactive copy in `morphState`/`morphShared` and write through to storage when it changes.

**Document title, timers, manual subscriptions** → `morphEffect`, reading whichever state it depends on.

## Combinations that work well

- **Event + shared**: emitter writes the store *and* emits; listeners react immediately, late components read the store. Covers both "when" and "what".
- **Shared + effect**: component reads a global store inside an effect to sync an external system whenever the store changes.
- **State + effect**: local state drives a timer or fetch scoped to one component instance.

## What the linter will tell you

| You wrote… | Error | Meaning |
|---|---|---|
| `morphState` at module scope | `mx-state-scope` | Local state needs a component instance — move it inside |
| `morphShared` / `morphEvent` inside a component, or `.on()` nested in a callback | `mx-shared-scope` / `mx-event-scope` | Channels live at module scope; subscriptions at component top level |
| Same name imported from two modules | ambiguous import | Two different identities claim one local name — rename on import |
