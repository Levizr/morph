# OS Accessibility — Screen Reader & Keyboard Navigation

**Status:** future · **Priority:** medium · **Implementation:** planned (AccessKit-first)

> **Note:** This is the implementation plan, not shipped behavior. Nothing on this
> page is available in a built app yet. The syntax and config shown here are
> proposals until the build steps at the bottom land.

Native screen readers (NVDA, Windows Narrator, macOS VoiceOver, Linux Orca) do not
read pixels — they read an **accessibility tree** exposed by the OS. Windows uses
UI Automation (UIA), macOS uses NSAccessibility, and Linux uses AT-SPI over D-Bus.

Morph draws everything itself through OpenGL. There are no native widgets, so the
OS sees a blank canvas. The work is to build a parallel accessibility tree from
Morph's layout tree and publish it through a backend.

## Why it matters

- **Commercial requirement** — accessibility is legally mandated in many markets
  (ADA, Section 508, EU Accessibility Act) and required by public-sector buyers
- **Bigger audience** — screen reader users, voice control users, and
  keyboard-only users are real users of real apps
- **Better navigation for everyone** — focus management, Tab order, and keyboard
  shortcuts improve the app for power users too
- Morph's JSX is already HTML-like, so tag semantics and `aria-*` attributes are a
  natural source for roles and names

## Current state

| Piece | State |
|---|---|
| Semantic, HTML-like JSX (the source of roles/names) | ✅ Shipped |
| `aria-*` attributes pass `morph check` | ✅ Shipped — currently accepted but ignored by codegen |
| `role` prop on native elements | ✅ Accepted syntactically — no accessible-tree behavior yet |
| Keyboard routing to the focused `<input>` | ✅ Shipped (see [Text Input](../elements/text-input.md)) |
| General Tab/Shift+Tab order and visible focus ring | ❌ Not built |
| `win.announce()` / `win.focus()` | ❌ Not built; `win.focus()` is currently rejected |
| Morph accessibility tree in the IR | ❌ Not built |
| OS accessibility bridge (UIA / NSAccessibility / AT-SPI) | ❌ Not built |

## Decisions

| Decision | Choice | Why |
|---|---|---|
| Overall shape | Morph owns the tree; a backend publishes it | Keeps semantics independent of any library |
| First backend | AccessKit | Custom-renderer focused, cross-platform adapters, C bindings, permissive license |
| Second backend | Morph-native C++ bridge | Preserves the path to removing the dependency later |
| Default when enabled | `accesskit` today; `morph` only after parity | Do not ship an unproven replacement as default |
| Opt-in | Compile-time, off by default | Disabled builds contain no accessibility code at all |
| Linking | Configurable `static` / `shared` | Lean self-contained binaries and developer choice |
| First supported semantics | Roles, labels, bounds, focus, click/focus actions | Smallest useful, honest tree |
| Deferred semantics | Text selection, rich text, live regions, custom roles | Add only when each can be implemented correctly |

## User-facing surface

### JSX attributes

The source syntax stays HTML/ARIA-like:

```tsx
<button role="button" aria-label="Close" onClick={close}>×</button>

<div role="navigation" aria-label="Main">
  <a href="/settings">Settings</a>
</div>

<input type="text" placeholder="Search" aria-label="Search documents" />

<div aria-live="polite">{toastMessage}</div>
<div aria-hidden={true}>decorative divider</div>
```

Rules for the first implementation:

- `role` and `aria-*` are accepted today but **ignored**; this work gives them a
  real lowering target.
- `aria-label` wins over generated text for the accessible name.
- `aria-hidden={true}` removes the subtree from the accessibility tree.
- Explicit `tabIndex` is deferred; v1 uses document order for Tab navigation.
- `win.announce()` and `win.focus()` stay proposals until live regions and window
  focus control land.

### Build config

Top-level block in `morph.config.json` (**Phase 0 config shape — landed**,
matching the [Agent Inspection](../tooling/agent-inspection.md#accessibility-engines-config-selected)
design; this page previously sketched `enabled`/`backend`/`link`, which the
implemented `engine` selector replaced):

```json
{
  "accessibility": {
    "engine": "accesskit"
  }
}
```

| `engine` | Meaning |
|---|---|
| unset / `"none"` (default) | No accessibility engine compiled in — zero cost |
| `"accesskit"` | AccessKit bridge (defines `MORPH_FEATURE_ACCESSIBILITY` + `MORPH_FEATURE_ACCESSKIT`) |
| `"morph"` | **Reserved:** Morph's own engine (`morph-accessibility`). Accepted today; resolves to no engine with a build warning until it lands |

Validation today:

- unset/`"none"` → no compile definitions, no includes, no backend source, no
  linker flags. The accessibility feature is absent from the binary.
- `"morph"` before that backend is complete → build warning + no engine (the
  name is reserved so apps can adopt it by changing one string later).
- unknown names → build warning + ignored.
- Missing AccessKit headers or libraries → clear `morph doctor`-style error
  before compilation (lands with the Phase 2 backend).
- A future `link: "static" | "shared"` knob remains possible once the backend
  exists; `link: "shared"` with `morph build --release --static` would then be
  a hard error unless shared-library bundling is added.

## Architecture

```text
.mx / .tsx source
    ↓
Morph A11yTree                  backend-neutral semantics owned by Morph
    ↓
IA11yBackend                    one narrow interface
    ├── AccessKitBackend        translates Morph tree → AccessKit nodes
    └── MorphNativeBackend      translates Morph tree → UIA/NSA/AT-SPI
```

The split is the whole point. AccessKit can be removed later without touching
JSX parsing, the IR builder, focus logic, or generated app code.

### 1. Morph A11yTree

A backend-neutral tree lives in the IR and runtime:

- stable node id
- role (`button`, `text_input`, `heading`, `image`, `navigation`, …)
- name and description
- value and value text
- states (focused, disabled, checked, expanded, hidden, modal)
- bounds in window coordinates
- parent/children relationships
- supported actions (`click`, `focus`, `set_value`)
- live-region policy when implemented

Tags and attributes map into this tree once:

```text
<button aria-label="Close">  → role=button, name="Close", action=click
<input value={query}>        → role=text_input, value=query, action=set_value
aria-hidden={true}           → node omitted from the tree
aria-live="polite"           → live=polite (deferred until implemented)
```

No AccessKit enum or struct appears in this layer.

### 2. Runtime backend interface

C++ shape, compiled only when `MORPH_FEATURE_ACCESSIBILITY` is defined:

```cpp
#pragma once

#include <cstdint>
#include <memory>

namespace morph::a11y {

class IAccessibilityBackend
{
public:
    virtual ~IAccessibilityBackend() = default;

    virtual bool initialize(void* native_window, bool window_focused) = 0;
    virtual void update_tree(const A11yTreeUpdate& update) = 0;
    virtual void set_focus(A11yNodeId node) = 0;
    virtual void shutdown() = 0;
};

std::unique_ptr<IAccessibilityBackend> create_backend();

} // namespace morph::a11y
```

`create_backend()` is selected at compile time:

```cpp
std::unique_ptr<IAccessibilityBackend> create_backend()
{
#ifdef MORPH_FEATURE_ACCESSIBILITY
#ifdef MORPH_A11Y_BACKEND_ACCESSKIT
    return std::make_unique<AccessKitBackend>();
#else
    return std::make_unique<MorphNativeBackend>();
#endif
#else
    return nullptr; // call sites are compiled out
#endif
}
```

Only `accesskit_backend.cpp` includes `accesskit.h`. No generated UI code,
public runtime header, or IR struct mentions AccessKit types.

### 3. AccessKit backend

AccessKit is used as the first OS bridge:

| OS | AccessKit adapter |
|---|---|
| Windows | UI Automation |
| macOS | NSAccessibility |
| Linux | AT-SPI over D-Bus |

The backend:

1. translates `A11yNode` → `accesskit_node`
2. assigns stable `accesskit_node_id`s from Morph node ids
3. pushes full tree on activation and incremental updates afterwards
4. handles `accesskit_action_request` by routing through the Morph tree
5. updates window focus state when the native window gains/loses focus

AccessKit adapters can stay inactive until assistive technology asks for the
tree. The backend uses that activation hook to avoid building trees when nobody
is reading them.

### 4. Morph-native backend

The second backend keeps the same `IAccessibilityBackend` contract but publishes
directly to UIA/NSAccessibility/AT-SPI. It exists so Morph can eventually drop
the AccessKit dependency.

It is deliberately second:

- AccessKit gives a reference implementation and a parity target
- direct OS bridges are much more code and need real screen-reader testing
- AT-SPI callbacks arrive off the UI thread and must be marshalled safely
- macOS may need NSWindow focus forwarding; Windows needs `WM_GETOBJECT`

Once the Morph-native backend passes the same fixture suite, it becomes the
default and `"accesskit"` remains available as a fallback/debug backend.

## Focus and keyboard model

This part is backend-independent and belongs to Morph:

- Tab/Shift+Tab follow document order in v1; explicit `tabIndex` later
- Enter/Space activate the focused control
- Escape closes modal dialogs when dialog semantics land
- focus trap for modals is deferred
- visible focus ring depends on `:focus` CSS state landing in parallel
- key events continue to route through `MorphNode::s_focusedNode`

The accessibility backend reports focus and receives focus actions; it does not
own the keyboard model.

## Build and link behavior

| Config | Result |
|---|---|
| `engine` unset / `"none"` | No `-DMORPH_FEATURE_ACCESSIBILITY`, no backend files, no link flags |
| `engine: "accesskit"` (static, once Phase 2 lands) | `libaccesskit.a` / `accesskit.lib` linked into the binary |
| `engine: "accesskit"` (shared, future `link` knob) | `libaccesskit.so` / `.dylib` / `.dll` linked externally |
| `engine: "morph"` | No AccessKit headers or libraries at all (reserved; compiles nothing today) |

Static is the default because Morph's deployment story favors self-contained
binaries. Shared is for developers who want a smaller executable and are willing
to ship the library beside it.

## Implementation phases

### Phase 0 — Config and compile-time boundary

**Status: landed** (with the Agent Inspection P0 foundations) —
`AccessibilityConfig` + `AccessibilityEngine` in `crates/morph-config`
(`accessibility.engine`: unset/`none`, `accesskit`, reserved `morph`),
build wiring in `morph build` (warnings for unknown/reserved names), and
compile-time definitions in `FeatureSet` (`MORPH_FEATURE_ACCESSIBILITY`,
`MORPH_FEATURE_ACCESSKIT`, `MORPH_FEATURE_ACCESSIBILITY_MORPH`). The
backend TU itself is Phase 2.

Add `AccessibilityConfig` to `crates/morph-config`, validation, and compile-time
definitions in `morph-build`.

Acceptance:

- disabled build contains no accessibility symbols or includes
- invalid backend/link combinations fail before compilation
- config unit tests cover defaults and rejection cases

### Phase 1 — Morph A11yTree in IR/codegen

Emit backend-neutral accessibility metadata only when enabled.

Acceptance:

- `<button aria-label="Close">` produces role + name in the IR
- `aria-hidden={true}` removes a subtree
- disabled build emits no a11y IR and no bridge calls
- generated C++ never mentions `accesskit_*`

### Phase 2 — AccessKit backend

Add `runtime/cpp/a11y/` with the backend interface and `AccessKitBackend`.

Acceptance:

- static enabled build compiles on Linux, Windows, macOS
- screen reader reads button labels and input values
- click/focus actions from assistive technology reach Morph handlers
- lazy activation verified: no tree updates when accessibility is inactive

### Phase 3 — Focus and keyboard semantics

Acceptance:

- Tab/Shift+Tab traverse focusable nodes in document order
- Enter/Space activate focused controls
- focus state appears in the accessibility tree
- focus ring works when `:focus` CSS lands

### Phase 4 — Morph-native backend

Implement the same interface with direct OS bridges.

Acceptance:

- Windows UIA MVP first
- macOS NSAccessibility and Linux AT-SPI next
- parity fixtures produce the same tree/actions as AccessKit backend
- AT-SPI callbacks are marshalled onto the Morph event loop

### Phase 5 — Default switch and validation app

Flip the default to `"morph"` only after parity.

Validation app:

- headings
- labelled button
- text input
- dialog
- toast/live region once implemented

Verified against NVDA/Narrator, VoiceOver, and Orca.

## Testing strategy

- **Config tests** — defaults, engine aliases/unknown names (landed in Phase 0); invalid link and `shared + --static` once the `link` knob exists
- **Codegen fixtures** — enabled emits generic a11y hooks; disabled emits none
- **Symbol checks** — `nm` on disabled binaries shows zero AccessKit symbols
- **Build fixtures** — static and shared link modes both compile and self-test
- **Action tests** — mock backend receives click/focus/set-value requests
- **OS inspection** — Windows Inspect, macOS Accessibility Inspector, AT-SPI
  introspection
- **Manual screen-reader passes** — one per platform at Phase 4
- **Binary-size check** — measure enabled vs disabled before/after LTO/UPX

## FAQ

### Why not build the custom Morph engine first?

Because the hard part is not the tree model — it is publishing it correctly to
three very different OS APIs. AccessKit already does that for custom renderers.
Morph should own the tree and focus semantics from day one, then use AccessKit as
the first publisher. The Morph-native publisher comes later with a reference
implementation and parity tests to compare against.

### Why AccessKit and not Qt, wxWidgets, or SDL?

Qt `QAccessible` and wxWidgets accessibility only help if the app uses those
widget toolkits. Morph uses OpenGL and its own nodes. SDL and GLFW do not provide
screen-reader bridges. AccessKit is built specifically for toolkits that render
their own UI.

### Is AccessKit safe for commercial software?

Yes. AccessKit is dual-licensed MIT OR Apache-2.0. For commercial distribution,
prefer Apache-2.0 for the explicit patent grant, keep the notices, and include
third-party license output in the release bundle. Significant portions derived
from Chromium are BSD-licensed. The LGPL note in the AccessKit C repo applies to
its Meson build files, not the library itself; using CMake or prebuilt releases
avoids that nuance.

### Will AccessKit bloat every Morph binary?

No. Accessibility is compile-time opt-in and off by default. Disabled builds get
no wrappers, no includes, no backend code, and no linker flags. Enabled builds
can choose static or shared linking. Measure the enabled cost with a fixture
before deciding defaults.

### Can we remove AccessKit later?

Yes. AccessKit types never leave `accesskit_backend.cpp`. Removing it means
deleting that backend and implementing `IAccessibilityBackend` with the
Morph-native bridge. Generated code and app semantics stay unchanged.

### Why keep a backend flag after Morph-native becomes good?

Because it costs almost nothing and keeps a fallback. A backend flag makes A/B
comparison, debugging, and platform-specific fallbacks possible. The default can
be `"morph"` while `"accesskit"` remains available.

### Why compile-time opt-in instead of runtime toggling?

Compile-time removal gives the leanest binary and matches Morph's
pay-for-what-you-use model. A runtime switch would require both backends to be
compiled into every binary and a stable plugin ABI. Runtime switching can be
added later as a separate feature if there is demand.

### Does `aria-*` work today?

It passes `morph check` but is currently ignored by codegen. This plan gives it
a real lowering target. Until Phase 1 lands, do not rely on `aria-*` for
accessibility.

### What about `tabindex`?

The proposal shows `tabindex={0}`, but it is not implemented and is not accepted
as a meaningful prop today. V1 uses document order; explicit focus order comes
later after linter/codegen support lands.

### What about `win.announce()` and `win.focus()`?

Both are proposals. `win.focus()` is currently rejected by the closed
`Window` member gate. Live regions need the `aria-live` lowering and a
backend-independent announcement queue first.

### Will custom C++ nodes be accessible?

Not automatically. A custom node can be given Morph accessibility metadata when
it is registered, but v1 focuses on built-in elements. Custom roles need a
standard role plus label/description, or custom actions; arbitrary role names are
not understood by screen readers.

### Does this make Morph a browser or add a WebView?

No. It exposes Morph's own node tree to the OS accessibility APIs. No Chromium,
no WebView, no DOM.

### What platforms are covered?

Windows, macOS, and Linux first, matching Morph's shipped desktop platforms.
Android/iOS are separate future work; AccessKit has adapters for them, but Morph
mobile is not shipped.

### How do we test accessibility in CI without a screen reader?

We cannot fully. CI can test tree construction, actions through a mock backend,
link modes, and absence of symbols. Real screen-reader checks stay manual smoke
tests on each platform, with OS inspectors providing deterministic tree dumps.

## Open questions

- Minimum role set for v1: how much of `heading`/`list`/`table` is needed before a
  real app is usable?
- Should `:focus` CSS state be a hard dependency for Phase 2?
- How much of the live-region API can be expressed with `aria-live` alone?
- Which AccessKit version is vendored, and how are per-platform binaries cached?
- Do shared builds bundle the AccessKit library beside the executable or require
  system installation?

## Decision log

| Date | Decision |
|---|---|
| 2026-11-28 | Accessibility becomes an active implementation track with this page as the source of truth |
| 2026-11-28 | Morph owns a backend-neutral accessibility tree; libraries only publish it |
| 2026-11-28 | AccessKit is the first backend; custom Morph C++ bridge is second |
| 2026-11-28 | Accessibility is compile-time opt-in and completely absent when disabled |
| 2026-11-28 | `backend` and `link` are config-level choices; static is the default link mode |
| 2026-11-28 | Default flips to Morph-native only after parity with AccessKit |
