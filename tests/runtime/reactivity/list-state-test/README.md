# List State Test

Per-item `morphState` for components instantiated inside `.map()`.

## What it verifies

`src/list_state_self_test.cpp` runs during module initialization and mounts
the generated root route into a headless `MorphWindow`:

- Each keyed row owns an independent `Counter` state (clicking one row's
  helper-driven increment does not affect the other).
- Reordering rows by key reuses the same row nodes and preserves each row's
  state.
- Updating item props (`relabel`) refreshes the rows' text effects while
  preserving state.
- Removing a row releases it and its state; re-adding the key starts fresh.
- The remaining row survives removal of its sibling with its state intact.

Run it through the standard runtime self-test loop:

```bash
./tests/runtime/run-selftests.sh
```

or build and invoke the fixture directly:

```bash
cd tests/runtime/reactivity/list-state-test
../../../../target/debug/morph build --no-upx --self-test
.morph/bin/release/list-state-test --morph-self-test
```
