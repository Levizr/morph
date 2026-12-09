# Why Two Generated Headers? (`api.h` vs `state.h`)

**Part of:** [Questions & Answers](index.md) · [The Story of Morph](../story/index.md)

Every `morph build` generates C++ headers under `.morph/gen/include/morph/`. They split by ownership — here's why, and which one you touch.

## Which header do I include in my C++?

One: `morph/api.h`. That's the entire native contract. You never include `morph/state.h` directly, and you never read the generated `entry.cpp` or `src/app.cpp`.

```cpp
#include "morph/api.h"

void runAsync(int start) {
    app::app::setStatus("working..."); // entry state — always qualified
}
```

## Why does `state.h` exist at all? Why not put everything in `api.h`?

`state.h` is the older of the two — it descends from the original `_morph_state.h`. It owns **window state and its accessors**: the `extern __st_*` signal declarations plus the `morphState` wrappers (`count()` / `setCount(v)`). It stays separate for three reasons:

1. **A wrapper wraps a signal declared in the same header.** Moving `setCount` into `api.h` means moving (or duplicating) the `extern morph::Signal<int> __st_count;` declarations they reference. One header owns the signal *and* its accessor — no cross-header coupling. (`state.h` already includes `api.h`, so the dependency runs one way.)
2. **Flow coverage differs.** The generated application TU includes both. The build flow generates the static `api.h`; the dev flow generates a dev-flavored `api.h` bound to logic-TU definitions, so module-function declarations also live qualified in `state.h` to keep native code compiling everywhere. Root-state wrappers in `state.h` work in every flow with zero special-casing.
3. **Layering.** `state.h` = "window state and its accessors". `api.h` = "module bindings native code can discover" (shared stores, event channels, `MID_*` + indexed accessors, module function/var/class declarations). `routes.h` is the third canonical header — route id constants for `app::windows::open(...)`.

Summary:

| Header | Owns | You include it? |
|---|---|---|
| `morph/state.h` | `extern __st_*` signals + `morphState` wrappers | No (generated TU does) |
| `morph/api.h` | Shared/event/`mid`/module bindings | **Yes — the only one** |
| `morph/routes.h` | `app::routes::k*` route ids | Only when opening windows by route |

The flat names `morph_api.h`, `_morph_state.h`, and `morph_routes.h` still exist as forwarding shims for older projects.

In dev mode the same file is regenerated on every rebuild with dev bindings; see [C++ / JSX Interop](../guides/native-cpp.md#dev-mode-morph-dev).

## Why is entry state at `app::app` — double `app`?

The first `app` is the generated-code root namespace; the second is the entry module's own namespace (`App.mx` → `app`, same human-computable rule as every file: `CartStore.mx` → `app::cartstore`). So the entry's `count` is `app::app::count()`. Uniform rule, no special cases — the [`C++ / JSX Interop`](../guides/native-cpp.md) guide covers it.

## Why doesn't the entry component's own state support `mid`?

`mid` addresses tagged component **uses** (`<Counter mid="hero" />`), and the entry component is instantiated by the runtime — never by JSX. It has no use-site, so there is nothing to tag: its `morphState` is a singleton with plain wrappers (`app::app::count()` / `app::app::setCount(v)`), no `MID_*`, no indexed form. This is structural, not a missing feature — root state can never pass through instance expansion.

Related: a component *defined* in `App.mx` but *used* with `mid` gets its constants under its own component scope (`app::<comp>`, e.g. `app::foo` for `Foo`) — not bare `app::app`. Only a component literally named `App` would land directly in `app::app`.

## Can I call these wrappers from any thread?

Yes. `set...()` wrappers are mutex-protected; effects re-run on the main loop — no UI-thread hopping needed. See [C++ → JSX State](../guides/native-cpp.md#c--jsx-state-any-thread).
