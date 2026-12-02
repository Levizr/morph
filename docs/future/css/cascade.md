# Full CSS Cascade

**Status:** development → future · **Priority:** high

> **Note:** This is a future plan, not a commitment. The syntax and API shown here are proposals — they can be completely different when actually implemented.

A complete runtime CSS cascade: merging every matched rule — across CSS files, Tailwind utilities, inline styles, and defaults — by **specificity and origin** into one final computed style per element. A selector subset exists; the cascade resolver (planned as a Rust stage in the IR pipeline) is not built yet.

## Why it matters

Today styles resolve mostly at IR-build time (inline > Tailwind > CSS rules > UA defaults per property). A real cascade gives:

- Predictable CSS semantics — `!important`, specificity battles, source order — matching what web developers expect
- Runtime re-resolution when CSS changes (hot reload / dynamic styles)
- `morph check` parity — warn on rules that would never win

## Current state

| Piece | State |
|---|---|
| Selector matching — tag/class/id/universal, descendant/child combinators, comma groups, trailing `:hover`/`:active`, specificity | ✅ Shipped |
| Sibling/attribute/structural pseudo-class selectors, ancestor hover in build output | ❌ Not built — tracked in [CSS Finalization](finalization.md#1-state-and-selector-coverage) |
| Runtime `:hover` / `:active` style deltas | ✅ Shipped |
| Runtime ancestor-hover state machine | 🟡 Runtime path exists; build codegen does not emit rules yet |
| Builder cascade (inline > Tailwind > CSS rules > defaults) | ✅ Shipped |
| Author-over-UA precedence for UA `:hover`/`:active` defaults | ✅ Shipped — UA state values fill only properties the author left untouched |
| Cascade resolver | ❌ Not built — planned as a Rust stage in the IR pipeline |

## Planned behavior

```rust
// future: crates/morph-ir or morph-parser cascade resolver
resolve(element, rules) -> computed_style
```

1. Collect all matching rules for the element (extend the selector subset first)
2. Sort by origin + `!important` + specificity + source order
3. Merge declarations per property into a computed style
4. Apply inheritance for inherited properties (`color`, `font-size`, `font-weight`, `text-align`)
5. Output the same `IRStyle` / runtime style structs the renderer already consumes

The C++ side then deserializes or emits the final computed style — **pixel-identical dev/build rendering is a hard requirement** (already enforced by the existing dev deserializer).

## Open questions

- **Where it runs** — the Rust IR build (today) vs. C++ at runtime (for dynamic styles). The runtime path is what makes the resolver meaningful
- **`!important`** — does it belong in `.mx` CSS? (Trivial to support once the cascade sorts by origin)
- **CSS variables** (`--custom-props`) — natural extension once the cascade exists, currently unsupported

## Build steps (when picked up)

1. Implement rule collection + specificity sort in the Rust IR pipeline
2. Merge declarations with inheritance
3. Wire `!important` and source-order semantics
4. Extend `morph check` cascade diagnostics
5. Fuzz-test against browser cascade behavior on the existing examples

## Decision log

| Date | Decision | Rationale |
|---|---|---|
| 2026-11-30 | UA `:hover`/`:active` defaults only fill properties the author left untouched | Author origin outranks UA origin in browsers regardless of specificity, so a base `background-color` must keep winning while a button is hovered or pressed |