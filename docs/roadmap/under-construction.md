# Under Construction

What's actively being built right now. These areas work today but are not fully
hardened — expect rough edges, and help is welcome.

## CSS Cascade and Selector Coverage

Build output matches tag, class, id, and universal selectors; descendant and
child combinators; comma groups; trailing `:hover`/`:active`; and specificity.
Sibling (`+`/`~`), attribute, and structural pseudo-class selectors parse but do
not match in the IR builder yet. The **full cascade** — merging every matched
rule by specificity and origin into one computed style — is still being built
out.

**Status:** Partial. Basic selectors and specificity are shipped; broader
selectors and full rule merging are tracked in
[CSS Finalization for Basic Apps](../future/css/finalization.md).

## JS / TypeScript Runtime Coverage

The compile-time TS→C++ translator (`morpher` + Oxc) now covers classes, enums,
modules, re-exports, destructuring, rest/spread, async/await, promises, Date,
RegExp, Map/Set, JSON, Math, URL, and UTF-16 strings. Work continues on less
common built-ins, edge-case coercion, and exact browser parity for the remaining
JavaScript surface.

**Status:** Broad coverage shipped; actively expanding.

## Keyed List Reconciliation

`{items.map(item => <JSX/>)}` compiles into a keyed `ListContainer`
(`runtime/cpp/ui/morph_list.h`) with runtime reconciliation — unchanged keys are
reused, new keys create nodes, and missing keys are removed. Conditions, text
bindings, and item-level updates are in place.

**Status:** Shipping. Keyed reuse across insert/remove/reorder remains the area
most likely to have edge cases.

## Margin Collapse and Remaining CSS Properties

`margin` collapse and a handful of less-common CSS properties are not implemented
yet. They are tracked in [More CSS Properties](../future/css/more-properties.md).

**Status:** Planned.

## `morph check` Hardening

Semantic linting for `.mx` files is shipped and still being hardened. The goal is
fast, precise diagnostics for the same graph that `morph build` compiles.

**Status:** Shipping and being refined.

---

### How to Help

The most impactful areas right now are the **CSS cascade and selector
coverage**, **TS→C++ translator coverage**, and **runtime test coverage**. See
[Contributing](../../CONTRIBUTING.md) before starting.
